//! The dummy password hash that makes an unknown-user login cost the same as a wrong password.

use plainbase_domain::principal::{CredentialError, PasswordHasher};

/// Precompute one dummy PHC at construction for LoginService's unknown or disabled user path.
/// One verify against this hash does the same work as a wrong password, hiding username existence.
/// The fixed throwaway passphrase is never a credential; use the real hasher's parameters so costs match.
pub fn dummy_password_hash(hasher: &dyn PasswordHasher) -> Result<String, CredentialError> {
    hasher.hash(
        &"plainbase-anti-enumeration-dummy"
            .encode_utf16()
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Argon2PasswordHasher;
    use std::sync::Mutex;

    #[test]
    fn dummy_hash_uses_the_fixed_throwaway_passphrase_once_and_the_supplied_hasher() {
        struct RecordingHasher(Mutex<Vec<Vec<u16>>>);
        impl PasswordHasher for RecordingHasher {
            fn hash(&self, plain: &[u16]) -> Result<String, CredentialError> {
                self.0.lock().unwrap().push(plain.to_vec());
                Ok("supplied PHC".into())
            }
            fn verify(&self, _: &[u16], _: &str) -> Result<bool, CredentialError> {
                panic!("dummy construction must only hash")
            }
        }
        let hasher = RecordingHasher(Mutex::new(vec![]));
        assert_eq!(dummy_password_hash(&hasher).unwrap(), "supplied PHC");
        assert_eq!(
            *hasher.0.lock().unwrap(),
            vec![
                "plainbase-anti-enumeration-dummy"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ]
        );
        let real = Argon2PasswordHasher::with_params(256, 1, 1, 16, 32).unwrap();
        let dummy = dummy_password_hash(&real).unwrap();
        assert!(dummy.starts_with("$argon2id$v=19$m=256,t=1,p=1$"));
        assert!(
            real.verify(
                &"plainbase-anti-enumeration-dummy"
                    .encode_utf16()
                    .collect::<Vec<_>>(),
                &dummy
            )
            .unwrap()
        );
    }
}
