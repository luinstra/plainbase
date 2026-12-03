//! Port of `server/src/main/kotlin/com/plainbase/frameworks/security/Argon2PasswordHasher.kt`.

use std::sync::Arc;

use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use plainbase_domain::compat;
use plainbase_domain::principal::{CredentialError, PasswordHasher};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::RandomBytes;
use crate::random::secure_random;

const MIN_MEMORY_KB_PER_LANE: i32 = 8;
const PHC_PART_COUNT: usize = 6;
// Version 0x13 is the only version emitted or accepted, written as v=19 in PHC strings.
const PHC_VERSION: i32 = 19;
// Plainbase emitted m=65536,t=3,p=1. These caps also admit the RFC 9106 low-memory profile and all
// OWASP-listed Argon2id profiles, while hostile DB rows cannot demand unbounded work or decode buffers.
const MAX_MEMORY_KB: i32 = 65_536;
const MAX_ITERATIONS: i32 = 5;
const MAX_PARALLELISM: i32 = 4;
const MIN_SALT_BYTES: i32 = 8;
const MAX_SALT_BYTES: i32 = 64;
const MIN_HASH_BYTES: i32 = 4;
const MAX_HASH_BYTES: i32 = 64;
const MAX_PHC_CHARS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Argon2PasswordHasherError {
    #[error("Argon2 memory must be between 1 and 65536 KiB")]
    Memory,
    #[error("Argon2 iterations must be between 1 and 5")]
    Iterations,
    #[error("Argon2 parallelism must be between 1 and 4")]
    Parallelism,
    #[error("Argon2 memory must be at least 8 KiB per lane")]
    MemoryPerLane,
    #[error("Argon2 salt length must be between 8 and 64 bytes")]
    SaltLength,
    #[error("Argon2 hash length must be between 4 and 64 bytes")]
    HashLength,
}

/// Argon2id in PHC format: `$argon2id$v=19$m=...,t=...,p=...$<salt>$<hash>`.
/// Kotlin chose pure-Java Bouncy Castle to avoid JNA's native-image hazards; Rust uses Argon2 directly.
pub struct Argon2PasswordHasher {
    memory_kb: i32,
    iterations: i32,
    parallelism: i32,
    salt_length: usize,
    hash_length: usize,
    random: Arc<RandomBytes>,
}

impl std::fmt::Debug for Argon2PasswordHasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Argon2PasswordHasher")
            .finish_non_exhaustive()
    }
}

impl Default for Argon2PasswordHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Argon2PasswordHasher {
    pub fn new() -> Self {
        // These fixed defaults satisfy every constructor bound.
        Self::with_params(65_536, 3, 1, 16, 32).expect("valid default Argon2 parameters")
    }

    pub fn with_params(
        memory_kb: i32,
        iterations: i32,
        parallelism: i32,
        salt_length: i32,
        hash_length: i32,
    ) -> Result<Self, Argon2PasswordHasherError> {
        use Argon2PasswordHasherError as E;
        if !(1..=MAX_MEMORY_KB).contains(&memory_kb) {
            return Err(E::Memory);
        }
        if !(1..=MAX_ITERATIONS).contains(&iterations) {
            return Err(E::Iterations);
        }
        if !(1..=MAX_PARALLELISM).contains(&parallelism) {
            return Err(E::Parallelism);
        }
        if memory_kb < MIN_MEMORY_KB_PER_LANE * parallelism {
            return Err(E::MemoryPerLane);
        }
        if !(MIN_SALT_BYTES..=MAX_SALT_BYTES).contains(&salt_length) {
            return Err(E::SaltLength);
        }
        if !(MIN_HASH_BYTES..=MAX_HASH_BYTES).contains(&hash_length) {
            return Err(E::HashLength);
        }
        Ok(Self {
            memory_kb,
            iterations,
            parallelism,
            salt_length: salt_length as usize,
            hash_length: hash_length as usize,
            random: Arc::new(secure_random),
        })
    }

    /// Supplies the constructor's SecureRandom equivalent; the default uses the OS CSPRNG.
    pub fn with_random(
        mut self,
        random: impl Fn(&mut [u8]) -> Result<(), CredentialError> + Send + Sync + 'static,
    ) -> Self {
        self.random = Arc::new(random);
        self
    }

    /// ```compile_fail
    /// #![deny(unused_must_use)]
    /// plainbase_security::Argon2PasswordHasher::new().verify(&[], "");
    /// ```
    pub fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        let Some(phc) = parse_phc(encoded) else {
            return Ok(false);
        };
        let actual = compute(
            plain,
            &phc.salt,
            phc.memory_kb,
            phc.iterations,
            phc.parallelism,
            phc.hash.len(),
        )
        .map_err(password_hash_failure)?;
        // Like Bouncy Castle's constantTimeAreEqual, compare the full digest without a data-dependent exit.
        Ok(bool::from(phc.hash.ct_eq(&actual[..])))
    }
}

impl PasswordHasher for Argon2PasswordHasher {
    fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
        let mut salt = vec![0; self.salt_length];
        (self.random)(&mut salt)?;
        let hash = compute(
            plain,
            &salt,
            self.memory_kb,
            self.iterations,
            self.parallelism,
            self.hash_length,
        )
        .map_err(password_hash_failure)?;
        Ok(format!(
            "$argon2id$v={PHC_VERSION}$m={},t={},p={}${}${}",
            self.memory_kb,
            self.iterations,
            self.parallelism,
            STANDARD_NO_PAD.encode(&salt),
            STANDARD_NO_PAD.encode(&hash[..])
        ))
    }

    fn verify(&self, plain: &[u16], encoded: &str) -> Result<bool, CredentialError> {
        self.verify(plain, encoded)
    }
}

// Parameters and lengths are validated before computing, so what remains is allocation failure (the work
// memory is up to 64 MiB per call) or a password over 4 GiB of UTF-8: a failed primitive, never a mismatch.
fn password_hash_failure(error: argon2::Error) -> CredentialError {
    CredentialError::PasswordHash(error.to_string())
}

// No derived equality: salt and hash are byte arrays, as in Kotlin's plain Phc class.
struct Phc {
    memory_kb: i32,
    iterations: i32,
    parallelism: i32,
    salt: Vec<u8>,
    hash: Vec<u8>,
}

#[must_use]
fn parse_phc(encoded: &str) -> Option<Phc> {
    // The PHC length limit counts UTF-16 units, as the JVM server does, not UTF-8 bytes.
    if compat::utf16_len(encoded) > MAX_PHC_CHARS {
        return None;
    }
    let parts: Vec<_> = encoded.split('$').collect();
    // Match the JVM server's six-part and algorithm checks, leaving parts[0] unchecked.
    if parts.len() != PHC_PART_COUNT || parts[1] != "argon2id" {
        return None;
    }
    // Version numbers accept a leading '+' and BMP Unicode decimal digits for JVM compatibility.
    // The literal v= prefix is required; a bare 19 must never pass.
    if compat::to_int_or_null(parts[2].strip_prefix("v=")?)? != PHC_VERSION {
        return None;
    }
    let [memory_kb, iterations, parallelism] = parse_params(parts[3])?;
    if !(1..=MAX_MEMORY_KB).contains(&memory_kb)
        || !(1..=MAX_ITERATIONS).contains(&iterations)
        || !(1..=MAX_PARALLELISM).contains(&parallelism)
        || memory_kb < MIN_MEMORY_KB_PER_LANE * parallelism
    {
        return None;
    }
    let salt = decode_base64(parts[4])?;
    let hash = decode_base64(parts[5])?;
    if !(MIN_SALT_BYTES..=MAX_SALT_BYTES).contains(&(salt.len() as i32))
        || !(MIN_HASH_BYTES..=MAX_HASH_BYTES).contains(&(hash.len() as i32))
    {
        return None;
    }
    Some(Phc {
        memory_kb,
        iterations,
        parallelism,
        salt,
        hash,
    })
}

#[must_use]
fn parse_params(segment: &str) -> Option<[i32; 3]> {
    let mut params = [None; 3];
    for param in segment.split(',') {
        let (key, value) = param.split_once('=')?;
        let index = match key {
            "m" => 0,
            "t" => 1,
            "p" => 2,
            _ => return None,
        };
        if params[index].is_some() {
            return None;
        }
        // Preserve JVM signed-integer parsing, including Unicode digits and overflow refusal.
        params[index] = Some(compat::to_int_or_null(value)?);
    }
    Some([params[0]?, params[1]?, params[2]?])
}

#[must_use]
fn decode_base64(value: &str) -> Option<Vec<u8>> {
    // The JVM server emits unpadded standard base64, accepts complete padding,
    // and rejects partial padding and nonzero trailing bits. Indifferent padding would accept AQ=.
    // This preserves compatibility with its earlier java.util.Base64 encoder without padding.
    let engine = if value.contains('=') {
        &STANDARD
    } else {
        &STANDARD_NO_PAD
    };
    // A decode error makes the PHC invalid, so password verification returns false.
    engine.decode(value).ok()
}

fn password_buffer(utf16_len: usize) -> Result<Zeroizing<Vec<u8>>, argon2::Error> {
    // Reserve the UTF-16 worst case so reallocations cannot leave uncleared password bytes behind.
    let capacity = utf16_len.checked_mul(3).ok_or(argon2::Error::PwdTooLong)?;
    let mut bytes = Zeroizing::new(Vec::new());
    bytes
        .try_reserve_exact(capacity)
        .map_err(|_| argon2::Error::OutOfMemory)?;
    Ok(bytes)
}

fn compute(
    plain: &[u16],
    salt: &[u8],
    memory_kb: i32,
    iterations: i32,
    parallelism: i32,
    hash_length: usize,
) -> Result<Zeroizing<Vec<u8>>, argon2::Error> {
    let params = Params::new(
        memory_kb as u32,
        iterations as u32,
        parallelism as u32,
        Some(hash_length),
    )?;
    // Encode without an immutable String, which cannot be cleared and would retain the password.
    // The caller supplies UTF-16, including lone surrogates. JDK UTF-8 encoding replaces
    // malformed units with '?' rather than U+FFFD; valid surrogate pairs encode as one scalar.
    let mut bytes = password_buffer(plain.len())?;
    for decoded in char::decode_utf16(plain.iter().copied()) {
        let mut buffer = Zeroizing::new([0; 4]);
        bytes.extend_from_slice(
            decoded
                .unwrap_or('?')
                .encode_utf8(&mut buffer[..])
                .as_bytes(),
        );
    }
    let mut out = Zeroizing::new(vec![0; hash_length]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(&bytes, salt, &mut out)?;
    Ok(out)
}

// Kotlin's native tests prove its reflection-sensitive provider survives GraalVM; the same correctness
// assertions here run directly as native Rust, without JVM provider machinery.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_returns_errors_for_invalid_parameters_and_salt() {
        assert_eq!(
            compute(&[], &[0; 8], 0, 1, 1, 32).unwrap_err(),
            argon2::Error::MemoryTooLittle
        );
        assert_eq!(
            compute(&[], &[], 256, 1, 1, 32).unwrap_err(),
            argon2::Error::SaltTooShort
        );
    }

    #[test]
    fn hash_returns_the_random_source_failure() {
        let hasher =
            fast_hasher().with_random(|_| Err(CredentialError::Random("injected".to_owned())));
        assert_eq!(
            hasher.hash(&units(PASSWORD)),
            Err(CredentialError::Random("injected".to_owned()))
        );
    }

    #[test]
    fn password_buffer_refuses_lengths_that_exceed_capacity() {
        assert_eq!(
            password_buffer(usize::MAX)
                .map_err(password_hash_failure)
                .err(),
            Some(CredentialError::PasswordHash(
                "password is too long".to_owned()
            ))
        );
        assert_eq!(
            password_buffer(isize::MAX as usize / 3 + 1)
                .map_err(password_hash_failure)
                .err(),
            Some(CredentialError::PasswordHash("out of memory".to_owned()))
        );
    }

    #[test]
    fn argon2_allocation_and_password_length_failures_become_password_hash_errors() {
        assert_eq!(
            password_hash_failure(argon2::Error::OutOfMemory),
            CredentialError::PasswordHash("out of memory".to_owned())
        );
        assert_eq!(
            password_hash_failure(argon2::Error::PwdTooLong),
            CredentialError::PasswordHash("password is too long".to_owned())
        );
    }

    const PASSWORD: &str = "correct horse battery staple";
    // Generated by the actual Kotlin Argon2PasswordHasher with a SecureRandom that emits 0..saltLength.
    const ASCII_PHC: &str = "$argon2id$v=19$m=256,t=1,p=1$AAECAwQFBgcICQoLDA0ODw$izTkpYiKsEjpYsB0oxTVRU9PJb2Iq+jj0CE4hnLB0aQ";

    fn hasher() -> Argon2PasswordHasher {
        // Low-cost parameters exercise correctness, not KDF strength.
        Argon2PasswordHasher::with_params(8192, 1, 1, 16, 32).unwrap()
    }

    fn fast_hasher() -> Argon2PasswordHasher {
        Argon2PasswordHasher::with_params(256, 1, 1, 16, 32).unwrap()
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn fixed_random(bytes: &mut [u8]) -> Result<(), CredentialError> {
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = index as u8;
        }
        Ok(())
    }

    #[test]
    fn hash_then_verify_round_trips() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        assert!(
            encoded.starts_with("$argon2id$v=19$"),
            "unexpected PHC prefix: {encoded}"
        );
        assert!(hasher.verify(&units(PASSWORD), &encoded).unwrap());
    }

    #[test]
    fn wrong_password_is_rejected() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        assert!(!hasher.verify(&units("incorrect horse"), &encoded).unwrap());
    }

    #[test]
    fn domain_trait_verify_accepts_the_correct_password_and_rejects_a_wrong_one() {
        let hasher = fast_hasher();
        let hasher: &dyn PasswordHasher = &hasher;
        assert!(hasher.verify(&units(PASSWORD), ASCII_PHC).unwrap());
        assert!(!hasher.verify(&units("incorrect horse"), ASCII_PHC).unwrap());
    }

    #[test]
    fn same_password_hashes_to_different_encodings_salted() {
        let hasher = hasher();
        let chars = units(PASSWORD);
        assert_ne!(
            hasher.hash(&chars.clone()).unwrap(),
            hasher.hash(&chars.clone()).unwrap()
        );
    }

    #[test]
    fn hashing_zeroes_nothing_in_the_callers_char_array_but_still_verifies_a_copy() {
        let hasher = hasher();
        let mut chars = units(PASSWORD);
        let encoded = hasher.hash(&chars).unwrap();
        // Callers can clear their CharArray; the hasher cannot depend on it after returning.
        assert_eq!(chars, units(PASSWORD));
        chars.fill(0);
        assert!(hasher.verify(&units(PASSWORD), &encoded).unwrap());
    }

    #[test]
    fn wrong_version_hash_is_rejected() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        let v16 = encoded.replace("$v=19$", "$v=16$");
        assert_ne!(encoded, v16, "test setup: version segment not found");
        assert!(!hasher.verify(&units(PASSWORD), &v16).unwrap());
    }

    #[test]
    fn missing_or_malformed_version_segment_is_rejected() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        for replacement in ["$v=banana$", "$version=19$", "$$"] {
            assert!(
                !hasher
                    .verify(&units(PASSWORD), &encoded.replace("$v=19$", replacement))
                    .unwrap()
            );
        }
    }

    #[test]
    fn tampered_hash_segment_is_rejected() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        let mut parts: Vec<_> = encoded.split('$').map(str::to_owned).collect();
        // Change a digest byte by flipping its first base64 character.
        let flipped = if parts[5].starts_with('A') { "B" } else { "A" };
        parts[5].replace_range(..1, flipped);
        let tampered = parts.join("$");
        assert_ne!(encoded, tampered);
        assert!(!hasher.verify(&units(PASSWORD), &tampered).unwrap());
    }

    #[test]
    fn tampered_salt_segment_is_rejected() {
        let hasher = hasher();
        let encoded = hasher.hash(&units(PASSWORD)).unwrap();
        let mut parts: Vec<_> = encoded.split('$').map(str::to_owned).collect();
        let flipped = if parts[4].starts_with('A') { "B" } else { "A" };
        parts[4].replace_range(..1, flipped);
        assert!(!hasher.verify(&units(PASSWORD), &parts.join("$")).unwrap());
    }

    #[test]
    fn structurally_invalid_encodings_are_rejected_not_thrown() {
        let hasher = hasher();
        for bad in [
            "",
            "not-a-phc-string",
            "$argon2i$v=19$m=8192,t=1,p=1$AAAA$AAAA",
            "$argon2id$v=19$m=8192,t=1$AAAA$AAAA",
            "$argon2id$v=19$m=8192,t=1,p=1$AAAA",
            "$argon2id$v=19$m=8192,t=1,p=1$AAAA$AAAA$extra",
            "$argon2id$v=19$m=8192,t=1,p=1$!!notbase64!!$AAAA",
            "$argon2id$v=19$m=8192,t=1,p=1$AAAA$!!notbase64!!",
            "$argon2id$v=19$m=-1,t=1,p=1$AAAA$AAAA",
            "$argon2id$v=19$m=oops,t=1,p=1$AAAA$AAAA",
        ] {
            assert!(
                !hasher.verify(&units(PASSWORD), bad).unwrap(),
                "should reject: {bad}"
            );
        }
    }

    macro_rules! malformed {
        ($name:ident, $encoded:expr) => {
            #[test]
            fn $name() {
                assert!(
                    !fast_hasher()
                        .verify(&units(PASSWORD), &$encoded.to_string())
                        .unwrap()
                );
            }
        };
    }

    malformed!(
        should_return_false_without_throwing_for_wrong_algorithm,
        "$argon2i$v=19$m=256,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_wrong_version,
        "$argon2id$v=16$m=256,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_missing_version_prefix,
        "$argon2id$19$m=256,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_missing_memory_parameter,
        "$argon2id$v=19$t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_missing_iteration_parameter,
        "$argon2id$v=19$m=256,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_missing_parallelism_parameter,
        "$argon2id$v=19$m=256,t=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_nonnumeric_parameter,
        "$argon2id$v=19$m=lots,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_zero_parameter,
        "$argon2id$v=19$m=0,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_negative_parameter,
        "$argon2id$v=19$m=256,t=-1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_overflowed_parameter,
        "$argon2id$v=19$m=2147483648,t=1,p=1$AQIDBA$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_memory_above_the_verification_cap,
        "$argon2id$v=19$m=65537,t=1,p=1$AQIDBAUGBwg$AQIDBA"
    );
    malformed!(
        should_return_false_without_throwing_for_iterations_above_the_verification_cap,
        "$argon2id$v=19$m=256,t=6,p=1$AQIDBAUGBwg$AQIDBA"
    );
    malformed!(
        should_return_false_without_throwing_for_parallelism_above_the_verification_cap,
        "$argon2id$v=19$m=256,t=1,p=5$AQIDBAUGBwg$AQIDBA"
    );
    malformed!(
        should_return_false_without_throwing_for_insufficient_memory_per_lane,
        "$argon2id$v=19$m=31,t=1,p=4$AQIDBAUGBwg$AQIDBA"
    );
    malformed!(
        should_return_false_without_throwing_for_invalid_salt_base64,
        "$argon2id$v=19$m=256,t=1,p=1$%%%$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_invalid_hash_base64,
        "$argon2id$v=19$m=256,t=1,p=1$AQIDBA$%%%"
    );
    malformed!(
        should_return_false_without_throwing_for_empty_salt,
        "$argon2id$v=19$m=256,t=1,p=1$$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_empty_hash,
        "$argon2id$v=19$m=256,t=1,p=1$AQIDBA$"
    );
    malformed!(
        should_return_false_without_throwing_for_salt_shorter_than_8_bytes,
        "$argon2id$v=19$m=256,t=1,p=1$AQIDBA$AQIDBA"
    );
    malformed!(
        should_return_false_without_throwing_for_hash_shorter_than_4_bytes,
        "$argon2id$v=19$m=256,t=1,p=1$AQIDBAUGBwg$AQ"
    );
    malformed!(
        should_return_false_without_throwing_for_salt_longer_than_64_bytes,
        format!("$argon2id$v=19$m=256,t=1,p=1${}$AQIDBA", "A".repeat(87))
    );
    malformed!(
        should_return_false_without_throwing_for_hash_longer_than_64_bytes,
        format!(
            "$argon2id$v=19$m=256,t=1,p=1$AQIDBAUGBwg${}",
            "A".repeat(87)
        )
    );
    malformed!(
        should_return_false_without_throwing_for_phc_string_longer_than_512_characters,
        format!("$argon2id$v=19$m=256,t=1,p=1${}$AQIDBA", "A".repeat(513))
    );

    #[test]
    fn should_reject_a_duplicate_parameter() {
        let hasher = fast_hasher();
        let valid = hasher.hash(&units(PASSWORD)).unwrap();
        assert!(
            !hasher
                .verify(
                    &units(PASSWORD),
                    &valid.replacen("m=256,t=1,p=1", "m=256,t=1,p=1,m=256", 1)
                )
                .unwrap()
        );
    }

    #[test]
    fn should_reject_an_unknown_parameter() {
        let hasher = fast_hasher();
        let valid = hasher.hash(&units(PASSWORD)).unwrap();
        assert!(
            !hasher
                .verify(
                    &units(PASSWORD),
                    &valid.replacen("m=256,t=1,p=1", "m=256,t=1,p=1,x=1", 1)
                )
                .unwrap()
        );
    }

    #[test]
    fn should_accept_the_required_parameters_in_a_different_order() {
        let hasher = fast_hasher();
        let valid = hasher.hash(&units(PASSWORD)).unwrap();
        assert!(
            hasher
                .verify(
                    &units(PASSWORD),
                    &valid.replacen("m=256,t=1,p=1", "p=1,t=1,m=256", 1)
                )
                .unwrap()
        );
    }

    #[test]
    fn should_reject_constructor_settings_that_the_verifier_would_refuse() {
        for params in [
            [65_537, 3, 1, 16, 32],
            [65_536, 6, 1, 16, 32],
            [65_536, 3, 5, 16, 32],
            [31, 3, 4, 16, 32],
            [65_536, 3, 1, 7, 32],
            [65_536, 3, 1, 16, 65],
        ] {
            let [m, t, p, s, h] = params;
            assert!(Argon2PasswordHasher::with_params(m, t, p, s, h).is_err());
        }
    }

    #[test]
    fn kotlin_known_answers_verify_and_rust_emits_the_same_phc() {
        let hasher = fast_hasher().with_random(fixed_random);
        let prefix = "$argon2id$v=19$m=256,t=1,p=1$AAECAwQFBgcICQoLDA0ODw$";
        for (plain, digest) in [
            (vec![], "Fr6tY7g8/pno+dQVFwz/B7eZdmLEJl2kkmeXm3L4e98"),
            (
                units(PASSWORD),
                "izTkpYiKsEjpYsB0oxTVRU9PJb2Iq+jj0CE4hnLB0aQ",
            ),
            (
                units("caf\u{e9} 漢🚀"),
                "L/epQCLv9N1mWrVhg0Zy1sWi4uwiwb4myBxBFvCsiJI",
            ),
            (
                vec![0xd800, 0x58, 0xdfff],
                "UZld9TjmDmzFX5c6FpvmlqTzq5WZsntkw1/VRMhoVRw",
            ),
            (
                vec![0, 0x61, 0],
                "qT8n10y8VZ+B72ln2oUUXTbajBo23KZ7xNE2bK6NaNM",
            ),
        ] {
            let golden = format!("{prefix}{digest}");
            assert!(hasher.verify(&plain, &golden).unwrap(), "{plain:?}");
            assert_eq!(hasher.hash(&plain).unwrap(), golden);
        }
    }

    #[test]
    fn kotlin_known_answers_cover_lanes_memory_rounding_and_output_bounds() {
        for (params, golden) in [
            (
                [32, 1, 4, 8, 4],
                "$argon2id$v=19$m=32,t=1,p=4$AAECAwQFBgc$llyt2A",
            ),
            (
                [257, 2, 2, 64, 64],
                "$argon2id$v=19$m=257,t=2,p=2$AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+Pw$JNcR93kPOmS+0INT6+zT3CCwiZ5aAQVEhZSe8RyYL4g/JKuvEa5tY+sk0WqGxNRhK7WIwrohvtsiRZDTZoiGgg",
            ),
        ] {
            let [m, t, p, s, h] = params;
            let hasher = Argon2PasswordHasher::with_params(m, t, p, s, h)
                .unwrap()
                .with_random(fixed_random);
            let plain = units("café 漢🚀");
            assert!(fast_hasher().verify(&plain, golden).unwrap());
            assert_eq!(hasher.hash(&plain).unwrap(), golden);
        }
    }

    #[test]
    fn phc_accepts_complete_padding_but_rejects_partial_padding_and_trailing_bits() {
        let hasher = fast_hasher();
        let plain = units(PASSWORD);
        let padded = ASCII_PHC.replace("DA0ODw$", "DA0ODw==$") + "=";
        assert!(hasher.verify(&plain, &padded).unwrap());
        for encoded in [
            ASCII_PHC.replace("DA0ODw$", "DA0ODw=$"),
            ASCII_PHC.replace("DA0ODw$", "DA0ODw===$"),
            ASCII_PHC.replace("DA0ODw$", "DA0ODx$"),
            ASCII_PHC.replace("B0aQ", "B0aR"),
            format!("{ASCII_PHC}=="),
            format!("{ASCII_PHC}\n"),
            ASCII_PHC.replace('+', "-"),
        ] {
            assert!(!hasher.verify(&plain, &encoded).unwrap(), "{encoded}");
        }
        // The JVM decode oracle also pinned both final-quantum sizes and both alphabets.
        for (encoded, accepted) in [
            ("AQ", true),
            ("AR", false),
            ("AQ=", false),
            ("AQ==", true),
            ("AQ===", false),
            ("AQIDBAUGBwg", true),
            ("AQIDBAUGBwh", false),
            ("AQIDBAUGBwg=", true),
            ("AQIDBAUGBwg==", false),
            ("AQIDBAUGBwg\n", false),
            ("-_8", false),
            ("+/8", true),
        ] {
            assert_eq!(decode_base64(encoded).is_some(), accepted, "{encoded}");
        }
    }

    #[test]
    fn phc_matches_kotlin_prefix_unicode_numbers_and_utf16_length_limit() {
        let hasher = fast_hasher();
        let plain = units(PASSWORD);
        for encoded in [
            format!("prefix{ASCII_PHC}"),
            ASCII_PHC.replace("v=19", "v=+١٩"),
            ASCII_PHC.replace("m=256,t=1,p=1", "p=+１,t=01,m=+٢٥٦"),
        ] {
            assert!(hasher.verify(&plain, &encoded).unwrap(), "{encoded}");
        }
        let remaining = MAX_PHC_CHARS - compat::utf16_len(ASCII_PHC);
        let prefix = format!(
            "{}{}",
            "🚀".repeat(remaining / 2),
            "a".repeat(remaining % 2)
        );
        let at_limit = format!("{prefix}{ASCII_PHC}");
        assert!(hasher.verify(&plain, &at_limit).unwrap());
        assert!(!hasher.verify(&plain, &format!("x{at_limit}")).unwrap());
        for params in [
            "m=256,t=1,p=1,",
            "m=256,t=1,p=1=1",
            "m=256,t=1,p= 1",
            "m=256,t=1,p=2147483648",
        ] {
            assert!(
                !hasher
                    .verify(&plain, &ASCII_PHC.replace("m=256,t=1,p=1", params))
                    .unwrap()
            );
        }
    }

    #[test]
    fn phc_resource_envelope_is_checked_before_computation() {
        // A false verify with an unrelated digest cannot prove that expensive parameters were refused.
        for (parameters, accepted) in [
            ("m=8,t=1,p=1", true),
            ("m=65536,t=5,p=4", true),
            ("m=7,t=1,p=1", false),
            ("m=65537,t=1,p=1", false),
            ("m=256,t=0,p=1", false),
            ("m=256,t=6,p=1", false),
            ("m=256,t=1,p=0", false),
            ("m=256,t=1,p=5", false),
            ("m=31,t=1,p=4", false),
            ("m=32,t=1,p=4", true),
        ] {
            assert_eq!(
                parse_phc(&ASCII_PHC.replace("m=256,t=1,p=1", parameters)).is_some(),
                accepted,
                "{parameters}"
            );
        }
        for (salt_length, hash_length, accepted) in [
            (8, 4, true),
            (64, 64, true),
            (7, 4, false),
            (65, 4, false),
            (8, 3, false),
            (8, 65, false),
        ] {
            let encoded = format!(
                "$argon2id$v=19$m=256,t=1,p=1${}${}",
                STANDARD_NO_PAD.encode(vec![0; salt_length]),
                STANDARD_NO_PAD.encode(vec![0; hash_length])
            );
            assert_eq!(parse_phc(&encoded).is_some(), accepted, "{encoded}");
        }
    }

    #[test]
    fn constructor_errors_preserve_kotlin_messages_and_validation_order() {
        for (params, expected) in [
            (
                [0, 0, 0, 0, 0],
                "Argon2 memory must be between 1 and 65536 KiB",
            ),
            (
                [256, 0, 0, 0, 0],
                "Argon2 iterations must be between 1 and 5",
            ),
            (
                [256, 1, 0, 0, 0],
                "Argon2 parallelism must be between 1 and 4",
            ),
            (
                [1, 1, 1, 0, 0],
                "Argon2 memory must be at least 8 KiB per lane",
            ),
            (
                [256, 1, 1, 65, 0],
                "Argon2 salt length must be between 8 and 64 bytes",
            ),
            (
                [256, 1, 1, 16, 3],
                "Argon2 hash length must be between 4 and 64 bytes",
            ),
        ] {
            let [m, t, p, s, h] = params;
            assert_eq!(
                Argon2PasswordHasher::with_params(m, t, p, s, h)
                    .err()
                    .unwrap()
                    .to_string(),
                expected
            );
        }
        let default = Argon2PasswordHasher::new();
        assert_eq!(
            (
                default.memory_kb,
                default.iterations,
                default.parallelism,
                default.salt_length,
                default.hash_length
            ),
            (65_536, 3, 1, 16, 32)
        );
    }
}
