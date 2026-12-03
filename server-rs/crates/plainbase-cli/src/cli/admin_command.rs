//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/AdminCommand.kt`.

use std::collections::HashSet;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;
use std::sync::Arc;

use clap::{Command, CommandFactory, Parser};
use plainbase_config::{AuthMode, ConfigLoader, InvocationInputs, PlainbaseConfig};
use plainbase_domain::compat::{self, Clock, SystemClock};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::MintedSetupToken;
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, Role, RoleRepository, StoreError, UserRepository,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, Permalink, RootName, RootRegistry, RootedPageId,
};
use plainbase_domain::service::{
    ApiTokenService, SessionService, SetupService, SetupServicePorts, UuidV7IdProvider,
};
use plainbase_fs::{DataDirLock, Marker};
use plainbase_protocol::wire_instant_text;
use plainbase_security::{
    ApiTokenMinter, Argon2PasswordHasher, SessionTokenMinter, SetupTokenMinter, TokenHasher,
};
use plainbase_store::sqldelight::{
    AppDb, AppDbCleanupFailure, DatabaseFactory, SqlDelightApiTokenRepository,
    SqlDelightRoleRepository, SqlDelightSessionRepository, SqlDelightSetupTokenRepository,
    SqlDelightUserRepository,
};

use crate::runtime::ContentRepositories;

use super::CommandOutput;
use super::argv::{TailKind, parse_tail, render_command_help};

type BoxError = Box<dyn Error + Send + Sync>;
type CommandResult = Result<i32, BoxError>;

/// Offline credential, role and binding administration.
#[derive(Debug)]
pub struct AdminCommand;

impl AdminCommand {
    pub(super) fn help_command() -> Command {
        Command::new("admin")
            .bin_name("plainbase admin")
            .about("Manage credentials, roles and page retirements.")
            .subcommand_required(true)
            .subcommands([
                MintTokenArgs::command(),
                RevokeTokenArgs::command(),
                ListTokensArgs::command(),
                GrantRoleArgs::command(),
                ForceRetireArgs::command(),
                SetupTokenArgs::command(),
            ])
    }

    /// Reads installed configuration before choosing an admin subcommand.
    pub fn run_as_main(args: &[OsString], output: &dyn CommandOutput) -> CommandResult {
        let inputs = InvocationInputs::capture()?;
        let Some(config) = load_config(&inputs, output)? else {
            return Ok(1);
        };
        // Force-retire checks the current registry under the roots lock. A root could have
        // been removed since this invocation first read the configuration.
        Self::run(
            args,
            &config,
            output,
            || load_config(&inputs, output),
            DatabaseFactory::create_driver,
        )
    }

    /// Runs against supplied configuration and an opener, so a direct caller can observe
    /// the database lifecycle. The reload is used only by force-retire.
    pub fn run(
        args: &[OsString],
        config: &PlainbaseConfig,
        output: &dyn CommandOutput,
        reload_config: impl FnOnce() -> Result<Option<PlainbaseConfig>, BoxError>,
        driver_factory: impl FnOnce(&Path) -> Result<AppDb, StoreError>,
    ) -> CommandResult {
        Self::run_with_minter(
            args,
            config,
            output,
            reload_config,
            driver_factory,
            ApiTokenMinter::default,
            DataDirLock::release,
        )
    }

    fn run_with_minter(
        args: &[OsString],
        config: &PlainbaseConfig,
        output: &dyn CommandOutput,
        reload_config: impl FnOnce() -> Result<Option<PlainbaseConfig>, BoxError>,
        driver_factory: impl FnOnce(&Path) -> Result<AppDb, StoreError>,
        minter: impl FnOnce() -> ApiTokenMinter,
        release_data_lock: impl FnOnce(DataDirLock) -> io::Result<()>,
    ) -> CommandResult {
        if let Some(help) = render_command_help(Self::help_command, args) {
            output.result(help.trim_end_matches('\n'), true)?;
            return Ok(0);
        }
        let outcome = catch_command(|| {
            let Some((subcommand, tail)) = args.split_first() else {
                return admin_usage(output);
            };
            if subcommand == "setup-token" {
                // Bootstrap checks its tail and auth mode before taking its own lock.
                return setup_token(config, tail, output);
            }
            // Validate the name first so a held server lock cannot mask a usage refusal.
            let Some(name) = subcommand.to_str() else {
                return admin_usage(output);
            };
            let Some(command) = LockedCommand::from_name(name) else {
                return admin_usage(output);
            };
            // Even a read-only command takes the lock. Opening its writable driver can migrate
            // the app database, so a running server must exclude the opener itself.
            let Some(lock) = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)? else {
                output.error(&format!(
                    "admin {name}: a Plainbase server is holding {} \u{2014} stop it before running this command",
                    config.data_dir.display()
                ))?;
                return Ok(1);
            };
            with_lock(
                || {
                    let database = driver_factory(&config.app_database_path())?;
                    with_driver(database, |database| {
                        let token_service = ApiTokenService::new(
                            Arc::new(minter()),
                            Arc::new(TokenHasher),
                            Arc::new(SqlDelightApiTokenRepository::new(Arc::clone(database))),
                            Arc::new(SystemClock),
                        );
                        let roles = SqlDelightRoleRepository::new(Arc::clone(database));
                        // Tail validation occurs after the opener, including for reads and usage errors.
                        match command {
                            LockedCommand::MintToken => mint_token(&token_service, tail, output),
                            LockedCommand::RevokeToken => {
                                revoke_token(&token_service, tail, output)
                            }
                            LockedCommand::ListTokens => list_tokens(&token_service, tail, output),
                            LockedCommand::GrantRole => grant_role(&roles, tail, output),
                            LockedCommand::ForceRetire => {
                                force_retire(database, config, reload_config, tail, output)
                            }
                        }
                    })
                },
                || release_data_lock(lock),
            )
        });

        let Err(error) = outcome else {
            return outcome;
        };
        let mut chain = compat::error_chain(error.as_ref());
        append_cleanup_errors(error.as_ref(), &mut chain);
        tracing::error!(error = %chain, "admin command failed");
        output.error("admin: unexpected failure")?;
        Ok(1)
    }

    /// Mints a bootstrap token while the caller owns the data lock and its app driver.
    /// Builds the service and obtains entropy outside database transactions.
    pub fn mint_bootstrap_already_locked(
        database: &Arc<AppDb>,
        allow_existing_admin: bool,
    ) -> Result<Option<MintedSetupToken>, StoreError> {
        let users = Arc::new(SqlDelightUserRepository::new(Arc::clone(database)));
        if !allow_existing_admin && users.count_enabled_admins()? > 0 {
            return Ok(None);
        }
        setup_service(database, users)
            .mint_bootstrap_token()
            .map(Some)
    }
}

fn load_config(
    inputs: &InvocationInputs,
    output: &dyn CommandOutput,
) -> Result<Option<PlainbaseConfig>, BoxError> {
    let mut publication = Ok(());
    let config = ConfigLoader::load_for_command(
        "admin",
        |line| publication = output.error(&line),
        || inputs.load(),
    )?;
    publication?;
    Ok(config)
}

fn catch_command(run: impl FnOnce() -> CommandResult) -> CommandResult {
    match catch_unwind(AssertUnwindSafe(run)) {
        Ok(result) => result,
        Err(payload) => Err(payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload")
            .into()),
    }
}

#[derive(Debug)]
struct LockCleanupFailure {
    primary: BoxError,
    cleanup: io::Error,
}

impl fmt::Display for LockCleanupFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.primary, formatter)
    }
}

impl Error for LockCleanupFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.primary.as_ref())
    }
}

fn with_lock(
    run: impl FnOnce() -> CommandResult,
    release: impl FnOnce() -> io::Result<()>,
) -> CommandResult {
    let result = catch_command(run);
    match (result, release()) {
        (result, Ok(())) => result,
        (Ok(_), Err(cleanup)) => Err(cleanup.into()),
        (Err(primary), Err(cleanup)) => Err(Box::new(LockCleanupFailure { primary, cleanup })),
    }
}

fn append_cleanup_errors(error: &(dyn Error + 'static), chain: &mut String) {
    // Inner cleanup runs before outer cleanup.
    if let Some(source) = error.source() {
        append_cleanup_errors(source, chain);
    }
    if let Some(failure) = error.downcast_ref::<LockCleanupFailure>() {
        chain.push_str("; suppressed: ");
        chain.push_str(&compat::error_chain(&failure.cleanup));
    }
    let database_cleanup = error
        .downcast_ref::<AppDbCleanupFailure<StoreError>>()
        .map(|failure| &failure.suppressed)
        .or_else(|| {
            error
                .downcast_ref::<AppDbCleanupFailure<Arc<StoreError>>>()
                .map(|failure| &failure.suppressed)
        });
    for cleanup in database_cleanup.into_iter().flatten() {
        chain.push_str("; suppressed: ");
        chain.push_str(&compat::error_chain(cleanup.as_ref()));
        append_cleanup_errors(cleanup.as_ref(), chain);
    }
}

fn with_driver(database: AppDb, run: impl FnOnce(&Arc<AppDb>) -> CommandResult) -> CommandResult {
    let database = Arc::new(database);
    let outcome = catch_unwind(AssertUnwindSafe(|| run(&database)));
    // Closing the driver is part of the command result and happens while the lock is held,
    // even during a panic. A close failure takes precedence, as it does in a finally block.
    database.close()?;
    match outcome {
        Ok(result) => result,
        Err(payload) => resume_unwind(payload),
    }
}

#[derive(Debug, Clone, Copy)]
enum LockedCommand {
    MintToken,
    RevokeToken,
    ListTokens,
    GrantRole,
    ForceRetire,
}

impl LockedCommand {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "mint-token" => Self::MintToken,
            "revoke-token" => Self::RevokeToken,
            "list-tokens" => Self::ListTokens,
            "grant-role" => Self::GrantRole,
            "force-retire" => Self::ForceRetire,
            _ => return None,
        })
    }
}

fn admin_usage(output: &dyn CommandOutput) -> CommandResult {
    usage(
        output,
        &format!(
            "usage: plainbase admin <mint-token <label> [{}] | revoke-token <id> | \
             list-tokens | grant-role <issuer> <external_id> <{}> | force-retire <root> <id> | setup-token [--force]>",
            mode_usage(),
            role_usage(),
        ),
    )
}

fn usage(output: &dyn CommandOutput, message: &str) -> CommandResult {
    output.error(message)?;
    Ok(2)
}

#[derive(Debug, Parser)]
#[command(name = "mint-token", about = "Create an API token for an agent.")]
struct MintTokenArgs {
    label: String,
    #[arg(help = "Use READ_ONLY, PROPOSE or COMMIT. Defaults to READ_ONLY.")]
    mode: Option<String>,
}

fn mint_token(
    service: &ApiTokenService,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    let Ok(MintTokenArgs { label, mode }) = parse_tail(None, tail, TailKind::Flagless) else {
        return usage(
            output,
            &format!(
                "usage: plainbase admin mint-token <label> [{}]",
                mode_usage()
            ),
        );
    };
    let mode = match mode {
        None => AgentMode::ReadOnly,
        Some(raw) => {
            let normalized = compat::uppercase(compat::trim(&raw)).replace('-', "_");
            let Some(mode) = AgentMode::value_of(&normalized) else {
                return usage(
                    output,
                    &format!(
                        "unknown mode '{raw}' \u{2014} legal values: {}",
                        mode_usage()
                    ),
                );
            };
            mode
        }
    };
    let minted = service.mint(&label, mode, None)?;
    output.result(
        &format!(
            "token id: {} (label: {label}, mode: {})",
            minted.id,
            mode.name().to_ascii_lowercase()
        ),
        true,
    )?;
    // Only the result stream receives plaintext. The store keeps only the hash.
    output.result(&minted.plaintext, true)?;
    output.result(
        "store this now \u{2014} it is not recoverable; the server keeps only its hash",
        true,
    )?;
    Ok(0)
}

#[derive(Debug, Parser)]
#[command(name = "revoke-token", about = "Revoke an API token by its ID.")]
struct RevokeTokenArgs {
    id: String,
}

fn revoke_token(
    service: &ApiTokenService,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    let Ok(RevokeTokenArgs { id }) = parse_tail(None, tail, TailKind::Flagless) else {
        return usage(output, "usage: plainbase admin revoke-token <id>");
    };
    // The store treats an unknown id as a successful no-op.
    service.revoke(&id)?;
    output.result(&format!("revoked token id: {id}"), true)?;
    Ok(0)
}

#[derive(Debug, Parser)]
#[command(name = "list-tokens", about = "List API token metadata.")]
struct ListTokensArgs {}

fn list_tokens(
    service: &ApiTokenService,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    if parse_tail::<ListTokensArgs>(None, tail, TailKind::Empty).is_err() {
        return usage(output, "usage: plainbase admin list-tokens");
    }
    let rows = service.list()?;
    output.result(&format!("tokens: {}", rows.len()), true)?;
    for row in rows {
        output.result(&format!("  {}", describe_token(&row)), true)?;
    }
    Ok(0)
}

/// Formats only stored metadata, in the same timestamp form as the other command output.
fn describe_token(row: &ApiTokenMeta) -> String {
    let mut description = format!(
        "{} label={} mode={} created={}",
        row.id,
        row.agent_label,
        row.mode.name().to_ascii_lowercase(),
        wire_instant_text(row.created_at)
    );
    for (label, at) in [
        (" lastUsed=", row.last_used_at),
        (" expires=", row.expires_at),
        (" REVOKED@", row.revoked_at),
    ] {
        if let Some(at) = at {
            description.push_str(label);
            description.push_str(&wire_instant_text(at));
        }
    }
    description
}

#[derive(Debug, Parser)]
#[command(
    name = "grant-role",
    about = "Set a role for a user identified by issuer and external ID."
)]
struct GrantRoleArgs {
    issuer: String,
    external_id: String,
    #[arg(help = "Use VIEWER, EDITOR or ADMIN.")]
    role: String,
}

/// Seeds the first admin for any issuer, including a proxy identity, and recovers an admin
/// whose builtin account lost its role.
fn grant_role(
    roles: &dyn RoleRepository,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    let Ok(GrantRoleArgs {
        issuer,
        external_id,
        role: raw_role,
    }) = parse_tail(None, tail, TailKind::Flagless)
    else {
        return usage(
            output,
            &format!(
                "usage: plainbase admin grant-role <issuer> <external_id> <{}>",
                role_usage()
            ),
        );
    };
    let Some(role) = Role::value_of(&compat::uppercase(compat::trim(&raw_role))) else {
        return usage(
            output,
            &format!(
                "unknown role '{raw_role}' \u{2014} legal values: {}",
                role_usage()
            ),
        );
    };
    roles.upsert(&issuer, &external_id, role, SystemClock.now())?;
    output.result(
        &format!(
            "granted role {} to {issuer}/{external_id}",
            role.name().to_ascii_lowercase()
        ),
        true,
    )?;
    Ok(0)
}

#[derive(Debug, Parser)]
#[command(
    name = "force-retire",
    about = "Retire a page binding in the specified root."
)]
struct ForceRetireArgs {
    root: String,
    id: String,
}

fn force_retire(
    database: &Arc<AppDb>,
    config: &PlainbaseConfig,
    reload_config: impl FnOnce() -> Result<Option<PlainbaseConfig>, BoxError>,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    fn parse(tail: &[OsString]) -> Option<(RootName, PageId)> {
        let ForceRetireArgs { root, id } = parse_tail(None, tail, TailKind::Flagless).ok()?;
        Some((RootName::of(&root)?, PageId::of(&id)?))
    }

    let Some((root, id)) = parse(tail) else {
        return usage(output, "usage: plainbase admin force-retire <root> <id>");
    };
    // Root removal holds only the roots lock. Hold it across the fresh registration check and
    // retirement so the command cannot promise a 410 for a detached root. No command takes
    // these locks in the opposite order.
    let Some(roots_lock) = DataDirLock::try_acquire(&config.data_dir, Marker::Roots)? else {
        let marker = config.data_dir.join(Marker::Roots.file_name());
        output.error(&format!(
            "admin force-retire: a `plainbase root` command is holding {} \u{2014} retry once it finishes",
            marker.display()
        ))?;
        return Ok(1);
    };
    with_lock(
        || {
            let Some(reloaded) = reload_config()? else {
                return Ok(1);
            };
            if RootRegistry::of(reloaded.roots.list().to_vec())?
                .by_name(&root)
                .is_none()
            {
                output.error(&format!(
                    "admin force-retire: root '{root}' is not registered; re-add it before retiring its pages"
                ))?;
                return Ok(1);
            }
            retire(database, root, id, output)
        },
        || roots_lock.release(),
    )
}

fn retire(
    database: &Arc<AppDb>,
    root: RootName,
    id: PageId,
    output: &dyn CommandOutput,
) -> CommandResult {
    let ContentRepositories {
        id_map,
        retirements,
        ..
    } = ContentRepositories::new(Arc::clone(database));
    // Capture both stamps before reading the binding. A later restore advances the epoch so
    // applying this proof cannot remove its binding or dirty row. Any intervening same-root save
    // can also cause refusal because the epoch covers the whole root.
    let observation = retirements.observation(&root)?;
    let epoch = retirements.binding_epoch(&root)?;
    let Some(binding) = id_map.binding_in_root(&root, id)? else {
        if let Some(tombstone) = id_map.retired_at(&root, id)? {
            output.result(&format!("already retired at {}", tombstone.path.path), true)?;
            return Ok(0);
        }
        output.error(&format!(
            "admin force-retire: no live binding for {id} in root '{root}'"
        ))?;
        return Ok(1);
    };
    let path = binding.path.path;
    let proof = AbsenceProof::accepted(
        root.clone(),
        AcceptedSource::Operator,
        observation,
        epoch,
        [BindingRef {
            path: path.clone(),
            id,
        }]
        .into_iter()
        .collect(),
    )?;
    // This command witnesses no tree. An explicit operator decision is accepted even when the
    // root is unavailable, so the apply gate only needs availability for inferred proofs.
    let retired = retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
    let permalink = Permalink::of(&root, id);
    if !retired.contains(&RootedPageId {
        root: root.clone(),
        id,
    }) {
        output.error(&format!(
            "admin force-retire: refused to retire {id} in root '{root}' (freshness or binding re-read)"
        ))?;
        return Ok(1);
    }
    output.result(
        &format!(
            "force-retired {id} in root '{root}' (last at {path}); {permalink} now answers 410 \
             for a snapshot-absent page. If the file is still present, the next pass reclaims the id \
             at its own (root, path)."
        ),
        true,
    )?;
    Ok(0)
}

#[derive(Debug, Parser)]
#[command(
    name = "setup-token",
    about = "Create a setup token for builtin authentication."
)]
struct SetupTokenArgs {
    /// Allow token creation when an enabled administrator already exists.
    #[arg(long)]
    force: bool,
}

fn setup_token(
    config: &PlainbaseConfig,
    tail: &[OsString],
    output: &dyn CommandOutput,
) -> CommandResult {
    let Ok(SetupTokenArgs { force }) =
        parse_tail(None, tail, TailKind::Flagged { native_path: None })
    else {
        return usage(output, "usage: plainbase admin setup-token [--force]");
    };
    if config.auth.mode != AuthMode::Builtin {
        return usage(
            output,
            &format!(
                "setup-token requires auth.mode=builtin (current: {}); a proxy/off first admin is seeded with `plainbase admin grant-role`",
                config.auth.mode.name().to_ascii_lowercase()
            ),
        );
    }
    // Driver creation can migrate the database, so even bootstrap must acquire the lock first.
    let Some(lock) = DataDirLock::try_acquire(&config.data_dir, Marker::DataDir)? else {
        output.error(&format!(
            "setup-token: a Plainbase server is holding {} \u{2014} stop it before minting",
            config.data_dir.display()
        ))?;
        return Ok(1);
    };
    with_lock(
        || {
            let database = DatabaseFactory::create_driver(&config.app_database_path())?;
            with_driver(database, |database| {
                let Some(minted) = AdminCommand::mint_bootstrap_already_locked(database, force)?
                else {
                    return usage(
                        output,
                        "an enabled admin already exists; refusing to mint a bootstrap token (use --force to re-mint for recovery)",
                    );
                };
                output.result(&minted.plaintext, true)?;
                output.result(
                    concat!(
                        "store this now; it is not recoverable. Open the builtin server's Set up ",
                        "an account action and enter this token, or use POST /api/v1/setup/consume ",
                        "to create the first admin."
                    ),
                    true,
                )?;
                Ok(0)
            })
        },
        || lock.release(),
    )
}

fn setup_service(database: &Arc<AppDb>, users: Arc<SqlDelightUserRepository>) -> SetupService {
    let hasher = Arc::new(TokenHasher);
    let clock = Arc::new(SystemClock);
    let sessions = Arc::new(SessionService::new(
        Arc::new(SessionTokenMinter::default()),
        hasher.clone(),
        Arc::new(SqlDelightSessionRepository::new(Arc::clone(database))),
        clock.clone(),
    ));
    SetupService::new(SetupServicePorts {
        minter: Arc::new(SetupTokenMinter::default()),
        hasher,
        setup_tokens: Arc::new(SqlDelightSetupTokenRepository::new(Arc::clone(database))),
        users,
        sessions,
        password_hasher: Arc::new(Argon2PasswordHasher::new()),
        id_provider: Arc::new(UuidV7IdProvider),
        transactions: database.clone(),
        clock,
    })
}

fn mode_usage() -> String {
    AgentMode::ENTRIES
        .map(|mode| mode.name().to_ascii_lowercase().replace('_', "-"))
        .join("|")
}

fn role_usage() -> String {
    Role::ENTRIES
        .map(|role| role.name().to_ascii_lowercase())
        .join("|")
}

#[cfg(test)]
mod tests {
    use plainbase_domain::principal::CredentialError;
    use plainbase_domain::repository::ApiTokenRepository;
    use plainbase_security::RandomBytes;
    use tracing::Level;

    use super::*;
    use crate::cli::{CommandStream, StreamCommandOutput, WriteIntent};

    fn assert_contained_mint_failure(
        random: Arc<RandomBytes>,
        release_data_lock: impl FnOnce(DataDirLock) -> io::Result<()>,
        expected_error: &str,
    ) {
        let data = tempfile::tempdir().unwrap();
        let config = PlainbaseConfig::new(
            data.path().join("content"),
            data.path().to_owned(),
            "127.0.0.1".into(),
            0,
        );
        let stdout = tempfile::NamedTempFile::new_in(data.path()).unwrap();
        let stderr = tempfile::NamedTempFile::new_in(data.path()).unwrap();
        let output = StreamCommandOutput::new(
            CommandStream::new(stdout.reopen().unwrap()),
            CommandStream::new(stderr.reopen().unwrap()),
            |_: &WriteIntent| Ok(()),
        );
        let log = tempfile::NamedTempFile::new_in(data.path()).unwrap();
        let log_writer = log.reopen().unwrap();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_max_level(Level::ERROR)
            .with_writer(move || log_writer.try_clone().unwrap())
            .finish();
        let exit = tracing::subscriber::with_default(subscriber, || {
            AdminCommand::run_with_minter(
                &["mint-token".into(), "ci".into()],
                &config,
                &output,
                || Ok(Some(config.clone())),
                DatabaseFactory::create_driver,
                || ApiTokenMinter::new(TokenHasher, random),
                release_data_lock,
            )
        })
        .unwrap();
        assert_eq!(exit, 1);
        assert_eq!(
            std::fs::read(stderr.path()).unwrap(),
            b"admin: unexpected failure\n"
        );
        assert!(std::fs::read(stdout.path()).unwrap().is_empty());
        let bytes = std::fs::read(log.path()).unwrap();
        let event: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(event["level"], "ERROR");
        assert_eq!(event["target"], module_path!().trim_end_matches("::tests"));
        assert_eq!(event["fields"]["message"], "admin command failed");
        assert_eq!(event["fields"]["error"], expected_error);

        let lock = DataDirLock::try_acquire(data.path(), Marker::DataDir)
            .unwrap()
            .expect("the failed command released the data lock");
        let database =
            Arc::new(DatabaseFactory::create_driver(&config.app_database_path()).unwrap());
        let tokens = SqlDelightApiTokenRepository::new(Arc::clone(&database));
        assert!(tokens.all().unwrap().is_empty());
        database.close().unwrap();
        lock.release().unwrap();
    }

    #[test]
    fn mint_token_error_is_contained() {
        assert_contained_mint_failure(
            Arc::new(|_| Err(CredentialError::Random("injected mint failure".into()))),
            DataDirLock::release,
            "a credential primitive failed: secure random source failed: injected mint failure",
        );
    }

    #[test]
    fn mint_token_error_and_unlock_failure_share_one_error_event() {
        assert_contained_mint_failure(
            Arc::new(|_| Err(CredentialError::Random("injected mint failure".into()))),
            |lock| {
                lock.release()?;
                Err(io::Error::other("injected unlock failure"))
            },
            concat!(
                "a credential primitive failed: secure random source failed: injected mint failure",
                "; suppressed: injected unlock failure"
            ),
        );
    }

    #[test]
    fn mint_token_panic_is_contained() {
        assert_contained_mint_failure(
            Arc::new(|_| panic!("injected mint panic")),
            DataDirLock::release,
            "injected mint panic",
        );
    }
}
