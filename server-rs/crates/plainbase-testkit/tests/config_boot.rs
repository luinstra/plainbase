//! Port of `server/src/test/kotlin/com/plainbase/BootGateTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/config/BindGuardTest.kt`,
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/config/ResolvedStatePathsNativeTest.kt`,
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/config/ConfigBootInspectorFreshnessTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/config/ConfigInputProvenanceTest.kt`,
//! `server/src/test/kotlin/com/plainbase/ConfigInputCatalogArchitectureTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/cli/LocalProvisionTransactionTest.kt`,
//! `server/src/test/kotlin/com/plainbase/frameworks/ktor/RemoteAddressNoDnsTest.kt` and
//! `server/src/nativeTest/kotlin/com/plainbase/frameworks/net/RemoteAddressNativeTest.kt`,
//! each over the real configuration loader.

use std::error::Error;
use std::fs;
use std::io::{self, Read as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use plainbase_config::{
    AuthConfig, AuthMode, ConfigBootInspectionError, ConfigBootInspector, ConfigInput,
    ConfigInputProvenance, ConfigInputRecord, ConfigLoadError, ConfigLoader, DecodedConfiguration,
    DecoderInputError, IgnoredInputReason, InputPathBase, InputSource, InputValue,
    InvocationInputs, ManagedRootsFile, PlainbaseConfig, RootField, RootLeaf, RootPolicy,
    RootsOrigin, Setting, ThemeRejectionReason, TomlParseError, TransportSecurityPolicy,
    net::RemoteAddress,
};
use plainbase_domain::root::{BootRefusal, Kind, RootName};
use plainbase_fs::{DataDirLock, Marker};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

// The configuration and filesystem half of the shared boot gate. `require_content_dir` returns the first
// failure, which is what an operator sees at boot; `boot_refusals` returns them all, as values. The
// completeness is load-bearing: `plainbase root` refuses only when the candidate configuration introduces a
// refusal the current one does not already have, and a validator that stops at its first failure cannot
// support that comparison. A pre-existing fault would mask a new one, and `root add` would write a fresh
// nesting violation while reporting success.

/// A disposable DATA_DIR, optionally holding `operator` as its operator file, and the environment selecting it.
fn with_data_dir(operator: Option<&str>) -> io::Result<(TempDir, IndexMap<String, String>)> {
    let data = tempfile::tempdir()?;
    if let Some(operator) = operator {
        fs::write(data.path().join("plainbase.toml"), operator)?;
    }
    let env = IndexMap::from([("DATA_DIR".to_owned(), text(data.path()))]);
    Ok((data, env))
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// Operator TOML declaring each root's path in order. Literal strings keep the temporary paths verbatim.
fn roots_document(roots: &[(&str, &Path)]) -> String {
    roots
        .iter()
        .map(|(name, path)| format!("[roots.{name}]\npath = '{}'\n", path.display()))
        .collect()
}

/// The JVM loader defaulted both the legacy probe and the invocation directory to the process directory.
fn from_env_and_file(
    env: &IndexMap<String, String>,
) -> Result<PlainbaseConfig, Box<dyn Error + Send + Sync>> {
    let cwd = std::env::current_dir()?;
    Ok(ConfigLoader::from_env_and_file(env, &cwd, &cwd)?)
}

fn single(mut refusals: Vec<BootRefusal>) -> BootRefusal {
    assert_eq!(
        refusals.len(),
        1,
        "expected exactly one refusal: {refusals:?}"
    );
    refusals.remove(0)
}

fn single_of(refusals: Vec<BootRefusal>, kind: Kind) -> BootRefusal {
    single(
        refusals
            .into_iter()
            .filter(|refusal| refusal.kind == kind)
            .collect(),
    )
}

fn first_refusal_message(config: &PlainbaseConfig) -> String {
    match ConfigBootInspector::require_content_dir(config) {
        Err(ConfigBootInspectionError::Refused(message)) => message,
        other => panic!("expected the first topology refusal, got {other:?}"),
    }
}

/// Restores a directory's mode when the test ends, so its temporary directory can be removed.
struct ModeRestore<'a>(&'a Path);

impl Drop for ModeRestore<'_> {
    fn drop(&mut self) {
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn t_gate_1_a_missing_content_dir_is_primary_unusable_with_the_message_require_content_dir_throws()
-> TestResult {
    let (_data, mut env) = with_data_dir(None)?;
    env.insert("CONTENT_DIR".to_owned(), "/nope/not/here".to_owned());
    let config = from_env_and_file(&env)?;
    let refusal = single(ConfigBootInspector::boot_refusals(&config)?);
    let primary = IndexSet::from([RootName::PRIMARY]);
    assert_eq!(refusal.kind, Kind::PrimaryUnusable);
    assert_eq!(refusal.roots, primary);
    assert_eq!(refusal.key(), (Kind::PrimaryUnusable, &primary));
    // Message equality, not similarity: a paraphrase would mean the refusal was implemented twice.
    assert_eq!(refusal.message, first_refusal_message(&config));
    Ok(())
}

#[test]
fn t_gate_1_a_nested_pair_is_root_pair_keyed_by_both_names() -> TestResult {
    let outer = tempfile::tempdir()?;
    let inner = outer.path().join("inner");
    fs::create_dir_all(&inner)?;
    let (_data, env) = with_data_dir(Some(&roots_document(&[
        ("docs", outer.path()),
        ("inner", &inner),
    ])))?;
    let refusal = single(ConfigBootInspector::boot_refusals(&from_env_and_file(
        &env,
    )?)?);
    assert_eq!(refusal.kind, Kind::RootPair);
    // Keyed by the pair, so a pre-existing violation between (a, b) cannot mask a new one on (a, c).
    assert_eq!(
        refusal.roots,
        IndexSet::from([RootName::PRIMARY, RootName::require("inner")?])
    );
    assert!(refusal.message.contains("nested inside"), "{refusal:?}");
    Ok(())
}

#[test]
fn t_gate_1_two_roots_at_one_path_are_root_pair_and_it_is_reported_once_not_three_times()
-> TestResult {
    let shared = tempfile::tempdir()?;
    let (_data, env) = with_data_dir(Some(&roots_document(&[
        ("docs", shared.path()),
        ("twin", shared.path()),
    ])))?;
    // A path trivially nests inside itself both ways, so a naive collector would emit three refusals for
    // one fault. The pair check stops at the first relation it finds.
    let refusal = single(ConfigBootInspector::boot_refusals(&from_env_and_file(
        &env,
    )?)?);
    assert_eq!(refusal.kind, Kind::RootPair);
    assert!(
        refusal.message.contains("resolve to the same directory"),
        "{refusal:?}"
    );
    Ok(())
}

#[test]
fn t_gate_1_the_adr_0008_bind_guard_is_bind_guard_and_it_is_root_independent() -> TestResult {
    let content = tempfile::tempdir()?;
    let (_data, mut env) = with_data_dir(None)?;
    env.insert("CONTENT_DIR".to_owned(), text(content.path()));
    env.insert("PLAINBASE_HOST".to_owned(), "0.0.0.0".to_owned());
    let config = from_env_and_file(&env)?;
    let refusal = single_of(
        ConfigBootInspector::boot_refusals(&config)?,
        Kind::BindGuard,
    );
    assert_eq!(refusal.roots, IndexSet::new());
    assert_eq!(
        Some(refusal.message),
        TransportSecurityPolicy::derive(&config).bind_refusal
    );
    Ok(())
}

#[test]
fn t_gate_3_b_a_config_with_two_topology_faults_reports_two_this_is_the_one_a_throw_first_validator_cannot_do()
-> TestResult {
    // Without the complete collector a pre-existing fault masks a new one, the baseline comparison sees no
    // change, and `root add` writes a fresh nesting violation while reporting success.
    let outer = tempfile::tempdir()?;
    let inner = outer.path().join("inner");
    fs::create_dir_all(&inner)?;
    let (_data, env) = with_data_dir(Some(&roots_document(&[
        ("docs", Path::new("/nope/not/a/directory")),
        ("outer", outer.path()),
        ("inner", &inner),
    ])))?;
    let refusals = ConfigBootInspector::boot_refusals(&from_env_and_file(&env)?)?;
    assert_eq!(
        refusals,
        vec![
            BootRefusal {
                kind: Kind::PrimaryUnusable,
                roots: IndexSet::from([RootName::PRIMARY]),
                message:
                    "roots.docs.path does not exist or is not a directory: /nope/not/a/directory"
                        .to_owned(),
            },
            BootRefusal {
                kind: Kind::RootPair,
                roots: IndexSet::from([RootName::require("outer")?, RootName::require("inner")?]),
                message: format!(
                    "roots.inner ({}) is nested inside roots.outer ({}): roots must be disjoint directories",
                    inner.canonicalize()?.display(),
                    outer.path().canonicalize()?.display()
                ),
            },
        ]
    );
    assert_eq!(
        first_refusal_message(&from_env_and_file(&env)?),
        refusals[0].message,
        "boot must still refuse with the first message, byte-identical to what it always printed"
    );
    Ok(())
}

#[test]
fn t_gate_3b_the_same_data_dir_fault_keeps_its_key_across_the_legacy_explicit_arm_switch_with_different_prose()
-> TestResult {
    // This is why refusal kinds exist. A legacy DATA_DIR == CONTENT_DIR names both variables; the same
    // install after one `root add` is explicit and names roots.docs. Same fault, same root, different prose,
    // so a comparison over messages would call it new and refuse an add that introduced nothing, trapping
    // exactly the operator the policy protects. Compare the key.
    let data = tempfile::tempdir()?;
    let env = IndexMap::from([
        ("DATA_DIR".to_owned(), text(data.path())),
        ("CONTENT_DIR".to_owned(), text(data.path())),
    ]);
    let legacy = from_env_and_file(&env)?;
    fs::write(
        data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        "[roots.notes]\npath = \"/roots/notes\"\n",
    )?;
    let explicit = from_env_and_file(&env)?;

    let legacy_refusal = single_of(
        ConfigBootInspector::boot_refusals(&legacy)?,
        Kind::RootVsDataDir,
    );
    let explicit_refusal = single_of(
        ConfigBootInspector::boot_refusals(&explicit)?,
        Kind::RootVsDataDir,
    );

    // Equal keys: the comparison must see one unchanged fault, not a new one.
    assert_eq!(legacy_refusal.key(), explicit_refusal.key());
    assert_eq!(
        legacy_refusal.key(),
        (Kind::RootVsDataDir, &IndexSet::from([RootName::PRIMARY]))
    );
    // Different prose: this is what shows a message comparison would have called it new.
    assert_ne!(legacy_refusal.message, explicit_refusal.message);
    assert!(
        legacy_refusal.message.contains("DATA_DIR and CONTENT_DIR"),
        "{legacy_refusal:?}"
    );
    assert!(
        explicit_refusal.message.contains("roots.docs and DATA_DIR"),
        "{explicit_refusal:?}"
    );
    Ok(())
}

#[test]
fn t_gate_3b_a_readable_but_not_searchable_main_keys_the_same_across_the_arm_switch_in_both_arms()
-> TestResult {
    // Equal kinds are only equal keys if both arms raise the fault on the same condition. A legacy arm that
    // checked only for a directory would accept a main without its search bit, and `root add` on that
    // install would then blame itself for the operator's own broken permissions and refuse.
    let data = tempfile::tempdir()?;
    let content = tempfile::tempdir()?;
    // Read-only: the directory lists, but nothing under it can be opened without the search bit.
    fs::set_permissions(content.path(), fs::Permissions::from_mode(0o444))?;
    let _restore = ModeRestore(content.path());
    match fs::symlink_metadata(content.path().join("probe")) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
        _ => {
            println!("skipped: an elevated user bypasses the permission drop");
            return Ok(());
        }
    }
    let env = IndexMap::from([
        ("DATA_DIR".to_owned(), text(data.path())),
        ("CONTENT_DIR".to_owned(), text(content.path())),
    ]);
    let legacy = from_env_and_file(&env)?;
    fs::write(
        data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        "[roots.notes]\npath = \"/roots/notes\"\n",
    )?;
    let explicit = from_env_and_file(&env)?;

    let legacy_refusal = single_of(
        ConfigBootInspector::boot_refusals(&legacy)?,
        Kind::PrimaryUnusable,
    );
    let explicit_refusal = single_of(
        ConfigBootInspector::boot_refusals(&explicit)?,
        Kind::PrimaryUnusable,
    );

    // Equal keys: one unchanged fault, so `root add` warns and proceeds instead of holding the install hostage.
    assert_eq!(legacy_refusal.key(), explicit_refusal.key());
    assert_eq!(
        legacy_refusal.key(),
        (Kind::PrimaryUnusable, &IndexSet::from([RootName::PRIMARY]))
    );
    // Different prose: each arm still names the key the operator actually wrote.
    assert!(
        legacy_refusal
            .message
            .contains("CONTENT_DIR is not readable/searchable"),
        "{legacy_refusal:?}"
    );
    assert!(
        explicit_refusal
            .message
            .contains("roots.docs.path is not readable/searchable"),
        "{explicit_refusal:?}"
    );
    Ok(())
}

#[test]
fn a_clean_config_produces_no_refusals_the_anti_vacuous_leg() -> TestResult {
    let content = tempfile::tempdir()?;
    let (_data, mut env) = with_data_dir(None)?;
    env.insert("CONTENT_DIR".to_owned(), text(content.path()));
    let refusals = ConfigBootInspector::boot_refusals(&from_env_and_file(&env)?)?;
    assert!(refusals.is_empty(), "{refusals:?}");
    Ok(())
}

// The fail-closed bind guard, read from configurations the loader decodes. The hand-built derivation
// cases live beside the policy in the configuration crate.

/// Pure decoding input only: a DATA_DIR nothing opens, plus the overrides.
fn config_test_env(overrides: &[(&str, &str)]) -> IndexMap<String, String> {
    [("DATA_DIR", "/plainbase-config-test-unused")]
        .iter()
        .chain(overrides)
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

/// The JVM loader decoded relative to the process directory.
fn from_env(
    env: &IndexMap<String, String>,
) -> io::Result<Result<PlainbaseConfig, DecoderInputError>> {
    Ok(ConfigLoader::from_env(env, &std::env::current_dir()?))
}

fn config(host: &str, mode: AuthMode) -> PlainbaseConfig {
    let mut config = PlainbaseConfig::new(
        "/tmp/content".into(),
        "/tmp/data".into(),
        host.to_owned(),
        PlainbaseConfig::DEFAULT_PORT,
    );
    config.auth = AuthConfig {
        mode,
        ..AuthConfig::default()
    };
    config
}

/// Config load fails fast on an unparseable CIDR, so the guard never runs over a CIDR no request matches.
fn refused_cidr(overrides: &[(&str, &str)]) -> io::Result<String> {
    match from_env(&config_test_env(overrides))? {
        Err(error @ DecoderInputError::InvalidTrustedProxyCidr(_)) => Ok(error.to_string()),
        other => panic!("expected an unparseable CIDR refusal, got {other:?}"),
    }
}

#[test]
fn the_default_bind_host_is_loopback_out_of_the_box_serve_never_silently_exposes() -> TestResult {
    // Exposing the server needs an explicit non-loopback PLAINBASE_HOST, which then trips the guard.
    assert_eq!(PlainbaseConfig::DEFAULT_HOST, "127.0.0.1");
    assert_eq!(from_env(&config_test_env(&[]))??.host, "127.0.0.1");
    for mode in [AuthMode::Off, AuthMode::Builtin] {
        assert_eq!(
            TransportSecurityPolicy::derive(&config(PlainbaseConfig::DEFAULT_HOST, mode))
                .bind_refusal,
            None
        );
    }
    Ok(())
}

#[test]
fn a_garbage_cidr_a_non_loopback_host_config_load_throws_the_guard_can_no_longer_be_defeated()
-> TestResult {
    // The guard permits any bind with a nonempty allowlist, so a garbage entry used to open a plaintext
    // bind to the world while no request ever matched it.
    let message = refused_cidr(&[
        ("PLAINBASE_HOST", "0.0.0.0"),
        ("PLAINBASE_TRUSTED_PROXY", "not-a-cidr"),
    ])?;
    assert!(message.contains("not-a-cidr"), "{message}");
    Ok(())
}

#[test]
fn a_no_prefix_address_as_the_only_cidr_config_load_throws_a_bare_address_is_not_a_cidr()
-> TestResult {
    let message = refused_cidr(&[
        ("PLAINBASE_HOST", "0.0.0.0"),
        ("PLAINBASE_TRUSTED_PROXY", "10.0.0.0"),
    ])?;
    assert!(message.contains("10.0.0.0"), "{message}");
    Ok(())
}

#[test]
fn an_out_of_range_prefix_33_config_load_throws() -> TestResult {
    let message = refused_cidr(&[
        ("PLAINBASE_HOST", "0.0.0.0"),
        ("PLAINBASE_TRUSTED_PROXY", "10.0.0.0/33"),
    ])?;
    assert!(message.contains("10.0.0.0/33"), "{message}");
    Ok(())
}

#[test]
fn a_garbage_cidr_in_proxy_mode_also_throws_at_load_before_the_bind_guard_runs() -> TestResult {
    let message = refused_cidr(&[
        ("PLAINBASE_AUTH_MODE", "proxy"),
        ("PLAINBASE_PROXY_SECRET", "s"),
        ("PLAINBASE_TRUSTED_PROXY", "garbage"),
    ])?;
    assert!(message.contains("garbage"), "{message}");
    Ok(())
}

#[test]
fn a_valid_32_loads_the_guard_permits_a_non_loopback_bind() -> TestResult {
    let config = from_env(&config_test_env(&[
        ("PLAINBASE_HOST", "0.0.0.0"),
        ("PLAINBASE_TRUSTED_PROXY", "10.0.0.1/32"),
    ]))??;
    assert_eq!(config.auth.trusted_proxy_cidrs, ["10.0.0.1/32"]);
    assert_eq!(TransportSecurityPolicy::derive(&config).bind_refusal, None);
    Ok(())
}

// State path selection and legacy observation, which never read the selected configuration.

#[test]
fn selection_and_observation_keep_invocation_base_independent_of_legacy_probe() -> TestResult {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let cwd = base.join("cwd");
    let probe = base.join("probe");
    fs::create_dir(&probe)?;
    fs::create_dir(probe.join("data"))?;
    fs::File::create_new(probe.join("data/custom.css"))?;
    let env = IndexMap::from([
        ("DATA_DIR".to_owned(), "relative".to_owned()),
        ("HOME".to_owned(), "bad\u{0}home".to_owned()),
    ]);
    assert_eq!(
        ConfigLoader::observe_state_paths(&env, &cwd, &probe)?.data_dir,
        cwd.join("relative")
    );
    // The JVM call took the invocation directory from the process, never from the legacy probe.
    let process_cwd = std::env::current_dir()?;
    assert_eq!(
        ConfigLoader::data_dir_from(&env, &probe, &process_cwd)?,
        process_cwd.join("relative")
    );
    let home = IndexMap::from([("HOME".to_owned(), text(&base.join("home")))]);
    let refusal = ConfigLoader::observe_state_paths(&home, &cwd, &probe);
    assert!(
        matches!(refusal, Err(ConfigLoadError::LegacyState(_))),
        "{refusal:?}"
    );
    assert!(!cwd.exists());
    Ok(())
}

// Configurations retained across real filesystem changes, observed through the stateless boot inspector.

fn data_env(data: &Path) -> IndexMap<String, String> {
    IndexMap::from([("DATA_DIR".to_owned(), text(data))])
}

fn unavailable_warning(name: &str, path: &Path) -> String {
    format!(
        "roots.{name}.path does not exist or is not a readable/searchable directory: {} - the root will serve 503 \
         for every request until the path is restored AND the server is restarted (its pages, aliases and \
         checkpoints are left untouched in the meantime)",
        path.display()
    )
}

fn containment_warning(name: &str, path: &Path, data: &Path) -> String {
    format!(
        "roots.{name} ({}) is INSIDE DATA_DIR ({}). This serves correctly, but DATA_DIR is app-owned state whose \
         contents are routinely wiped and rebuilt (`search.db` and the object mirror are explicitly disposable) - \
         a wipe here takes this root's content with it. Move the root outside DATA_DIR.",
        path.display(),
        data.display()
    )
}

fn backup_warning(backup: &Path, roots_file: &Path) -> String {
    format!(
        "{} is left over from an interrupted `plainbase root` promote. {} itself is intact and is the topology \
         being served; remove the backup once you have satisfied yourself that is the topology you want.",
        backup.display(),
        roots_file.display()
    )
}

fn glob_warning(name: &str) -> String {
    format!(
        "auth.agentDirectCommit declares direct-commit globs for root '{name}', but roots.{name} is editable = false - \
         the globs can never authorize anything there, because the root refuses page writes outright. Set editable = \
         true, or drop the globs."
    )
}

fn create_dir(path: PathBuf) -> io::Result<PathBuf> {
    fs::create_dir(&path)?;
    Ok(path)
}

#[test]
fn same_loaded_config_observes_extra_availability_changing_without_a_reload() -> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let main = create_dir(base.path().join("main"))?;
    let stable = create_dir(data.join("stable"))?;
    let extra = base.path().join("extra");
    fs::write(
        data.join("plainbase.toml"),
        roots_document(&[("docs", &main), ("stable", &stable), ("extra", &extra)]),
    )?;
    let config = from_env_and_file(&data_env(&data))?;
    let containment = containment_warning("stable", &stable.canonicalize()?, &data.canonicalize()?);
    let initial = vec![containment.clone(), unavailable_warning("extra", &extra)];

    assert!(!extra.exists());
    assert_eq!(ConfigBootInspector::roots_warnings(&config)?, initial);
    assert_eq!(
        ConfigBootInspector::boot_refusals(&config)?,
        Vec::<BootRefusal>::new()
    );

    fs::create_dir(&extra)?;
    assert!(extra.is_dir());
    assert_eq!(ConfigBootInspector::roots_warnings(&config)?, [containment]);
    assert_eq!(
        ConfigBootInspector::boot_refusals(&config)?,
        Vec::<BootRefusal>::new()
    );

    fs::remove_dir(&extra)?;
    assert!(!extra.exists());
    assert_eq!(ConfigBootInspector::roots_warnings(&config)?, initial);
    assert_eq!(
        ConfigBootInspector::boot_refusals(&config)?,
        Vec::<BootRefusal>::new()
    );
    Ok(())
}

#[test]
fn same_loaded_config_observes_a_live_roots_backup_appearing_and_disappearing_without_a_reload()
-> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let main = create_dir(base.path().join("main"))?;
    let archive = create_dir(base.path().join("archive"))?;
    fs::write(
        data.join("plainbase.toml"),
        roots_document(&[("docs", &main)]),
    )?;
    let roots_file = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    fs::write(&roots_file, roots_document(&[("archive", &archive)]))?;
    let backup = ManagedRootsFile::backup_path(&roots_file)?;
    let config = from_env_and_file(&data_env(&data))?;
    let warning = backup_warning(&backup, &roots_file);

    assert_eq!(
        ConfigBootInspector::roots_warnings(&config)?,
        Vec::<String>::new()
    );
    assert!(!backup.exists());
    fs::copy(&roots_file, &backup)?;
    assert!(backup.is_file());
    assert_eq!(ConfigBootInspector::roots_warnings(&config)?, [warning]);
    fs::remove_file(&backup)?;
    assert!(!backup.exists());
    assert_eq!(
        ConfigBootInspector::roots_warnings(&config)?,
        Vec::<String>::new()
    );
    Ok(())
}

#[test]
fn same_loaded_config_re_evaluates_canonical_duplicate_topology_after_symlink_retargeting()
-> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let primary = create_dir(base.path().join("primary"))?;
    let extra_target = create_dir(base.path().join("extra-target"))?;
    let extra_link = base.path().join("extra-link");
    symlink(&extra_target, &extra_link)?;
    fs::write(
        data.join("plainbase.toml"),
        roots_document(&[("docs", &primary), ("extra", &extra_link)]),
    )?;
    let config = from_env_and_file(&data_env(&data))?;
    let original = ConfigBootInspector::boot_refusals(&config)?;
    assert_eq!(original, Vec::<BootRefusal>::new());
    assert_eq!(fs::read_link(&extra_link)?, extra_target);
    assert_eq!(extra_link.canonicalize()?, extra_target.canonicalize()?);

    fs::remove_file(&extra_link)?;
    symlink(&primary, &extra_link)?;
    let duplicate = ConfigBootInspector::boot_refusals(&config)?;
    let pair = IndexSet::from([RootName::PRIMARY, RootName::require("extra")?]);
    assert_eq!(
        duplicate.iter().map(BootRefusal::key).collect::<Vec<_>>(),
        [(Kind::RootPair, &pair)]
    );
    assert_eq!(
        duplicate
            .iter()
            .map(|refusal| refusal.message.as_str())
            .collect::<Vec<_>>(),
        [format!(
            "roots.docs and roots.extra resolve to the same directory: {}",
            primary.canonicalize()?.display()
        )]
    );
    assert_eq!(fs::read_link(&extra_link)?, primary);
    assert_eq!(extra_link.canonicalize()?, primary.canonicalize()?);

    fs::remove_file(&extra_link)?;
    symlink(&extra_target, &extra_link)?;
    assert_eq!(ConfigBootInspector::boot_refusals(&config)?, original);
    assert_eq!(fs::read_link(&extra_link)?, extra_target);
    assert_eq!(extra_link.canonicalize()?, extra_target.canonicalize()?);
    Ok(())
}

#[test]
fn retained_candidate_and_baseline_configs_do_not_share_refusal_or_warning_observations()
-> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let main = create_dir(base.path().join("main"))?;
    let baseline_missing = base.path().join("baseline-missing");
    let candidate_missing = base.path().join("candidate-missing");
    fs::write(
        data.join("plainbase.toml"),
        roots_document(&[("docs", &main)]),
    )?;
    fs::write(
        data.join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        roots_document(&[("baseline", &baseline_missing)]),
    )?;
    let mut baseline_env = data_env(&data);
    baseline_env.insert("PLAINBASE_HOST".to_owned(), "127.0.0.1".to_owned());
    let mut candidate_env = baseline_env.clone();
    candidate_env.insert("PLAINBASE_HOST".to_owned(), "0.0.0.0".to_owned());
    let baseline = from_env_and_file(&baseline_env)?;
    let cwd = std::env::current_dir()?;
    let candidate = ConfigLoader::from_env_and_candidate_roots(
        Some(&roots_document(&[
            ("candidate", &main),
            ("other", &candidate_missing),
        ])),
        &candidate_env,
        &cwd,
        &cwd,
    )?;
    let baseline_warning = unavailable_warning("baseline", &baseline_missing);
    let candidate_warning = unavailable_warning("other", &candidate_missing);
    let candidate_refusals = vec![
        BootRefusal {
            kind: Kind::RootPair,
            roots: IndexSet::from([RootName::PRIMARY, RootName::require("candidate")?]),
            message: format!(
                "roots.docs and roots.candidate resolve to the same directory: {}",
                main.canonicalize()?.display()
            ),
        },
        BootRefusal {
            kind: Kind::BindGuard,
            roots: IndexSet::new(),
            message: "binds 0.0.0.0 with auth.mode=off but no TLS/trusted-proxy and no insecure override. \
                      Remedies: (1) front with a TLS proxy and set PLAINBASE_TRUSTED_PROXY CIDRs; \
                      (2) bind loopback (PLAINBASE_HOST=127.0.0.1) behind the proxy; \
                      (3) set PLAINBASE_INSECURE_HTTP=1 to knowingly serve plaintext."
                .to_owned(),
        },
    ];

    assert_eq!(
        ConfigBootInspector::boot_refusals(&candidate)?,
        candidate_refusals
    );
    assert_eq!(
        ConfigBootInspector::roots_warnings(&candidate)?,
        std::slice::from_ref(&candidate_warning)
    );

    assert_eq!(
        ConfigBootInspector::boot_refusals(&baseline)?,
        Vec::<BootRefusal>::new()
    );
    assert_eq!(
        ConfigBootInspector::roots_warnings(&baseline)?,
        [baseline_warning]
    );

    assert_eq!(
        ConfigBootInspector::boot_refusals(&candidate)?,
        candidate_refusals
    );
    assert_eq!(
        ConfigBootInspector::roots_warnings(&candidate)?,
        [candidate_warning]
    );
    Ok(())
}

#[test]
fn legacy_warning_list_stays_ordered_and_excludes_explicit_only_warnings() -> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let content = create_dir(data.join("content"))?;
    let roots_file = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    fs::write(&roots_file, "[roots]\n")?;
    let backup = ManagedRootsFile::backup_path(&roots_file)?;
    fs::copy(&roots_file, &backup)?;
    let mut env = data_env(&data);
    env.insert("CONTENT_DIR".to_owned(), text(&content));
    let config = from_env_and_file(&env)?;

    assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
    assert_eq!(
        ConfigBootInspector::roots_warnings(&config)?,
        [
            containment_warning("docs", &content.canonicalize()?, &data.canonicalize()?),
            backup_warning(&backup, &roots_file),
        ]
    );
    Ok(())
}

#[test]
fn explicit_warning_list_preserves_topology_order_then_backup_ignored_unavailable_and_glob_warnings()
-> TestResult {
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let docs = create_dir(data.join("docs"))?;
    let zeta = data.join("zeta");
    let alpha = data.join("alpha");
    let ignored = base.path().join("ignored-content");
    let roots_file = data.join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    fs::write(&roots_file, "[roots]\n")?;
    let backup = ManagedRootsFile::backup_path(&roots_file)?;
    fs::copy(&roots_file, &backup)?;
    fs::write(
        data.join("plainbase.toml"),
        format!(
            "[auth.agentDirectCommit.roots]\ndocs = [\"docs/**\"]\nzeta = [\"zeta/**\"]\nalpha = [\"alpha/**\"]\n\n\
             [roots.zeta]\npath = '{}'\neditable = false\n\n\
             [roots.docs]\npath = '{}'\neditable = false\n\n\
             [roots.alpha]\npath = '{}'\neditable = false\n",
            zeta.display(),
            docs.display(),
            alpha.display()
        ),
    )?;
    let mut env = data_env(&data);
    env.insert("CONTENT_DIR".to_owned(), text(&ignored));
    let config = from_env_and_file(&env)?;
    let data_real = data.canonicalize()?;
    let expected = [
        containment_warning("zeta", &data_real.join("zeta"), &data_real),
        containment_warning("docs", &docs.canonicalize()?, &data_real),
        containment_warning("alpha", &data_real.join("alpha"), &data_real),
        backup_warning(&backup, &roots_file),
        "[roots] is configured: the explicitly set CONTENT_DIR/contentDir (via env) is ignored - primary's path \
         comes from roots.docs.path"
            .to_owned(),
        unavailable_warning("zeta", &zeta),
        unavailable_warning("alpha", &alpha),
        glob_warning("zeta"),
        glob_warning("docs"),
        glob_warning("alpha"),
    ];

    assert_eq!(
        config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect::<Vec<_>>(),
        ["zeta", "docs", "alpha"]
    );
    let warnings = ConfigBootInspector::roots_warnings(&config)?;
    assert_eq!(warnings, expected);
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.starts_with("roots.docs.path does not exist")),
        "{warnings:?}"
    );
    Ok(())
}

// Input provenance: which source supplied each setting, its normalized value, and which environment names a
// restart depends on.

fn env_of(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn with_env(env: &IndexMap<String, String>, pairs: &[(&str, &str)]) -> IndexMap<String, String> {
    let mut env = env.clone();
    env.extend(env_of(pairs));
    env
}

const OBJECT_ENVIRONMENT: &[(&str, &str)] = &[
    ("PLAINBASE_STORAGE_BACKEND", "object"),
    ("PLAINBASE_S3_ENDPOINT", "https://s3.example.com"),
    ("PLAINBASE_S3_BUCKET", "docs"),
    ("PLAINBASE_S3_ACCESS_KEY_ID", "unique-access-sentinel"),
    ("PLAINBASE_S3_SECRET_ACCESS_KEY", "unique-secret-sentinel"),
];

/// The JVM loader used the process directory as both the invocation directory and the legacy probe.
fn observe(
    env: &IndexMap<String, String>,
    cwd: &Path,
) -> Result<DecodedConfiguration, ConfigLoadError> {
    ConfigLoader::observe_from_env_and_file(env, cwd, cwd)
}

fn observe_candidate(
    candidate: Option<&str>,
    env: &IndexMap<String, String>,
    cwd: &Path,
) -> Result<DecodedConfiguration, ConfigLoadError> {
    ConfigLoader::observe_from_env_and_candidate_roots(candidate, env, cwd, cwd)
}

fn record(provenance: &ConfigInputProvenance, setting: Setting) -> &ConfigInputRecord {
    let input = ConfigInput::Setting(setting);
    let matching: Vec<_> = provenance
        .records()
        .iter()
        .filter(|record| *record.input() == input)
        .collect();
    match matching[..] {
        [record] => record,
        _ => panic!("expected one record for {setting:?}, got {matching:?}"),
    }
}

fn first<'a>(provenance: &'a ConfigInputProvenance, input: &ConfigInput) -> &'a ConfigInputRecord {
    provenance
        .records()
        .iter()
        .find(|record| record.input() == input)
        .unwrap_or_else(|| panic!("no record for {input:?}"))
}

fn root_leaf(
    root: &str,
    root_field: RootField,
) -> Result<ConfigInput, Box<dyn Error + Send + Sync>> {
    Ok(ConfigInput::RootLeaf(RootLeaf {
        root: RootName::require(root)?,
        root_field,
    }))
}

fn required(decoded: &DecodedConfiguration) -> &IndexSet<&'static str> {
    decoded.provenance.required_environment_names()
}

fn keys(env: &IndexMap<String, String>) -> IndexSet<&str> {
    env.keys().map(String::as_str).collect()
}

/// A decoded value the loader refuses, as opposed to a file value of the wrong TOML type.
fn assert_refused(result: Result<DecodedConfiguration, ConfigLoadError>, label: &str) {
    match result {
        Err(ConfigLoadError::Decode(error))
            if !matches!(error, DecoderInputError::WrongType { .. }) => {}
        other => panic!("{label}: expected a refused value, got {other:?}"),
    }
}

#[derive(Debug)]
struct InputRow {
    setting: Setting,
    environment: String,
    file: Option<String>,
    value: InputValue,
    default: Option<InputValue>,
    context: IndexMap<String, String>,
}

fn input_value(spec: &str, cwd: &Path) -> InputValue {
    let (kind, payload) = spec.split_once(':').unwrap_or((spec, ""));
    let parse_bool = || {
        payload
            .parse()
            .unwrap_or_else(|_| panic!("bad boolean in {spec:?}"))
    };
    match kind {
        "Text" => InputValue::Text(payload.to_owned()),
        "CwdText" => InputValue::Text(text(&cwd.join(payload))),
        "Integer" => InputValue::Integer(
            payload
                .parse()
                .unwrap_or_else(|_| panic!("bad integer in {spec:?}")),
        ),
        "Bool" => InputValue::Bool(parse_bool()),
        "Presence" => InputValue::Presence(parse_bool()),
        "ServiceOrigin" => InputValue::ServiceOrigin(payload.to_owned()),
        "TextList" => {
            InputValue::TextList(payload.split_terminator(',').map(str::to_owned).collect())
        }
        "Absent" => InputValue::Absent,
        _ => panic!("unknown input value {spec:?}"),
    }
}

fn input_rows(cwd: &Path) -> Vec<InputRow> {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config_boot/input-rows.tsv"
    ))
    .split_terminator('\n')
    .filter(|line| !line.starts_with('#'))
    .map(|line| {
        let columns: Vec<&str> = line.split('\t').collect();
        let [setting, environment, file, value, default, context] = columns[..] else {
            panic!("bad input row {line:?}");
        };
        InputRow {
            setting: *Setting::ENTRIES
                .iter()
                .find(|entry| entry.id() == setting)
                .unwrap_or_else(|| panic!("unknown setting {setting:?}")),
            environment: environment.to_owned(),
            file: (file != "-").then(|| file.to_owned()),
            value: input_value(value, cwd),
            default: (default != "-").then(|| input_value(default, cwd)),
            context: context
                .split(';')
                .filter(|pair| *pair != "-")
                .map(|pair| {
                    let (name, value) = pair
                        .split_once('=')
                        .unwrap_or_else(|| panic!("bad context pair {pair:?}"));
                    (name.to_owned(), value.to_owned())
                })
                .collect(),
        }
    })
    .collect()
}

/// An environment value each setting refuses, where one exists.
fn invalid_environment(setting: Setting) -> Option<&'static str> {
    match setting {
        Setting::Port
        | Setting::MaxWriteBodyBytes
        | Setting::MaxAssetBytes
        | Setting::S3PollSeconds => Some("not-an-integer"),
        Setting::GitEnabled | Setting::InsecureHttp | Setting::S3PathStyle => Some("not-a-boolean"),
        Setting::AuthMode | Setting::StorageBackend => Some("unknown-mode"),
        Setting::TrustedProxy => Some("not-a-cidr"),
        Setting::AgentDirectCommitGlobs => Some("bad/../glob"),
        Setting::S3Endpoint => Some("not-a-url"),
        Setting::S3Bucket | Setting::S3AccessKeyId | Setting::S3SecretAccessKey => Some(" "),
        Setting::S3Prefix => Some("../bad"),
        _ => None,
    }
}

#[test]
fn row_setting_selects_environment_then_file_then_default_with_exact_normalized_provenance()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let rows = input_rows(&cwd);
    assert_eq!(rows.len(), 25);
    for row in rows {
        let label = row.setting.id();
        let data = tempfile::tempdir()?;
        let mut context = data_env(data.path());
        context.extend(row.context.clone());
        let env_name = row
            .setting
            .env_name()
            .ok_or("every input row has an environment name")?;
        let operator = data.path().join("plainbase.toml");
        if let Some(file) = &row.file {
            let key = row.setting.file_path().ok_or("a file row has a file key")?;
            fs::write(&operator, format!("{key} = {file}\n"))?;
        }
        let with = |value: &str| with_env(&context, &[(env_name, value)]);
        let mut without = context.clone();
        without.shift_remove(env_name);

        let from_env = observe(&with(&row.environment), &cwd)?;
        let selected = record(&from_env.provenance, row.setting);
        assert_eq!(selected.source(), InputSource::Environment, "{label}");
        assert_eq!(selected.value(), &row.value, "{label}");
        assert!(required(&from_env).contains(env_name), "{label}");
        if let Some(invalid) = invalid_environment(row.setting) {
            assert_refused(observe(&with(invalid), &cwd), label);
        }
        if row.file.is_some() {
            let from_file = observe(&without, &cwd)?;
            let selected = record(&from_file.provenance, row.setting);
            assert_eq!(selected.source(), InputSource::OperatorFile, "{label}");
            assert_eq!(selected.value(), &row.value, "{label}");
            assert!(!required(&from_file).contains(env_name), "{label}");
            assert_eq!(
                PlainbaseConfig {
                    content_dir_source: from_env.config.content_dir_source,
                    ..from_file.config
                },
                from_env.config,
                "{label}"
            );
            fs::remove_file(&operator)?;
        } else {
            assert_refused(observe(&without, &cwd), label);
        }
        if let Some(default) = &row.default {
            let defaults = observe(&without, &cwd)?;
            let selected = record(&defaults.provenance, row.setting);
            assert_eq!(selected.source(), InputSource::Default, "{label}");
            assert_eq!(selected.value(), default, "{label}");
        }
    }
    Ok(())
}

#[test]
fn default_equal_selected_environment_inputs_remain_required() -> TestResult {
    let decoded = ConfigLoader::observe_from_env(
        &env_of(&[
            ("DATA_DIR", "/disposable/state"),
            ("PLAINBASE_PORT", "8080"),
            ("PLAINBASE_AUTH_MODE", "off"),
        ]),
        &std::env::current_dir()?,
    )?;
    assert_eq!(decoded.config.port, 8080);
    assert_eq!(
        *required(&decoded),
        IndexSet::from(["DATA_DIR", "PLAINBASE_PORT", "PLAINBASE_AUTH_MODE"])
    );
    Ok(())
}

#[test]
fn ignored_credentials_and_content_authority_do_not_become_restart_dependencies() -> TestResult {
    let decoded = ConfigLoader::observe_from_env(
        &env_of(&[
            ("DATA_DIR", "/disposable/state"),
            ("CONTENT_DIR", "/disposable/docs"),
            ("PLAINBASE_PROXY_SECRET", "unique-proxy-secret"),
            ("PLAINBASE_PROXY_IDENTITY_HEADER", "X-Identity"),
            ("PLAINBASE_S3_ENDPOINT", "ignored-endpoint"),
            ("PLAINBASE_S3_PATH_STYLE", "not-a-boolean"),
            ("PLAINBASE_S3_POLL_SECONDS", "not-an-integer"),
            ("PLAINBASE_S3_ACCESS_KEY_ID", "unique-access-secret"),
        ]),
        &std::env::current_dir()?,
    )?;
    assert_eq!(
        *required(&decoded),
        IndexSet::from(["DATA_DIR", "CONTENT_DIR"])
    );
    assert_eq!(
        first(
            &decoded.provenance,
            &ConfigInput::Setting(Setting::ProxySecret)
        )
        .value(),
        &InputValue::Presence(true)
    );
    assert!(!format!("{decoded:?}").contains("unique-"));
    Ok(())
}

#[test]
fn all_off_history_drops_author_dependencies_while_local_auto_retains_them_without_inspecting_git()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let env = with_env(
        &data_env(data.path()),
        &[
            ("PLAINBASE_GIT_AUTHOR_NAME", "Author"),
            ("PLAINBASE_GIT_AUTHOR_EMAIL", "a@example.com"),
        ],
    );
    let operator = data.path().join("plainbase.toml");
    fs::write(
        &operator,
        "[roots.docs]\npath = \"/unobserved/content\"\nhistory = \"off\"\n",
    )?;
    assert_eq!(
        *required(&observe(&env, &cwd)?),
        IndexSet::from(["DATA_DIR"])
    );
    fs::write(
        &operator,
        "[roots.docs]\npath = \"/unobserved/content\"\nhistory = \"auto\"\n",
    )?;
    assert_eq!(*required(&observe(&env, &cwd)?), keys(&env));
    Ok(())
}

#[test]
fn default_normalized_file_values_keep_their_selected_origin_and_blank_lists_remain_required()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let base = data_env(data.path());
    let operator = data.path().join("plainbase.toml");
    fs::write(
        &operator,
        "maxAssetBytes = 0\nmaxWriteBodyBytes = -7\nauth.proxyIdentityHeader = \" \"\n",
    )?;
    let decoded = observe(&with_env(&base, &[("PLAINBASE_AUTH_MODE", "proxy")]), &cwd)?;
    for setting in [
        Setting::MaxAssetBytes,
        Setting::MaxWriteBodyBytes,
        Setting::ProxyIdentityHeader,
    ] {
        assert_eq!(
            record(&decoded.provenance, setting).source(),
            InputSource::OperatorFile,
            "{setting:?}"
        );
    }
    assert_eq!(
        record(&decoded.provenance, Setting::MaxAssetBytes).value(),
        &InputValue::Integer(10_485_760)
    );
    let env = with_env(
        &base,
        &[
            ("PLAINBASE_AUTH_MODE", "proxy"),
            ("PLAINBASE_PROXY_IDENTITY_HEADER", " "),
            ("PLAINBASE_MCP_ALLOWED_HOSTS", " , "),
            ("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", ""),
        ],
    );
    assert_eq!(*required(&observe(&env, &cwd)?), keys(&env));
    assert_refused(
        observe(&with_env(&env, &[("PLAINBASE_MAX_ASSET_BYTES", "0")]), &cwd),
        "a nonpositive environment size",
    );
    fs::write(&operator, "storage.object.pollSeconds = -1\n")?;
    let object = observe(&with_env(&base, OBJECT_ENVIRONMENT), &cwd)?;
    let poll = record(&object.provenance, Setting::S3PollSeconds);
    assert_eq!(poll.source(), InputSource::OperatorFile);
    assert_eq!(poll.value(), &InputValue::Integer(60));
    Ok(())
}

#[test]
fn content_authority_distinguishes_synthesized_primary_managed_extras_declared_primary_and_object_storage()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let env = with_env(
        &data_env(data.path()),
        &[("CONTENT_DIR", "relative-content")],
    );
    let content =
        |decoded: &DecodedConfiguration| record(&decoded.provenance, Setting::ContentDir).clone();
    assert!(content(&observe(&env, &cwd)?).contributing());
    let managed = data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE);
    fs::write(&managed, "[roots.notes]\npath = \"relative-notes\"\n")?;
    assert!(content(&observe(&env, &cwd)?).contributing());
    let operator = data.path().join("plainbase.toml");
    fs::write(&operator, "[roots.docs]\npath = \"relative-docs\"\n")?;
    let declared = observe(&env, &cwd)?;
    assert_eq!(
        content(&declared).ignored_reason(),
        Some(IgnoredInputReason::DeclaredPrimary)
    );
    assert!(!required(&declared).contains("CONTENT_DIR"));
    assert_eq!(content(&declared).value(), &InputValue::Presence(true));
    assert_eq!(
        declared
            .config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect::<Vec<_>>(),
        ["docs", "notes"]
    );
    let leaf_roots: IndexSet<&str> = declared
        .provenance
        .records()
        .iter()
        .filter_map(|record| match record.input() {
            ConfigInput::RootLeaf(leaf) => Some(leaf.root.value()),
            _ => None,
        })
        .collect();
    assert_eq!(
        leaf_roots.into_iter().collect::<Vec<_>>(),
        ["docs", "notes"]
    );
    fs::remove_file(&operator)?;
    fs::remove_file(&managed)?;
    assert_eq!(
        content(&observe(&with_env(&env, OBJECT_ENVIRONMENT), &cwd)?).ignored_reason(),
        Some(IgnoredInputReason::ObjectStorage)
    );
    Ok(())
}

#[test]
fn trust_transport_and_bearer_policy_remain_contributing_in_every_auth_mode_while_proxy_identity_does_not()
-> TestResult {
    let cwd = std::env::current_dir()?;
    for mode in ["off", "builtin", "proxy"] {
        let env = env_of(&[
            ("DATA_DIR", "/disposable/state"),
            ("PLAINBASE_AUTH_MODE", mode),
            ("PLAINBASE_TRUSTED_PROXY", "10.0.0.0/8"),
            ("PLAINBASE_INSECURE_HTTP", "0"),
            ("PLAINBASE_MCP_ALLOWED_HOSTS", ""),
            ("PLAINBASE_MCP_ALLOWED_ORIGINS", ""),
            ("PLAINBASE_AGENT_DIRECT_COMMIT_GLOBS", ""),
            ("PLAINBASE_PROXY_SECRET", "secret-proxy-sentinel"),
            ("PLAINBASE_PROXY_IDENTITY_HEADER", " "),
        ]);
        let decoded = ConfigLoader::observe_from_env(&env, &cwd)?;
        let mut expected = keys(&env);
        if mode != "proxy" {
            expected.shift_remove("PLAINBASE_PROXY_SECRET");
            expected.shift_remove("PLAINBASE_PROXY_IDENTITY_HEADER");
        }
        assert_eq!(*required(&decoded), expected, "{mode}");
        assert!(
            !format!("{decoded:?}").contains("secret-proxy-sentinel"),
            "{mode}"
        );
        let refused = ConfigLoader::observe_from_env(
            &with_env(&env, &[("PLAINBASE_TRUSTED_PROXY", "bad")]),
            &cwd,
        );
        assert!(
            matches!(refused, Err(DecoderInputError::InvalidTrustedProxyCidr(_))),
            "{mode}: {refused:?}"
        );
    }
    Ok(())
}

#[test]
fn history_author_membership_follows_every_static_primary_and_extra_root_mode() -> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let base = data_env(data.path());
    let authors = [
        ("PLAINBASE_GIT_AUTHOR_NAME", "Writer"),
        ("PLAINBASE_GIT_AUTHOR_EMAIL", "w@example.com"),
    ];
    for object_mode in [false, true] {
        for git in [None, Some(false), Some(true)] {
            let mut env = with_env(&base, &authors);
            if object_mode {
                env.extend(env_of(OBJECT_ENVIRONMENT));
            }
            if let Some(git) = git {
                env.insert("PLAINBASE_GIT_ENABLED".to_owned(), git.to_string());
            }
            let decoded = observe(&env, &cwd)?;
            let author = if object_mode {
                git == Some(true)
            } else {
                git != Some(false)
            };
            let label = format!("object {object_mode}, git {git:?}");
            assert_eq!(
                required(&decoded).contains("PLAINBASE_GIT_AUTHOR_NAME"),
                author,
                "{label}"
            );
            assert_eq!(
                required(&decoded).contains("PLAINBASE_GIT_AUTHOR_EMAIL"),
                author,
                "{label}"
            );
            assert_eq!(
                required(&decoded).contains("PLAINBASE_GIT_ENABLED"),
                git.is_some(),
                "{label}"
            );
        }
    }
    for history in ["native", "off"] {
        fs::write(
            data.path().join("plainbase.toml"),
            format!("[roots.docs]\npath = \"/unobserved/docs\"\nhistory = \"{history}\"\n"),
        )?;
        let decoded = observe(&with_env(&base, &authors), &cwd)?;
        assert_eq!(
            required(&decoded).contains("PLAINBASE_GIT_AUTHOR_NAME"),
            history == "native",
            "{history}"
        );
    }
    fs::write(
        data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        "[roots.extra]\npath = \"/unobserved/extra\"\nhistory = \"native\"\n",
    )?;
    let mut env = with_env(&base, &authors);
    env.insert("PLAINBASE_GIT_ENABLED".to_owned(), "false".to_owned());
    assert_eq!(*required(&observe(&env, &cwd)?), keys(&env));
    Ok(())
}

#[test]
fn root_leaf_policy_theme_families_preserve_normalized_values_source_categories_and_root_ranks()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let base = data_env(data.path());
    let operator = data.path().join("plainbase.toml");
    // The folder label key is decomposed (e followed by a combining acute accent); configuration stores it NFC.
    fs::write(
        &operator,
        "[roots.zebra]\npath = \"relative/zebra\"\n\n\
         [roots.docs]\npath = \"relative/docs\"\nbackend = \"LOCAL\"\neditable = false\nhistory = \"off\"\n\
         displayName = \" Docs \"\nincludes = []\nexcludes = [\"e\u{301}/**\"]\n\
         folderLabels = { \"e\u{301}\" = \" Label \" }\ndiscussionsEnabled = false\n\n\
         [auth.agentDirectCommit.roots]\ndocs = []\nzebra = [\"draft/**\"]\n\n\
         [theme]\nlight = \"themes/light.css\"\ndark = \"REJECTED_SECRET_VALUE\"\n",
    )?;
    let managed = "[roots.alpha]\npath = \"relative/alpha\"\nhistory = \"off\"\n";
    fs::write(
        data.path().join(PlainbaseConfig::MANAGED_ROOTS_FILE),
        managed,
    )?;
    let decoded = observe(&base, &cwd)?;
    for field in RootField::ENTRIES {
        assert_eq!(
            first(&decoded.provenance, &root_leaf("docs", field)?).source(),
            InputSource::OperatorFile,
            "{field:?}"
        );
    }
    assert_eq!(
        decoded
            .config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect::<Vec<_>>(),
        ["zebra", "docs", "alpha"]
    );
    assert_eq!(
        decoded
            .provenance
            .roots()
            .iter()
            .map(|root| (root.name.value(), root.rank, root.declared_primary))
            .collect::<Vec<_>>(),
        [("zebra", 0, false), ("docs", 1, true), ("alpha", 2, false)]
    );
    let labels = IndexMap::from([("\u{e9}".to_owned(), "Label".to_owned())]);
    assert_eq!(decoded.config.roots.primary().folder_labels, labels);
    assert_eq!(
        first(
            &decoded.provenance,
            &root_leaf("docs", RootField::FolderLabels)?
        )
        .value(),
        &InputValue::Labels(labels)
    );
    assert_eq!(
        first(
            &decoded.provenance,
            &ConfigInput::RootPolicy(RootPolicy {
                root: RootName::PRIMARY
            })
        )
        .value(),
        &InputValue::TextList(Vec::new())
    );
    let alpha_path = root_leaf("alpha", RootField::Path)?;
    assert_eq!(
        first(&decoded.provenance, &alpha_path).source(),
        InputSource::ManagedFile
    );
    let candidate = observe_candidate(Some(managed), &base, &cwd)?;
    assert_eq!(
        first(&candidate.provenance, &alpha_path).source(),
        InputSource::CandidateRoots
    );
    assert_eq!(
        observe_candidate(None, &base, &cwd)?
            .config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect::<Vec<_>>(),
        ["zebra", "docs"]
    );
    assert_eq!(
        record(&decoded.provenance, Setting::ThemeLight).value(),
        &InputValue::Text("themes/light.css".to_owned())
    );
    assert_eq!(
        record(&decoded.provenance, Setting::ThemeDark).value(),
        &InputValue::ThemeRejection {
            reason: ThemeRejectionReason::NotALeaf,
            value_type: None
        }
    );
    assert!(!format!("{decoded:?}").contains("REJECTED_SECRET_VALUE"));
    // TOML has no null, so the JVM's null theme parent has no counterpart here.
    for parent in ["[]", "17", "\"secret-parent\""] {
        fs::write(&operator, format!("theme = {parent}\n"))?;
        let decoded = observe_candidate(None, &base, &cwd)?;
        assert!(
            !format!("{decoded:?}").contains("secret-parent"),
            "{parent}"
        );
    }
    Ok(())
}

#[test]
fn explicit_data_dir_excludes_home_and_unknown_secrets_never_enter_the_immutable_snapshot()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let mut env = env_of(&[("DATA_DIR", "relative-state"), ("PLAINBASE_PORT", "8080")]);
    let first = ConfigLoader::observe_from_env(&env, &cwd)?;
    env.extend(env_of(&[
        ("HOME", "bad\u{0}home"),
        ("UNKNOWN_SECRET", "never-retain-this"),
        ("PLAINBASE_LOG_LEVEL", "trace"),
    ]));
    let second = ConfigLoader::observe_from_env(&env, &cwd)?;
    assert_eq!(first.provenance.records(), second.provenance.records());
    assert!(
        !second
            .provenance
            .records()
            .iter()
            .any(|record| *record.input() == ConfigInput::Setting(Setting::Home))
    );
    assert_eq!(second.provenance.invocation_cwd(), cwd);
    assert_eq!(second.config.data_dir, cwd.join("relative-state"));
    let implicit = ConfigLoader::observe_from_env(&env_of(&[("HOME", "/disposable/home")]), &cwd)?;
    assert_eq!(*required(&implicit), IndexSet::from(["HOME"]));
    assert_eq!(implicit.provenance.path_mode(), "implicit_home");
    Ok(())
}

#[test]
fn only_relative_selections_depend_on_invocation_cwd_and_synthesized_roots_derive_from_content_authority()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let absolute = ConfigLoader::observe_from_env(
        &env_of(&[
            ("DATA_DIR", "/disposable/state"),
            ("CONTENT_DIR", "/disposable/docs"),
        ]),
        &cwd,
    )?;
    for setting in [Setting::DataDir, Setting::ContentDir] {
        assert_eq!(
            record(&absolute.provenance, setting).path_base(),
            &InputPathBase::None,
            "{setting:?}"
        );
    }
    let relative = ConfigLoader::observe_from_env(
        &env_of(&[("DATA_DIR", "state"), ("CONTENT_DIR", "docs")]),
        &cwd,
    )?;
    for setting in [Setting::DataDir, Setting::ContentDir] {
        assert_eq!(
            record(&relative.provenance, setting).path_base(),
            &InputPathBase::OriginalCwd,
            "{setting:?}"
        );
    }
    assert_eq!(
        first(&relative.provenance, &root_leaf("docs", RootField::Path)?).path_base(),
        &InputPathBase::Derived(ConfigInput::Setting(Setting::ContentDir))
    );
    Ok(())
}

#[test]
fn ordinary_observation_preserves_eager_file_reads_lazy_host_and_port_fallback_and_candidate_failure_order()
-> TestResult {
    let cwd = std::env::current_dir()?;
    let data = tempfile::tempdir()?;
    let base = data_env(data.path());
    let file = data.path().join("plainbase.toml");
    fs::write(&file, "contentDir = []\n")?;
    // The file's content path is read before the environment's invalid boolean is.
    let eager = observe(
        &with_env(
            &base,
            &[
                ("CONTENT_DIR", "/valid"),
                ("PLAINBASE_INSECURE_HTTP", "bad"),
            ],
        ),
        &cwd,
    );
    assert!(
        matches!(&eager, Err(ConfigLoadError::Decode(DecoderInputError::WrongType { path, .. })) if path == "contentDir"),
        "{eager:?}"
    );
    fs::write(&file, "host = []\nport = []\n")?;
    let selected = observe(
        &with_env(
            &base,
            &[("PLAINBASE_HOST", "127.0.0.1"), ("PLAINBASE_PORT", "8080")],
        ),
        &cwd,
    )?;
    assert_eq!(selected.config.host, "127.0.0.1");
    assert_eq!(selected.config.port, 8080);
    // Candidate syntax is checked before the blank DATA_DIR is selected.
    let candidate = observe_candidate(
        Some("broken {"),
        &with_env(&base, &[("DATA_DIR", "")]),
        &cwd,
    );
    assert!(
        matches!(&candidate, Err(ConfigLoadError::Toml(TomlParseError::Syntax { path, .. })) if path == Path::new("<candidate roots>")),
        "{candidate:?}"
    );
    fs::write(&file, "broken {")?;
    assert_eq!(
        ConfigLoader::observe_from_env(&base, &cwd)?.config.host,
        "127.0.0.1"
    );
    Ok(())
}

/// Set only in the child process this test starts; it carries the legacy probe directory.
const CHILD_LEGACY_PROBE: &str = "CONFIG_BOOT_CHILD_LEGACY_PROBE";
const CHILD_LINE: &str = "provenance-cwd-child";

#[test]
fn real_subprocess_cwd_anchors_relative_state_and_content_independently_of_a_separate_legacy_probe()
-> TestResult {
    if let Some(probe) = std::env::var_os(CHILD_LEGACY_PROBE) {
        // The child loads from the captured process environment and directory, with a separate legacy probe.
        let captured = InvocationInputs::capture()?;
        let decoded = InvocationInputs::new(
            captured.environment().clone(),
            captured.cwd().to_owned(),
            PathBuf::from(probe),
        )?
        .observe()?;
        println!(
            "{CHILD_LINE}\t{}\t{}\t{}",
            text(decoded.provenance.invocation_cwd()),
            text(&decoded.config.data_dir),
            text(&decoded.config.content_dir)
        );
        return Ok(());
    }
    let base = tempfile::tempdir()?;
    let cwd = create_dir(base.path().join("launch"))?.canonicalize()?;
    let probe = create_dir(base.path().join("probe"))?;
    fs::create_dir(probe.join("data"))?;
    fs::File::create_new(probe.join("data/plainbase.db"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "real_subprocess_cwd_anchors_relative_state_and_content_independently_of_a_separate_legacy_probe",
            "--exact",
            "--nocapture",
        ])
        .current_dir(&cwd)
        .env_clear()
        .envs([("DATA_DIR", "state"), ("CONTENT_DIR", "docs"), ("LANG", "C.UTF-8")])
        .env(CHILD_LEGACY_PROBE, &probe)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("the child process did not exit within 20s".into());
        }
        thread::sleep(Duration::from_millis(20));
    };
    let mut output = String::new();
    child
        .stdout
        .take()
        .ok_or("the child's output is piped")?
        .read_to_string(&mut output)?;
    child
        .stderr
        .take()
        .ok_or("the child's error output is piped")?
        .read_to_string(&mut output)?;
    assert!(status.success(), "{output}");
    // A single-threaded test harness prints `test <name> ... ` on the same line before the child's output.
    let (_, values) = output
        .split_once(CHILD_LINE)
        .ok_or_else(|| format!("no child line in {output:?}"))?;
    assert_eq!(
        values.lines().next().unwrap_or_default(),
        format!(
            "\t{}\t{}\t{}",
            text(&cwd),
            text(&cwd.join("state")),
            text(&cwd.join("docs"))
        )
    );
    Ok(())
}

#[test]
fn every_fixed_alias_has_a_behavioral_row_and_dynamic_families_have_real_decoder_assertions()
-> TestResult {
    let cwd = std::env::current_dir()?;
    // State selection and themes have their own decoder assertions instead of an input row.
    let explicit = [
        Setting::DataDir,
        Setting::Home,
        Setting::Theme,
        Setting::ThemeLight,
        Setting::ThemeDark,
    ];
    let covered: IndexSet<Setting> = input_rows(&cwd)
        .iter()
        .map(|row| row.setting)
        .chain(explicit)
        .collect();
    assert_eq!(
        covered,
        Setting::ENTRIES.iter().copied().collect::<IndexSet<_>>()
    );
    // The root-leaf, root-policy and theme families are asserted by the provenance tests above this one.
    let (provenance_tests, _) = include_str!("config_boot.rs")
        .split_once("fn every_fixed_alias_has_a_behavioral_row")
        .ok_or("this test is declared in its own file")?;
    for token in [
        "RootField::ENTRIES",
        "root_leaf(\"docs\", RootField::FolderLabels)",
        "ConfigInput::RootPolicy(RootPolicy",
        "Setting::ThemeLight",
        "Setting::ThemeDark",
    ] {
        assert!(provenance_tests.contains(token), "{token}");
    }
    Ok(())
}

// Ordinary state directories: lock acquisition and configuration loading over permitted and group-writable modes.

fn mode(path: &Path) -> io::Result<u32> {
    Ok(fs::metadata(path)?.permissions().mode() & 0o777)
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[test]
fn permitted_existing_state_mode_is_preserved_while_ordinary_locks_support_group_writable_state()
-> TestResult {
    let cwd = std::env::current_dir()?;
    for state_mode in [0o755, 0o750] {
        let base = tempfile::tempdir()?;
        let content = create_dir(base.path().join("content"))?;
        set_mode(&content, 0o777)?;
        let state = create_dir(base.path().join("state"))?;
        set_mode(&state, state_mode)?;
        let lock =
            DataDirLock::try_acquire(&state, Marker::DataDir)?.ok_or("the state lock is free")?;
        let env = env_of(&[
            ("DATA_DIR", &text(&state)),
            ("CONTENT_DIR", &text(&content)),
        ]);
        assert_eq!(
            ConfigLoader::from_env_and_file(&env, &cwd, &cwd)?.data_dir,
            state
        );
        lock.release()?;
        assert_eq!(mode(&state)?, state_mode, "{state_mode:o}");
        assert_eq!(mode(&content)?, 0o777, "{state_mode:o}");

        let legacy = create_dir(base.path().join("legacy"))?;
        set_mode(&legacy, 0o770)?;
        let lock = DataDirLock::try_acquire(&legacy, Marker::DataDir)?
            .ok_or("the group-writable lock is free")?;
        assert!(legacy.join(Marker::DataDir.file_name()).exists());
        lock.release()?;
        assert_eq!(from_env_and_file(&data_env(&legacy))?.data_dir, legacy);
    }
    Ok(())
}

// Address classification and trusted-proxy validation never resolve a host name.

#[derive(Debug)]
struct NoDnsCase {
    lane: &'static str,
    id: &'static str,
    input: &'static str,
    expected: &'static str,
    auxiliary: Option<&'static str>,
}

fn no_dns_cases() -> Vec<NoDnsCase> {
    include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config_boot/no-dns-lanes.tsv"
    ))
    .split_terminator('\n')
    .filter(|line| !line.starts_with('#'))
    .map(|line| {
        let columns: Vec<&'static str> = line.split('\t').collect();
        let [lane, id, input, expected, auxiliary] = columns[..] else {
            panic!("bad address case {line:?}");
        };
        NoDnsCase {
            lane,
            id,
            input,
            expected,
            auxiliary: (auxiliary != "-").then_some(auxiliary),
        }
    })
    .collect()
}

/// Whether the trusted-proxy value loads, or whether its refusal names the setting.
fn config_lane_verdict(data: &Path, content: &Path, input: &str, cwd: &Path) -> String {
    let env = env_of(&[
        ("DATA_DIR", &text(data)),
        ("CONTENT_DIR", &text(content)),
        ("PLAINBASE_TRUSTED_PROXY", input),
    ]);
    match ConfigLoader::from_env(&env, cwd) {
        Ok(_) => "loaded".to_owned(),
        Err(error) if error.to_string().contains("PLAINBASE_TRUSTED_PROXY") => {
            "iae:PLAINBASE_TRUSTED_PROXY".to_owned()
        }
        Err(_) => "iae:other".to_owned(),
    }
}

#[test]
fn six_isolated_jvm_lanes_reject_hostname_resolution_and_preserve_address_policy() -> TestResult {
    // The JVM ran each lane in a child process whose installed resolver counted lookups. Rust has no
    // process-wide resolver hook to install, and the address code calls no resolver at all, so the verdicts
    // for host-shaped inputs are what remains observable.
    let cwd = std::env::current_dir()?;
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let content = create_dir(base.path().join("content"))?;
    let mut counts: IndexMap<&str, usize> = IndexMap::new();
    let mut failures = Vec::new();
    for case in no_dns_cases() {
        *counts.entry(case.lane).or_default() += 1;
        let auxiliary = || {
            case.auxiliary
                .map(str::to_owned)
                .ok_or_else(|| format!("{} needs an auxiliary value", case.id))
        };
        let verdict = match case.lane {
            "bind" => RemoteAddress::is_non_loopback_bind(case.input).to_string(),
            "remote" => RemoteAddress::is_loopback_address(case.input).to_string(),
            "remote-cidr" => RemoteAddress::is_in_any_cidr(case.input, &[auxiliary()?]).to_string(),
            "network-cidr" => {
                RemoteAddress::is_in_any_cidr(&auxiliary()?, &[case.input.to_owned()]).to_string()
            }
            "parse-cidr" => RemoteAddress::is_parseable_cidr(case.input).to_string(),
            "config" => config_lane_verdict(&data, &content, case.input, &cwd),
            other => return Err(format!("unknown lane {other}").into()),
        };
        if verdict != case.expected {
            failures.push(format!(
                "{}: expected={}, actual={verdict}",
                case.id, case.expected
            ));
        }
    }
    assert_eq!(
        counts,
        IndexMap::from([
            ("bind", 36),
            ("remote", 69),
            ("remote-cidr", 38),
            ("network-cidr", 39),
            ("parse-cidr", 38),
            ("config", 22),
        ])
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

#[test]
fn config_cidr_validation_uses_explicit_data_and_content_directories() -> TestResult {
    let cwd = std::env::current_dir()?;
    let base = tempfile::tempdir()?;
    let data = create_dir(base.path().join("data"))?;
    let content = create_dir(base.path().join("content"))?;
    let env = env_of(&[
        ("DATA_DIR", &text(&data)),
        ("CONTENT_DIR", &text(&content)),
        ("PLAINBASE_TRUSTED_PROXY", "10.0.0.0/8"),
    ]);
    assert_eq!(
        ConfigLoader::from_env(&env, &cwd)?.auth.trusted_proxy_cidrs,
        ["10.0.0.0/8"]
    );
    // Arabic-Indic digits, then an IPv4 network carrying a zone.
    for refused in ["\u{661}\u{662}\u{667}.0.0.0/8", "127.0.0.0%lo0/8"] {
        match ConfigLoader::from_env(
            &with_env(&env, &[("PLAINBASE_TRUSTED_PROXY", refused)]),
            &cwd,
        ) {
            Err(error @ DecoderInputError::InvalidTrustedProxyCidr(_)) => assert!(
                error.to_string().contains("PLAINBASE_TRUSTED_PROXY"),
                "{refused}: {error}"
            ),
            other => panic!("{refused}: expected an unparseable CIDR refusal, got {other:?}"),
        }
    }
    Ok(())
}
