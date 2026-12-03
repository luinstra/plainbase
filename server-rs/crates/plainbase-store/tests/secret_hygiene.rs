//! Token minting and authentication must keep secrets out of tracing messages.

#[path = "support/log_capture.rs"]
mod log_capture;
#[path = "support/policy_db.rs"]
mod policy_db;

use std::sync::Arc;

use log_capture::Capture;
use plainbase_domain::compat::SystemClock;
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::AgentMode;
use plainbase_domain::service::ApiTokenService;
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::SqlDelightApiTokenRepository;
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    cases: Vec<Case>,
    format_cases: Vec<FormatCase>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    label: String,
    wrong_secret: String,
    unknown_id: String,
    capture_probe: String,
}

#[derive(Deserialize)]
struct FormatCase {
    name: String,
    plaintext: String,
    expected_secret: String,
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
        Arc::new(ApiTokenMinter::new(
            TokenHasher,
            Arc::new(|bytes| {
                match bytes.len() {
                    8 => bytes.fill(0x11),
                    32 => {
                        bytes.fill(0xff);
                        bytes[31] = 0xfb;
                    }
                    _ => panic!("unexpected random byte request length"),
                }
                Ok(())
            }),
        )),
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
        let authenticated = service.authenticate(&minted.plaintext).unwrap();
        assert!(
            matches!(authenticated, Principal::Agent(_)),
            "minted token must authenticate as an agent"
        );
        let wrong_secret_result = service
            .authenticate(&format!("pb_{}_{}", minted.id, case.wrong_secret))
            .unwrap();
        assert!(
            matches!(wrong_secret_result, Principal::Anonymous),
            "wrong secret must authenticate as anonymous"
        );
        let unknown_id_result = service
            .authenticate(&format!("pb_{}_{}", case.unknown_id, case.wrong_secret))
            .unwrap();
        assert!(
            matches!(unknown_id_result, Principal::Anonymous),
            "unknown id must authenticate as anonymous"
        );
        minted.plaintext
    });
    let secret_segment = secret_segment(&plaintext);
    assert!(
        capture
            .lines()
            .iter()
            .all(|message| !message.contains(&plaintext) && !message.contains(secret_segment)),
        "tracing must not contain the plaintext token or whole secret segment"
    );
    assert!(
        secret_segment.len() == 43,
        "whole secret must be 43 characters"
    );
    assert_eq!(corpus.format_cases.len(), 5);
    let repeated_underscores = corpus
        .format_cases
        .iter()
        .find(|case| case.name == "repeated underscores")
        .expect("repeated-underscore format fixture must exist");
    assert!(
        secret_segment == repeated_underscores.expected_secret,
        "minted secret must match the repeated-underscore fixture"
    );
}

#[test]
fn extracts_whole_secret_segment_for_valid_token_shapes() {
    let corpus: Corpus =
        serde_json::from_str(include_str!("fixtures/secret-hygiene.json")).unwrap();
    assert_eq!(corpus.cases.len(), 1);
    assert_eq!(corpus.format_cases.len(), 5);
    for case in &corpus.format_cases {
        assert!(
            secret_segment(&case.plaintext) == case.expected_secret,
            "whole secret extraction: {}",
            case.name
        );
    }
}

fn secret_segment(plaintext: &str) -> &str {
    plaintext
        .strip_prefix("pb_")
        .unwrap()
        .split_once('_')
        .unwrap()
        .1
}
