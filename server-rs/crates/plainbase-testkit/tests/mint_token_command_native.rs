//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/MintTokenCommandNativeTest.kt`.
//!
//! Exercise the offline CLI with real OS entropy, SHA-256 and SQLite schema creation. A fresh
//! driver must recognize the printed token using the hash persisted by the command.

use std::sync::Arc;

use plainbase_cli::cli::AdminCommand;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::kt::{self, SystemClock};
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::ApiTokenRepository;
use plainbase_domain::service::ApiTokenService;
use plainbase_security::{ApiTokenMinter, TokenHasher};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightApiTokenRepository};
use regex::Regex;

#[path = "support/command.rs"]
pub mod command;

use command::{CommandFixtureError, NativeCommandOutputCapture};

#[test]
fn admin_mint_token_prints_a_recoverable_token_whose_plaintext_is_never_persisted()
-> Result<(), CommandFixtureError> {
    let data = tempfile::Builder::new()
        .prefix("pb-native-admin-data")
        .tempdir()?;
    let config = PlainbaseConfig::new(
        data.path().join("content"),
        data.path().to_owned(),
        "127.0.0.1".to_owned(),
        0,
    );
    let out = NativeCommandOutputCapture::default().capture_stdout(|capture| {
        let exit = AdminCommand::run(
            &["mint-token".into(), "ci-bot".into()],
            &config,
            &capture.current(),
            || Ok(Some(config.clone())),
            DatabaseFactory::create_driver,
        );
        assert_eq!(exit.expect("capture admin mint-token output"), 0);
    });
    let token = kt::lines(&out)
        .find(|line| line.starts_with("pb_"))
        .expect("printed API token");
    assert!(Regex::new(r"^pb_[A-Za-z0-9_-]+_[A-Za-z0-9_-]+$")?.is_match(token));

    let db = Arc::new(DatabaseFactory::create_driver(&config.app_database_path())?);
    let repo = Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(&db)));
    let service = ApiTokenService::new(
        Arc::new(ApiTokenMinter::default()),
        Arc::new(TokenHasher),
        repo.clone(),
        Arc::new(SystemClock),
    );
    assert!(
        matches!(service.authenticate(token)?, Principal::Agent(_)),
        "minted token did not authenticate"
    );

    // The list surface exposes metadata. Only the by-id lookup exposes the persisted hash.
    let rows = service.list()?;
    assert_eq!(rows.len(), 1);
    let stored = repo.find_by_id(&rows[0].id)?.expect("persisted API token");
    assert_eq!(stored.secret_hash.len(), 32);
    assert!(token.as_bytes() != stored.secret_hash.as_slice());
    db.close()?;
    data.close()?;
    Ok(())
}
