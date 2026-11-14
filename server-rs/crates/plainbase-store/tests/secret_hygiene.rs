//! Token minting and authentication must keep secrets out of tracing messages.

#[path = "support/log_capture.rs"]
mod log_capture;
#[path = "support/policy_db.rs"]
mod policy_db;

use std::sync::Arc;

use log_capture::Capture;
use plainbase_domain::kt::SystemClock;
use plainbase_domain::repository::AgentMode;
use plainbase_domain::service::ApiTokenService;
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::SqlDelightApiTokenRepository;
use serde::Deserialize;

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
            .lines()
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
            .lines()
            .iter()
            .all(|message| !message.contains(&plaintext) && !message.contains(secret_segment))
    );
}
