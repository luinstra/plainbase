//! Token minting and authentication must keep secrets out of tracing messages.

#[path = "support/policy_db.rs"]
mod policy_db;

use std::sync::{Arc, Mutex};

use plainbase_domain::kt::SystemClock;
use plainbase_domain::repository::AgentMode;
use plainbase_domain::service::ApiTokenService;
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::SqlDelightApiTokenRepository;
use serde::Deserialize;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<String>>>);

struct Message(String);
impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        }
    }
}

impl Subscriber for Capture {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= &Level::TRACE
    }
    fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
        Interest::sometimes()
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut message = Message(String::new());
        event.record(&mut message);
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(message.0);
    }
}

impl Capture {
    fn capture<T>(&self, body: impl FnOnce() -> T) -> T {
        // Disable tracing's single-dispatch fast path, which consults the registering thread's default.
        let _interest_guard = tracing::Dispatch::new(self.clone());
        tracing::subscriber::with_default(self.clone(), body)
    }
}

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    label: String,
    wrong_secret: String,
    unknown_id: String,
    capture_probe: String,
}

#[test]
fn mint_and_authenticate_never_log_the_plaintext_or_the_secret_segment() {
    let corpus: Corpus =
        serde_json::from_str(include_str!("fixtures/secret-hygiene.json")).unwrap();
    assert_eq!(corpus.cases.len(), 1);
    let case = &corpus.cases[0];
    assert_eq!(
        case.name,
        "mint and authenticate never log the plaintext or the secret segment"
    );
    let service = ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        Arc::new(SqlDelightApiTokenRepository::new(policy_db::memory_db())),
        Arc::new(SystemClock),
    );
    let capture = Capture::default();
    capture.capture(|| tracing::trace!("{}", case.capture_probe));
    assert!(
        capture
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains(&case.capture_probe))
    );
    let plaintext = capture.capture(|| {
        let minted = service
            .mint(&case.label, AgentMode::ReadOnly, None)
            .unwrap();
        service.authenticate(&minted.plaintext).unwrap();
        service
            .authenticate(&format!("pb_{}_{}", minted.id, case.wrong_secret))
            .unwrap();
        service
            .authenticate(&format!("pb_{}_{}", case.unknown_id, case.wrong_secret))
            .unwrap();
        minted.plaintext
    });
    let secret_segment = plaintext.rsplit_once('_').unwrap().1;
    assert!(
        capture
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|message| !message.contains(&plaintext) && !message.contains(secret_segment))
    );
}
