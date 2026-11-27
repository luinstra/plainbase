//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/ObjectStoreClient.kt`.

use std::error::Error;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use crate::{ClientError, Entry, Listing};

/// Object-safe asynchronous operations, driven by the object transport's private runtime.
pub type ObjectFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, ClientError>> + Send + 'a>>;

/// The S3-compatible operations consumed by the storage hybrid. ETags stay opaque: multipart
/// uploads and server-side encryption mean an ETag is not a locally computable content hash.
/// An SDK-backed client could replace the hand-written S3 client behind this trait.
pub trait ObjectStoreClient: Send + Sync {
    /// Metadata, or `None` for HEAD 404.
    fn head<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, Option<ObjectStat>>;

    /// Bounded object bytes, or `None` for GET 404. The override applies only to this call;
    /// production page callers keep the default cap. Large recovery bundles use `get_to_file`
    /// because their full history can exceed the replacement host's available heap.
    fn get<'a>(
        &'a self,
        key: &'a str,
        max_bytes: Option<i64>,
    ) -> ObjectFuture<'a, Option<FetchedObject>>;

    /// Streams directly to disk without buffering the bundle in memory. Returns false on 404.
    /// Buffering a full-history bundle could exhaust a smaller replacement host's memory and
    /// defeat the boot refusal the bundle exists for.
    /// Large bundles can override the whole-call timeout without raising the socket gap bound.
    #[must_use = "a missing bundle must not be treated as a successful download"]
    fn get_to_file<'a>(
        &'a self,
        key: &'a str,
        target: &'a Path,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, bool>;

    /// Never partially writes on a conditional refusal. Bundles may raise the whole-call timeout.
    fn put<'a>(
        &'a self,
        key: &'a str,
        bytes: &'a [u8],
        condition: PutCondition,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome>;

    /// Streams and hashes a file for an unconditional PUT, so shipping full history cannot
    /// exhaust memory. This is symmetric with the streamed recovery download.
    fn put_from_file<'a>(
        &'a self,
        key: &'a str,
        source: &'a Path,
        content_type: Option<&'a str>,
        request_timeout_millis: Option<u64>,
    ) -> ObjectFuture<'a, PutOutcome>;

    /// Deleting an absent object succeeds, matching S3's idempotent DELETE.
    fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()>;

    /// One URL-encoded ListObjectsV2 page. The caller owns decoding the raw entry keys.
    /// `max_keys` is a test and probe seam.
    fn list<'a>(
        &'a self,
        prefix: &'a str,
        continuation_token: Option<&'a str>,
        max_keys: Option<i32>,
    ) -> ObjectFuture<'a, Listing>;

    fn close(&self);

    /// Test observation of the real transport: `(closed, idle)` when supported.
    #[doc(hidden)]
    #[must_use]
    fn transport_state_for_test(&self) -> Option<(bool, bool)> {
        None
    }
}

/// Keeps pagination and its termination in one place. Each page inherits the parser's refusal
/// of truncation without a continuation token. Actions may issue further asynchronous operations.
pub async fn for_each_listed_object<C, F, Fut>(
    client: &C,
    prefix: &str,
    mut action: F,
) -> Result<(), ClientError>
where
    C: ObjectStoreClient + ?Sized,
    F: FnMut(Entry) -> Fut,
    Fut: Future<Output = Result<(), ClientError>>,
{
    let mut token = None;
    loop {
        let page = client.list(prefix, token.as_deref(), None).await?;
        // Vec preserves the provider's wire order, including across page boundaries.
        for entry in page.contents {
            action(entry).await?;
        }
        if !page.is_truncated {
            return Ok(());
        }
        token = page.next_continuation_token;
    }
}

/// ETags are opaque API tokens, never locally computed hashes (multipart and SSE break that identity).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ObjectStat {
    pub etag: String,
    pub size: i64,
}

// Fetched objects use identity equality in the JVM server, so do not derive value equality here.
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
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[derive(Debug)]
    struct Pages {
        pages: Mutex<VecDeque<Listing>>,
        calls: Mutex<Vec<String>>,
    }

    impl Pages {
        fn new() -> Self {
            let pages = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/object-io/list-pages.xml-lines"
            ));
            assert_eq!(pages.lines().count(), 3);
            Self {
                pages: Mutex::new(
                    pages
                        .lines()
                        .map(|xml| crate::ListResponseParser::parse(xml).unwrap())
                        .collect(),
                ),
                calls: Mutex::new(Vec::new()),
            }
        }
    }

    impl ObjectStoreClient for Pages {
        fn head<'a>(&'a self, _: &'a str) -> ObjectFuture<'a, Option<ObjectStat>> {
            Box::pin(async { Err(ClientError::Protocol("unexpected HEAD".into())) })
        }
        fn get<'a>(
            &'a self,
            _: &'a str,
            _: Option<i64>,
        ) -> ObjectFuture<'a, Option<FetchedObject>> {
            Box::pin(async { Err(ClientError::Protocol("unexpected GET".into())) })
        }
        fn get_to_file<'a>(
            &'a self,
            _: &'a str,
            _: &'a Path,
            _: Option<u64>,
        ) -> ObjectFuture<'a, bool> {
            Box::pin(async { Err(ClientError::Protocol("unexpected GET file".into())) })
        }
        fn put<'a>(
            &'a self,
            _: &'a str,
            _: &'a [u8],
            _: PutCondition,
            _: Option<&'a str>,
            _: Option<u64>,
        ) -> ObjectFuture<'a, PutOutcome> {
            Box::pin(async { Err(ClientError::Protocol("unexpected PUT".into())) })
        }
        fn put_from_file<'a>(
            &'a self,
            _: &'a str,
            _: &'a Path,
            _: Option<&'a str>,
            _: Option<u64>,
        ) -> ObjectFuture<'a, PutOutcome> {
            Box::pin(async { Err(ClientError::Protocol("unexpected PUT file".into())) })
        }
        fn delete<'a>(&'a self, key: &'a str) -> ObjectFuture<'a, ()> {
            Box::pin(async move {
                self.calls.lock().unwrap().push(format!("delete {key}"));
                Ok(())
            })
        }
        fn list<'a>(
            &'a self,
            prefix: &'a str,
            token: Option<&'a str>,
            max_keys: Option<i32>,
        ) -> ObjectFuture<'a, Listing> {
            Box::pin(async move {
                assert_eq!(prefix, "prefix/");
                assert_eq!(max_keys, None);
                self.calls
                    .lock()
                    .unwrap()
                    .push(format!("list {}", token.unwrap_or("none")));
                self.pages
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or_else(|| ClientError::Protocol("unexpected extra page".into()))
            })
        }
        fn close(&self) {}
    }

    #[test]
    fn pagination_visits_every_raw_entry_in_order_and_actions_can_await_more_operations() {
        let client = Pages::new();
        let port: &dyn ObjectStoreClient = &client;
        let io = crate::ObjectIo::new().unwrap();
        io.run(for_each_listed_object(
            port,
            "prefix/",
            |entry| async move { port.delete(&entry.key).await },
        ))
        .unwrap();
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/object-io/list-calls.txt"
        ));
        assert_eq!(expected.lines().count(), 6);
        assert_eq!(
            *client.calls.lock().unwrap(),
            expected.lines().collect::<Vec<_>>()
        );
        assert!(client.pages.lock().unwrap().is_empty());
    }

    #[test]
    fn pagination_propagates_action_and_page_failures_without_fetching_another_page() {
        let client = Pages::new();
        let io = crate::ObjectIo::new().unwrap();
        let error = io
            .run(for_each_listed_object(&client, "prefix/", |_| async {
                Err(ClientError::Protocol("action refused".into()))
            }))
            .unwrap_err();
        assert!(matches!(error, ClientError::Protocol(ref message) if message == "action refused"));
        assert_eq!(client.calls.lock().unwrap().len(), 1);
        assert_eq!(client.pages.lock().unwrap().len(), 2);
        client.pages.lock().unwrap().clear();
        let error = io
            .run(for_each_listed_object(&client, "prefix/", |_| async {
                panic!("no action without a page")
            }))
            .unwrap_err();
        assert!(
            matches!(error, ClientError::Protocol(ref message) if message == "unexpected extra page")
        );
    }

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
