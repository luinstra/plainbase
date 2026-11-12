//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/PageBytes.kt`.

use sha2::{Digest, Sha256};

use super::ReanchorPage;
use crate::page::Heading;

/// Raw page bytes, their content hash and the re-anchoring view over them.
pub struct PageBytes {
    hash: String,
    page: ReanchorPage,
}

impl PageBytes {
    /// Kotlin's `raw` and `page.raw` are one array; here the page view owns the bytes and [`Self::raw`] reads them.
    pub fn of(raw: Vec<u8>, headings: Vec<Heading>) -> PageBytes {
        let hex: String = Sha256::digest(&raw)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        PageBytes {
            hash: format!("sha256:{hex}"),
            page: ReanchorPage::of(raw, headings),
        }
    }

    pub fn raw(&self) -> &[u8] {
        self.page.raw()
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn page(&self) -> &ReanchorPage {
        &self.page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite: the hash is the FIPS 180-2 SHA-256 test vector for "abc".
    #[test]
    fn the_hash_is_sha256_hex_of_the_raw_bytes() {
        let bytes = PageBytes::of(b"abc".to_vec(), Vec::new());
        assert_eq!(
            bytes.hash(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(bytes.raw(), b"abc");
        assert_eq!(bytes.page().raw(), b"abc");
    }
}
