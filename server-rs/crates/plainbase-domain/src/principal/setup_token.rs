//! Port of `server/src/main/kotlin/com/plainbase/domain/principal/SetupToken.kt`.

use super::CredentialError;

// The one-time setup and reset token value types. Pure domain: the CSPRNG mint lives in the security adapter. Like a
// session token it is one opaque token: the base64url plaintext is conveyed out of band once (CLI stdout for
// bootstrap, conveyed by an admin for a reset), and only its raw SHA-256 (the `setup_tokens` primary key) persists,
// so the plaintext is never re-derivable from a row.

/// A freshly minted setup or reset token. `plaintext` is conveyed out of band once, then never stored.
///
/// Holds secret material, so it derives no `Debug`, `Clone` or `PartialEq`.
pub struct MintedSetupToken {
    pub plaintext: String,
    /// The raw SHA-256 of the plaintext: the `setup_tokens` primary key at rest.
    pub token_hash: [u8; 32],
}

/// Port for minting a one-time setup or reset token from a CSPRNG. Implemented by the security adapter.
pub trait SetupTokenMinter: Send + Sync {
    /// Mints a fresh token. The plaintext is not re-derivable from the hash.
    fn mint(&self) -> Result<MintedSetupToken, CredentialError>;
}
