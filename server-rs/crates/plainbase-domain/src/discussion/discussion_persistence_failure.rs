//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionPersistenceFailure.kt`.

use std::error::Error;

/// A discussions.db read or write failed with a SQL error, which is kept as the source. Kotlin wraps only
/// `SQLException`, in `DiscussionDb.writing`, `tryWriting` and `read` (`DiscussionDb.kt:50-68`) and in
/// `JdbcDiscussionRows.kt:202-206`.
///
/// The cause is type-erased because the domain crate cannot name the store's error types.
#[derive(Debug, thiserror::Error)]
#[error("discussion persistence failed")]
pub struct DiscussionPersistenceFailure {
    #[source]
    cause: Box<dyn Error + Send + Sync + 'static>,
}

impl DiscussionPersistenceFailure {
    pub fn new(cause: impl Into<Box<dyn Error + Send + Sync + 'static>>) -> Self {
        Self {
            cause: cause.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_fixed_message_and_the_cause() {
        let failure =
            DiscussionPersistenceFailure::new(std::io::Error::other("fixture write failure"));
        assert_eq!(failure.to_string(), "discussion persistence failed");
        let source = failure.source().expect("cause is kept");
        assert_eq!(source.to_string(), "fixture write failure");
    }
}
