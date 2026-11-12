//! Port of `server/src/main/kotlin/com/plainbase/domain/service/UuidV7IdProvider.kt`.

use std::sync::atomic::{AtomicI64, Ordering};

use time::OffsetDateTime;
use uuid::{NoContext, Timestamp, Uuid};

use crate::page::PageId;
use crate::service::IdProvider;

/// The production [`IdProvider`]: monotonic, time-ordered UUIDv7 ids (RFC 9562) from the Kotlin stdlib's
/// UUIDv7 algorithm. Time-ordered ids sort by creation instant (the right-edge-insert property the BLOB
/// primary key wants), and the generator is monotonic within a millisecond, keeping bulk `adopt` mints
/// locally ordered. The owner ratified UUIDv7 over ULID before the id contracts froze.
///
/// Test determinism comes from injecting a fake [`IdProvider`], not from parameterizing this, so the
/// production path takes no clock or random source.
// hazard 13: Kotlin's `@file:OptIn(ExperimentalUuidApi::class)` has no counterpart; `uuid::Uuid` is stable API.
#[derive(Debug, Clone, Copy, Default)]
pub struct UuidV7IdProvider;

impl IdProvider for UuidV7IdProvider {
    // hazard 9: Kotlin calls the `PageId.of(uuid: Uuid)` overload, which wraps the value and parses no text, as
    // `of_uuid` does.
    fn next(&self) -> PageId {
        PageId::of_uuid(uuid_generate_v7())
    }
}

/// Kotlin `UuidV7Generator.timestampAndCounter`: the most significant 64 bits of the last id minted in this
/// process (a 48-bit Unix millisecond timestamp, then the version nibble and a 12-bit counter). One static,
/// because every Kotlin `Uuid.generateV7()` call shares the one stdlib generator: page, proposal, discussion
/// and comment ids are all ordered against each other.
static TIMESTAMP_AND_COUNTER: AtomicI64 = AtomicI64::new(0);

const TIMESTAMP_BIAS_BITS: u32 = 16;
/// The version nibble, 7.
const VERSION_MASK: i64 = 0x7000;
/// The bit a 12-bit counter carries into when it passes 0xFFF.
const OVERFLOW_MASK: i64 = 0x8000;

/// Kotlin `Uuid.generateV7()` from kotlin-stdlib 2.4.20: `UuidV7Generator.generate` over `Clock.System`.
///
/// Written by hand because `uuid::Uuid::now_v7` lays the bits out differently: its 42-bit counter, reseeded
/// from 41 random bits each millisecond, runs on into the top 30 bits of rand_b. Kotlin's counter is rand_a
/// alone (12 bits), seeded with 11 random bits so it has room to count up, and all 62 rand_b bits are fresh
/// random on every call.
pub(crate) fn uuid_generate_v7() -> Uuid {
    generate_v7(
        &TIMESTAMP_AND_COUNTER,
        unix_millis_now,
        secure_random_bytes(),
    )
}

/// The generator over an explicit state, clock and the 10 random bytes Kotlin draws before its loop.
///
/// A millisecond later than the stored one starts a fresh counter from the random seed. Otherwise (the same
/// millisecond, or a clock that went backwards) the stored value counts up by one, and a counter overflow moves
/// the timestamp one millisecond on with a fresh seed. Ids from one state therefore always increase.
fn generate_v7(
    state: &AtomicI64,
    mut now_millis: impl FnMut() -> i64,
    mut random: [u8; 10],
) -> Uuid {
    let seeded_counter = (i64::from(random[8] & 0x07) << 8) | i64::from(random[9]) | VERSION_MASK;
    let most_significant = loop {
        let current = state.load(Ordering::SeqCst);
        let now = now_millis();
        // Kotlin `current ushr 16`: an unsigned shift, then a signed comparison with the clock.
        let current_millis = ((current as u64) >> TIMESTAMP_BIAS_BITS) as i64;
        // hazard 14: Kotlin Long arithmetic wraps and `shl` drops the bits it shifts out; Rust `<<` drops them too,
        // and the additions wrap explicitly. So a clock past 2^48 ms keeps only its low 48 bits, as in Kotlin.
        let next = if current_millis < now {
            (now << TIMESTAMP_BIAS_BITS) | seeded_counter
        } else {
            let incremented = current.wrapping_add(1);
            if incremented & OVERFLOW_MASK == 0 {
                incremented
            } else {
                (current_millis.wrapping_add(1) << TIMESTAMP_BIAS_BITS) | seeded_counter
            }
        };
        if state
            .compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            break next;
        }
    };
    random[0] = (random[0] & 0x3f) | 0x80;
    let [b0, b1, b2, b3, b4, b5, b6, b7, _, _] = random;
    let least_significant = u64::from_be_bytes([b0, b1, b2, b3, b4, b5, b6, b7]);
    Uuid::from_u64_pair(most_significant as u64, least_significant)
}

/// Kotlin `Clock.System.now().toEpochMilliseconds()`: the wall clock in Unix milliseconds, floored, so an
/// instant before 1970 is negative.
fn unix_millis_now() -> i64 {
    // The time crate's range (years -9999 to 9999) fits in i64 milliseconds.
    OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .div_euclid(1_000_000) as i64
}

/// Kotlin `secureRandomBytes(ByteArray(10))`, which fills from the JDK's default `SecureRandom`.
// shortcut: the domain crate has no direct CSPRNG dependency, so this reads the OS generator through the uuid
// crate (getrandom). A v7 UUID at timestamp zero with no counter keeps 74 random bits, 12 in rand_a and 62 in
// rand_b, and the 73 bits the generator reads come from them. Switch to a direct OS source if the crate gains one.
fn secure_random_bytes() -> [u8; 10] {
    let entropy = *Uuid::new_v7(Timestamp::from_unix(NoContext, 0, 0)).as_bytes();
    let mut random = [0; 10];
    // rand_b (the variant bits are masked off again by the generator) feeds the least significant half.
    random[..8].copy_from_slice(&entropy[8..]);
    // rand_a (byte 6 carries the version nibble above it) feeds the counter seed, of which only 11 bits are read.
    random[8] = entropy[6];
    random[9] = entropy[7];
    random
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kt;
    use std::cmp::Ordering as TextOrdering;
    use std::collections::HashSet;
    use std::sync::Arc;

    #[test]
    fn mints_canonical_shape_version_7_ids_variant_10() {
        let value: Vec<char> = UuidV7IdProvider.next().value().chars().collect();
        assert_eq!(value[14], '7'); // version nibble: first hex digit of the third group
        assert!(['8', '9', 'a', 'b'].contains(&value[19])); // variant 10xx: first hex digit of the fourth group
    }

    #[test]
    fn successive_mints_are_distinct_and_time_ordered() {
        let first = UuidV7IdProvider.next();
        let second = UuidV7IdProvider.next();
        assert_ne!(first, second);
        // The 48-bit millisecond prefix is non-decreasing, so the canonical text sorts by time.
        assert_ne!(
            kt::cmp_utf16(&first.value(), &second.value()),
            TextOrdering::Greater
        );
    }

    // The tests below are not in the Kotlin suite. The expected strings were produced by kotlin-stdlib 2.4.20
    // itself, each scenario from a fresh generator state (a fresh JVM, or its state field set to 0 by reflection;
    // the lost compare-and-set by a clock that set that field on its first reading): a Java program called the
    // stdlib's internal entry point `Uuid.Companion.generateV7$kotlin_stdlib(Clock)` with a `kotlin.time.Clock` that
    // returned the given millisecond, after `Security.insertProviderAt(provider, 1)` had installed a
    // `SecureRandomSpi` that filled each 10-byte draw with exactly the bytes given here (and failed if a draw was not
    // consumed).

    const T0: i64 = 1_731_312_000_123;

    fn filler(k: usize) -> [u8; 10] {
        std::array::from_fn(|j| ((k + j) & 0xff) as u8)
    }

    #[test]
    fn the_generator_mints_what_kotlin_mints_for_the_same_clock_and_bytes() {
        let state = AtomicI64::new(0);
        let mint =
            |millis: i64, random: [u8; 10]| generate_v7(&state, || millis, random).to_string();

        // A first mint seeds the counter from bytes 8 and 9 (0x55a) and takes bytes 0 to 7 under the variant.
        assert_eq!(
            mint(
                T0,
                [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x05, 0x5a]
            ),
            "01931a3c-9c7b-755a-8123-456789abcdef"
        );
        // The same millisecond counts up and ignores the new seed.
        assert_eq!(
            mint(
                T0,
                [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x07, 0xff]
            ),
            "01931a3c-9c7b-755b-bfff-ffffffffffff"
        );
        // A clock that went backwards keeps the stored millisecond and counts up.
        assert_eq!(
            mint(T0 - 5, [0; 10]),
            "01931a3c-9c7b-755c-8000-000000000000"
        );
        // A later millisecond reseeds.
        assert_eq!(
            mint(T0 + 1, [0x3c, 0, 0, 0, 0, 0, 0, 0x01, 0xf8, 0x00]),
            "01931a3c-9c7c-7000-bc00-000000000001"
        );
        // The highest seed, 0x7ff, leaves room for 2,048 more mints in the same millisecond.
        assert_eq!(
            mint(
                T0 + 2,
                [0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x07, 0xff]
            ),
            "01931a3c-9c7d-77ff-9011-121314151617"
        );
        for k in 0..2047 {
            mint(T0 + 2, filler(k));
        }
        assert_eq!(
            mint(T0 + 2, filler(2047)),
            "01931a3c-9c7d-7fff-bf00-010203040506"
        );
        // The next one overflows the counter: the timestamp moves one millisecond on with this call's seed.
        assert_eq!(
            mint(
                T0 + 2,
                [0x40, 0x41, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x02, 0x34]
            ),
            "01931a3c-9c7e-7234-8041-424344454647"
        );
        // The clock catching up to the moved timestamp counts up from it.
        assert_eq!(
            mint(
                T0 + 3,
                [0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x06, 0x66]
            ),
            "01931a3c-9c7e-7235-9051-525354555657"
        );
    }

    #[test]
    fn a_clock_before_1970_mints_what_kotlin_mints() {
        // The fresh state's timestamp 0 is not earlier than a negative clock, so the raw state counts up from 0
        // and the first ids carry version 0, exactly as Kotlin's generator does.
        let state = AtomicI64::new(0);
        let mint =
            |millis: i64, random: [u8; 10]| generate_v7(&state, || millis, random).to_string();
        assert_eq!(
            mint(
                -1000,
                [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x05, 0x5a]
            ),
            "00000000-0000-0001-8123-456789abcdef"
        );
        assert_eq!(
            mint(
                -1000,
                [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x07, 0xff]
            ),
            "00000000-0000-0002-bfff-ffffffffffff"
        );
        assert_eq!(mint(1, [0; 10]), "00000000-0001-7000-8000-000000000000");
    }

    #[test]
    fn a_clock_past_48_bits_keeps_its_low_bits_as_kotlin_does() {
        let state = AtomicI64::new(0);
        let huge = (1_i64 << 48) + 5;
        let mint = |random: [u8; 10]| generate_v7(&state, || huge, random).to_string();
        assert_eq!(
            mint([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x05, 0x5a]),
            "00000000-0005-755a-8123-456789abcdef"
        );
        assert_eq!(
            mint([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x07, 0xff]),
            "00000000-0005-77ff-bfff-ffffffffffff"
        );
    }

    #[test]
    fn a_lost_compare_and_set_re_reads_the_state_and_the_clock_as_kotlin_does() {
        // The clock's first reading lands another mint's state between this mint's load and its compare-and-set, so
        // the first attempt fails. Kotlin retries from a fresh load and a second clock reading, and reseeds because
        // the retry's millisecond is past the winner's.
        let state = AtomicI64::new(0);
        let winner = ((T0 + 5) << TIMESTAMP_BIAS_BITS) | 0x7123;
        let mut reads = 0;
        let minted = generate_v7(
            &state,
            || {
                reads += 1;
                if reads == 1 {
                    state.store(winner, Ordering::SeqCst);
                    T0
                } else {
                    T0 + 10
                }
            },
            [0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x05, 0x5a],
        );
        assert_eq!(minted.to_string(), "01931a3c-9c85-755a-8123-456789abcdef");
        assert_eq!(reads, 2);
        assert_eq!(state.load(Ordering::SeqCst), 0x0193_1a3c_9c85_755a);
    }

    #[test]
    fn a_timestamp_in_the_sign_bit_still_counts_up_as_kotlin_does() {
        // A millisecond in [2^47, 2^48) sets bit 63 of the stored state. Kotlin reads it back with an unsigned shift,
        // so the next mint in the same millisecond counts up rather than reseeding.
        let state = AtomicI64::new(0);
        let high = (1_i64 << 47) + 7;
        let mint = |random: [u8; 10]| generate_v7(&state, || high, random).to_string();
        assert_eq!(
            mint([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x05, 0x5a]),
            "80000000-0007-755a-8123-456789abcdef"
        );
        assert!(state.load(Ordering::SeqCst) < 0);
        assert_eq!(
            mint([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x07, 0xff]),
            "80000000-0007-755b-bfff-ffffffffffff"
        );
    }

    #[test]
    fn concurrent_mints_from_one_state_never_repeat() {
        let state = Arc::new(AtomicI64::new(0));
        let workers: Vec<_> = (0..8)
            .map(|worker| {
                let state = Arc::clone(&state);
                std::thread::spawn(move || {
                    (0..1000)
                        .map(|k| {
                            generate_v7(&state, || T0, filler(worker * 1000 + k))
                                .as_u64_pair()
                                .0
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut seen = HashSet::new();
        for worker in workers {
            for most_significant in worker.join().expect("worker finished") {
                assert!(
                    seen.insert(most_significant),
                    "repeated {most_significant:#x}"
                );
            }
        }
        assert_eq!(seen.len(), 8000);
    }

    #[test]
    fn every_random_bit_the_generator_reads_varies() {
        // Bytes 0 to 7 are read under the mask 0x3f for byte 0; byte 8 under 0x07; byte 9 whole.
        let masks: [u8; 10] = [0x3f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x07, 0xff];
        let draws: Vec<[u8; 10]> = (0..64).map(|_| secure_random_bytes()).collect();
        for (index, mask) in masks.iter().enumerate() {
            let ones = draws.iter().fold(0, |acc, draw| acc | draw[index]) & mask;
            let zeros = draws.iter().fold(0, |acc, draw| acc | !draw[index]) & mask;
            assert_eq!(
                (ones, zeros),
                (*mask, *mask),
                "byte {index} has a fixed bit"
            );
        }
    }

    #[test]
    fn the_production_generator_stamps_the_wall_clock() {
        let before = unix_millis_now();
        let (most_significant, _) = uuid_generate_v7().as_u64_pair();
        let after = unix_millis_now();
        let stamped = (most_significant >> TIMESTAMP_BIAS_BITS) as i64;
        // Other tests mint bursts from the same state, and a counter overflow carries the stored millisecond ahead
        // of the clock, so the upper bound is loose. A unit error (seconds, nanoseconds) is still far outside it.
        assert!(
            (before..=after + 100).contains(&stamped),
            "{before} <= {stamped} <= {after} + 100"
        );
    }
}
