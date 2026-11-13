/// Injectable cryptographic random-byte source.
pub type RandomBytes = dyn Fn(&mut [u8]) + Send + Sync;

pub(crate) fn secure_random(bytes: &mut [u8], failure_message: &str) {
    // The hashing and minting ports and CSRF issuance have no error channel for OS randomness failure.
    getrandom::fill(bytes).expect(failure_message);
}
