//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/ObjectStoreClient.kt`.

use std::error::Error;

/// ETags are opaque API tokens, never locally computed hashes (multipart and SSE break that identity).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectStat {
    pub etag: String,
    pub size: i64,
}

// hazard 13: Kotlin's ordinary class has identity equality, so do not derive value equality here.
#[derive(Debug)]
pub struct FetchedObject {
    pub bytes: Vec<u8>,
    pub etag: String,
}

/// Conditional writes support CAS replacement and exclusive creation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PutCondition {
    /// Unconditional write.
    None,
    /// CAS replace using the opaque ETag from a previous read (`If-Match`).
    IfMatch { etag: String },
    /// Exclusive create (`If-None-Match: *`).
    IfAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PutOutcome {
    Stored(Stored),
    /// Keep the provider's raw status: R2 and S3 differ on 409 versus 412 for concurrent creation.
    /// The content-store outcome mapping owns its interpretation.
    PreconditionFailed {
        status: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stored {
    pub etag: String,
}

/// An unexpected response: wrong status, refused LIST shape, or missing ETag.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ObjectStoreException {
    message: String,
    #[source]
    source: Option<Box<dyn Error + Send + Sync + 'static>>,
}

impl ObjectStoreException {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            source: None,
        }
    }

    pub fn with_source(
        message: impl Into<String>,
        source: impl Into<Box<dyn Error + Send + Sync + 'static>>,
    ) -> Self {
        Self {
            message: message.into(),
            source: Some(source.into()),
        }
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unexpected_response_keeps_its_message_and_optional_cause() {
        let failure = ObjectStoreException::new("missing etag");
        assert_eq!(failure.message(), "missing etag");
        assert_eq!(failure.to_string(), "missing etag");
        assert!(failure.source().is_none());
        let failure = ObjectStoreException::with_source("refused LIST", failure);
        assert_eq!(failure.to_string(), "refused LIST");
        assert!(failure.source().unwrap().is::<ObjectStoreException>());
        assert_eq!(failure.source().unwrap().to_string(), "missing etag");
    }
}
