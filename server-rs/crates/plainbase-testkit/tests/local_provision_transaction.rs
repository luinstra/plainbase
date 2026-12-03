//! Local provisioning creates setup tokens with independent single-use and expiration behavior.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use plainbase_cli::cli::AdminCommand;
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_domain::compat;
use plainbase_domain::principal::{CredentialError, PasswordHasher, TokenSecretHasher};
use plainbase_domain::repository::{SetupTokenRepository, StoreError};
use plainbase_domain::service::BootstrapOutcome;
use plainbase_security::TokenHasher;
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightSetupTokenRepository};
use plainbase_testkit::write_page;

#[path = "support/command.rs"]
pub mod command;

use command::{
    AdmissionOutput, CommandFixtureError, setup_service_fixture,
    setup_service_fixture_with_password_hasher,
};

const OWNER_BYTES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/local_provision_transaction/owner.md"
));

fn with_builtin_fixture(
    run: impl FnOnce(&Path, &InvocationInputs, &PlainbaseConfig) -> Result<(), CommandFixtureError>,
) -> Result<(), CommandFixtureError> {
    let base = tempfile::Builder::new()
        .prefix("pb-provision-case")
        .tempdir()?;
    let base_path = base.path().canonicalize()?;
    let content = base_path.join("content");
    let state = base_path.join("state");
    fs::create_dir(&content)?;
    fs::create_dir(&state)?;
    write_page(&content, "owner.md", OWNER_BYTES)?;
    write_page(&state, "plainbase.toml", "[auth]\nmode = \"builtin\"\n")?;
    let inputs = InvocationInputs::new(
        [
            (
                "DATA_DIR".into(),
                state.to_str().ok_or("expected a UTF-8 state path")?.into(),
            ),
            (
                "CONTENT_DIR".into(),
                content
                    .to_str()
                    .ok_or("expected a UTF-8 content path")?
                    .into(),
            ),
        ]
        .into(),
        base_path.clone(),
        base_path,
    )?;
    let builtin = inputs.load()?;
    // Start with the normal persisted schema and no users or tokens.
    DatabaseFactory::create_driver(&builtin.app_database_path())?.close()?;
    run(&content, &inputs, &builtin)
}

fn run_setup_token(
    inputs: &InvocationInputs,
    builtin: &PlainbaseConfig,
    output: &AdmissionOutput,
) -> Result<i32, CommandFixtureError> {
    AdminCommand::run(
        &["setup-token".into()],
        builtin,
        output,
        || Ok(Some(inputs.load()?)),
        DatabaseFactory::create_driver,
    )
}

#[test]
fn empty_state_baseline_comes_from_disk_and_explicit_builtin_tokens_retain_independent_single_use_behavior()
-> Result<(), CommandFixtureError> {
    with_builtin_fixture(|content, inputs, builtin| {
        let run = |output| run_setup_token(inputs, builtin, output);
        let first = AdmissionOutput::default();
        assert_eq!(run(&first)?, 0);
        let offline = AdmissionOutput::default();
        assert_eq!(run(&offline)?, 0);
        let first_output = first.results();
        let second_output = offline.results();
        let first = compat::lines(&first_output)
            .next()
            .expect("first setup token");
        let second = compat::lines(&second_output)
            .next()
            .expect("second setup token");

        let database_path = builtin.app_database_path();
        let db = Arc::new(DatabaseFactory::create_driver(&database_path)?);
        let (setup, _) = setup_service_fixture(&db);
        let password: Vec<_> = "pw".encode_utf16().collect();
        assert!(matches!(
            setup.consume_bootstrap(first, "first", &password)?,
            BootstrapOutcome::Created { .. }
        ));
        assert_eq!(
            setup.consume_bootstrap(first, "replay", &password)?,
            BootstrapOutcome::TokenInvalid
        );
        assert_eq!(
            setup.consume_bootstrap(second, "first", &password)?,
            BootstrapOutcome::UsernameExists
        );
        // The duplicate username must leave the second token available for a fresh username.
        assert!(matches!(
            setup.consume_bootstrap(second, "second", &password)?,
            BootstrapOutcome::Created { .. }
        ));
        db.close()?;

        assert_eq!(run(&AdmissionOutput::default())?, 2);
        assert_eq!(fs::read(content.join("owner.md"))?, OWNER_BYTES.as_bytes());
        Ok(())
    })
}

struct NoPasswordHashing;

impl PasswordHasher for NoPasswordHashing {
    fn hash(&self, _: &[u16]) -> Result<String, CredentialError> {
        panic!("expired token reached password hashing");
    }

    fn verify(&self, _: &[u16], _: &str) -> Result<bool, CredentialError> {
        panic!("expired token reached password verification");
    }
}

#[test]
fn expired_cli_bootstrap_token_is_rejected_before_hashing_without_writes()
-> Result<(), CommandFixtureError> {
    with_builtin_fixture(|_, inputs, builtin| {
        let output = AdmissionOutput::default();
        assert_eq!(run_setup_token(inputs, builtin, &output)?, 0);
        let stdout = output.results();
        let token = compat::lines(&stdout).next().expect("printed setup token");
        let token_hash = TokenHasher.hash(token.as_bytes());

        let database_path = builtin.app_database_path();
        let db = Arc::new(DatabaseFactory::create_driver(&database_path)?);
        db.autocommit::<_, StoreError>(|connection| {
            let updated = connection
                .execute(
                    "UPDATE setup_tokens SET expires_at = 0 WHERE token_hash = ?1",
                    [token_hash.as_slice()],
                )
                .map_err(|err| StoreError::caused_by(err.to_string(), err))?;
            assert_eq!(updated, 1);
            Ok(())
        })?;
        let tokens = SqlDelightSetupTokenRepository::new(Arc::clone(&db));
        let stored = tokens.find_by_token_hash(&token_hash)?.unwrap();
        let (setup, _) =
            setup_service_fixture_with_password_hasher(&db, Arc::new(NoPasswordHashing));
        let password: Vec<_> = "pw".encode_utf16().collect();
        assert_eq!(
            setup.consume_bootstrap(token, "expired", &password)?,
            BootstrapOutcome::TokenInvalid
        );
        let after = tokens.find_by_token_hash(&token_hash)?.unwrap();
        assert_eq!(after.used_at, None);
        assert_eq!(after.expires_at, stored.expires_at);
        db.autocommit::<_, StoreError>(|connection| {
            for table in ["users", "subject_role", "sessions"] {
                let count: i64 = connection
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                        row.get(0)
                    })
                    .map_err(|err| StoreError::caused_by(err.to_string(), err))?;
                assert_eq!(count, 0, "unexpected write to {table}");
            }
            Ok(())
        })?;
        db.close()?;
        Ok(())
    })
}
