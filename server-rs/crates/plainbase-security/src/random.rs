use plainbase_domain::principal::CredentialError;

/// Injectable cryptographic random-byte source.
pub type RandomBytes = dyn Fn(&mut [u8]) -> Result<(), CredentialError> + Send + Sync;

pub(crate) fn secure_random(bytes: &mut [u8]) -> Result<(), CredentialError> {
    getrandom::fill(bytes).map_err(|error| CredentialError::Random(error.to_string()))
}
