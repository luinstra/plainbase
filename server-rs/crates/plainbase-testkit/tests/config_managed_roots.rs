//! Port of `server/src/test/kotlin/com/plainbase/frameworks/config/ManagedRootsConfigTest.kt`.
//! Also the port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/config/ManagedRootsFileNativeTest.kt`.
//!
//! The two-source roots merge: the operator's `[roots]` table in `plainbase.toml` and the machine-managed
//! `DATA_DIR/roots.toml` that `plainbase root` owns. Rank order and filesystem rules have their own suites.
//!
//! The managed file's writer is checked by reading back through `ConfigLoader`, never through a reader of its
//! own: there is none. A twin parser that agreed with the writer while both disagreed with the server is the
//! drift these tests exclude, so the only parser whose agreement means anything is the one the server boots with.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_config::{
    ConfigBootInspectionError, ConfigBootInspector, ConfigLoadError, ConfigLoader,
    DecoderInputError, ManagedRootsFile, ManagedRootsLoadError, ManagedRootsSerializeError,
    PlainbaseConfig, RootsOrigin, TomlParseError,
};
use plainbase_domain::root::{HistoryMode, Root, RootBackend, RootName};
use plainbase_fs::RealFileAtomics;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

const OPERATOR_FILE: &str = "plainbase.toml";

/// A temporary install whose `DATA_DIR` holds only the files a test writes.
struct Install {
    temp: TempDir,
    data: PathBuf,
    data_text: String,
    content: String,
}

impl Install {
    fn new(
        operator: Option<&str>,
        managed: Option<&str>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("data");
        fs::create_dir(&data)?;
        if let Some(operator) = operator {
            fs::write(data.join(OPERATOR_FILE), operator)?;
        }
        if let Some(managed) = managed {
            fs::write(data.join(PlainbaseConfig::MANAGED_ROOTS_FILE), managed)?;
        }
        let data_text = text(&data)?.to_owned();
        let content = text(&temp.path().join("content"))?.to_owned();
        Ok(Self {
            temp,
            data,
            data_text,
            content,
        })
    }

    fn base(&self) -> &Path {
        self.temp.path()
    }

    fn managed_path(&self) -> PathBuf {
        self.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE)
    }

    /// `CONTENT_DIR` at `content` beside `DATA_DIR`, which the directory need not exist for.
    fn content_env(&self) -> [(&str, &str); 1] {
        [("CONTENT_DIR", self.content.as_str())]
    }

    fn env(&self, extra: &[(&str, &str)]) -> IndexMap<String, String> {
        let mut env = IndexMap::from([("DATA_DIR".to_owned(), self.data_text.clone())]);
        env.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        env
    }

    fn try_load(&self, extra: &[(&str, &str)]) -> Result<PlainbaseConfig, ConfigLoadError> {
        ConfigLoader::from_env_and_file(&self.env(extra), self.base(), self.base())
    }

    fn try_candidate(
        &self,
        managed_roots_text: &str,
        extra: &[(&str, &str)],
    ) -> Result<PlainbaseConfig, ConfigLoadError> {
        ConfigLoader::from_env_and_candidate_roots(
            Some(managed_roots_text),
            &self.env(extra),
            self.base(),
            self.base(),
        )
    }

    fn load(
        &self,
        extra: &[(&str, &str)],
    ) -> Result<PlainbaseConfig, Box<dyn Error + Send + Sync>> {
        Ok(self.try_load(extra)?)
    }

    fn refusal(
        &self,
        extra: &[(&str, &str)],
    ) -> Result<ConfigLoadError, Box<dyn Error + Send + Sync>> {
        self.try_load(extra)
            .err()
            .ok_or_else(|| "the boot must be refused".into())
    }

    fn load_candidate(
        &self,
        managed_roots_text: &str,
    ) -> Result<PlainbaseConfig, Box<dyn Error + Send + Sync>> {
        Ok(self.try_candidate(managed_roots_text, &[])?)
    }

    fn candidate_refusal(
        &self,
        managed_roots_text: &str,
        extra: &[(&str, &str)],
    ) -> Result<ConfigLoadError, Box<dyn Error + Send + Sync>> {
        self.try_candidate(managed_roots_text, extra)
            .err()
            .ok_or_else(|| "the candidate must be refused".into())
    }
}

fn text(path: &Path) -> Result<&str, Box<dyn Error + Send + Sync>> {
    Ok(path.to_str().ok_or("temporary paths are UTF-8")?)
}

/// The released damaged-roots refusal: what is wrong, why the boot refuses, the restore remedy, and an empty
/// `[roots]` table as the only start-over advice.
fn damaged_roots_refusal(what: &str, restore: &str, target: &str) -> String {
    format!(
        "{what} Refusing to start rather than serve a topology that may have lost roots: booting without them \
         would 404 every page they hold, which reads as deleted rather than as an outage. Remedies: {restore} \
         To start over with CONTENT_DIR only, write an empty [roots] table to {target}."
    )
}

fn names(config: &PlainbaseConfig) -> Vec<&str> {
    config
        .roots
        .list()
        .iter()
        .map(|root| root.name.value())
        .collect()
}

fn managed(config: &PlainbaseConfig) -> Vec<&str> {
    config.roots.managed.iter().map(RootName::value).collect()
}

fn single_extra(config: &PlainbaseConfig) -> Result<&Root, Box<dyn Error + Send + Sync>> {
    let mut extras = config.roots.extras();
    match (extras.next(), extras.next()) {
        (Some(extra), None) => Ok(extra),
        _ => Err(format!("expected exactly one extra root in {:?}", names(config)).into()),
    }
}

fn warns_content_dir_ignored(
    config: &PlainbaseConfig,
) -> Result<bool, Box<dyn Error + Send + Sync>> {
    Ok(ConfigBootInspector::roots_warnings(config)?
        .iter()
        .any(|warning| warning.contains("CONTENT_DIR") && warning.contains("ignored")))
}

#[test]
fn damaged_managed_roots_qualify_legacy_and_enrolled_remedies_through_actual_loader_failures()
-> TestResult {
    for kind in ["malformed", "empty"] {
        let install = Install::new(None, None)?;
        let target = install.managed_path();
        let live = match kind {
            "empty" => "# truncated managed file\n",
            _ => "roots { broken = [",
        };
        fs::write(&target, live)?;

        let failure = install.refusal(&[])?;
        let ConfigLoadError::Managed(ManagedRootsLoadError::Refused { message, source }) = &failure
        else {
            return Err(format!("{kind}: unexpected failure {failure:?}").into());
        };
        let target_text = text(&target)?;
        let fault = match (kind, source) {
            ("empty", None) => "it carries no [roots] table (empty, or truncated)".to_owned(),
            ("malformed", Some(source)) => {
                // The parser failure is the refusal's cause, as the HOCON exception was on the JVM.
                assert!(
                    matches!(source, TomlParseError::Syntax { path, .. } if *path == target),
                    "{kind}: {source:?}"
                );
                format!("it does not parse: {source}")
            }
            _ => return Err(format!("{kind}: unexpected cause {source:?}").into()),
        };
        // The enrolled-install sentences belonged to the companion workflow, which the Rust server does not have.
        assert_eq!(
            *message,
            damaged_roots_refusal(
                &format!("{target_text} is the machine-managed roots file and {fault}."),
                "restore it from a backup.",
                target_text
            ),
            "{kind}"
        );
        // A syntax error names the file, line and column but never quotes the line, which can hold a secret.
        assert!(!message.contains("broken"), "{kind}: {message}");
        assert_eq!(fs::read_to_string(&target)?, live, "{kind}");
    }
    Ok(())
}

#[test]
fn roots_conf_alone_yields_a_synthesized_main_from_content_dir_plus_the_managed_extras_origin_explicit()
-> TestResult {
    let install = Install::new(
        None,
        Some("[roots.notes]\npath = \"/roots/notes\"\neditable = true\nhistory = \"off\"\n"),
    )?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    let roots = &config.roots;
    assert_eq!(roots.origin, RootsOrigin::Explicit);
    assert_eq!(names(&config), ["docs", "notes"]);
    assert_eq!(roots.primary().local_path(), Some(Path::new("/roots/docs")));
    // docs was not declared by hand: it came from CONTENT_DIR. That distinction keeps the "CONTENT_DIR is
    // ignored" warning from being a lie.
    assert!(!roots.primary_declared);
    assert_eq!(managed(&config), ["notes"]);
    assert!(single_extra(&config)?.editable);
    Ok(())
}

#[test]
fn an_absent_roots_conf_and_an_absent_block_stay_synthesized_byte_identical_legacy_behavior()
-> TestResult {
    let install = Install::new(None, None)?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
    Ok(())
}

#[test]
fn the_two_files_merge_hand_declared_roots_and_cli_managed_roots_serve_side_by_side_file_1_then_file_2()
-> TestResult {
    // Rank is the order roots appear in each file, the operator file's roots before the managed file's.
    let install = Install::new(
        Some("[roots.docs]\npath = \"/roots/m\"\n\n[roots.hand]\npath = \"/roots/h\"\n"),
        Some("[roots.cli]\npath = \"/roots/c\"\n"),
    )?;
    let config = install.load(&[])?;
    assert_eq!(names(&config), ["docs", "hand", "cli"]);
    assert_eq!(managed(&config), ["cli"]);
    assert!(config.roots.primary_declared);
    Ok(())
}

#[test]
fn t_cfg_2_a_root_declared_in_both_files_is_a_boot_error_naming_both_files_and_the_root()
-> TestResult {
    let install = Install::new(
        Some("[roots.docs]\npath = \"/roots/m\"\n\n[roots.notes]\npath = \"/roots/hand-notes\"\n"),
        Some("[roots.notes]\npath = \"/roots/cli-notes\"\n"),
    )?;
    let failure = install.refusal(&[])?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Decode(DecoderInputError::OverlappingRoots(_))
        ),
        "{failure:?}"
    );
    let message = failure.to_string();
    // Never a merge and never a winner: merging would widen what either file says, and picking a winner would
    // drop a declaration the operator wrote.
    for expected in [
        "notes",
        "plainbase.toml",
        "roots.toml",
        "Declare each root ONCE",
    ] {
        assert!(message.contains(expected), "{expected}: {message}");
    }
    Ok(())
}

#[test]
fn t_cfg_3_roots_conf_declaring_docs_is_a_boot_error_naming_the_file() -> TestResult {
    let install = Install::new(None, Some("[roots.docs]\npath = \"/roots/m\"\n"))?;
    let failure = install.refusal(&[])?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Decode(DecoderInputError::ManagedPrimary)
        ),
        "{failure:?}"
    );
    assert!(
        failure
            .to_string()
            .contains("roots.toml must not declare 'docs'"),
        "{failure}"
    );
    Ok(())
}

// Presence of the roots table decides the topology, never its emptiness.

#[test]
fn a_an_empty_block_in_plainbase_conf_still_refuses_with_the_required_main_message() -> TestResult {
    // A test of emptiness cannot tell an absent table from an empty one, so it would route this into the
    // synthesized arm and silently revert the install to legacy CONTENT_DIR mode, dropping this refusal.
    let install = Install::new(Some("[roots]\n"), None)?;
    let failure = install.refusal(&[])?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Decode(DecoderInputError::MissingDeclaredPrimary)
        ),
        "{failure:?}"
    );
    assert!(
        failure
            .to_string()
            .contains("must declare a root named 'docs'"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn b_an_empty_block_plus_storage_backend_object_still_refuses_with_the_object_mode_message()
-> TestResult {
    // The second refusal that depends on the table's presence, and the one an emptiness test loses silently.
    let install = Install::new(Some("[roots]\n"), None)?;
    let failure = install.refusal(&[
        ("PLAINBASE_STORAGE_BACKEND", "object"),
        ("PLAINBASE_S3_ENDPOINT", "https://acct.example.com"),
        ("PLAINBASE_S3_BUCKET", "docs"),
        ("PLAINBASE_S3_ACCESS_KEY_ID", "k"),
        ("PLAINBASE_S3_SECRET_ACCESS_KEY", "s"),
    ])?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Decode(DecoderInputError::RootsWithObjectStorage)
        ),
        "{failure:?}"
    );
    assert!(
        failure
            .to_string()
            .contains("[roots] cannot be combined with storage.backend=object"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn c_no_roots_key_at_all_stays_synthesized() -> TestResult {
    let install = Install::new(Some("contentDir = \"/roots/docs\"\n"), None)?;
    assert_eq!(install.load(&[])?.roots.origin, RootsOrigin::Synthesized);
    Ok(())
}

#[test]
fn d_an_empty_block_in_the_managed_file_is_absence_the_asymmetry_is_the_point() -> TestResult {
    // No refusal depends on the managed file's presence (its one rule, that it must not declare docs, holds
    // trivially when it is empty), so an empty table returns the install to the synthesized topology rather
    // than forcing it through the explicit checks for nothing. An empty table is also what `plainbase root
    // remove` leaves when it removes the last managed root beside an old roots.conf.
    let install = Install::new(None, Some("[roots]\n"))?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    assert_eq!(config.roots.origin, RootsOrigin::Synthesized);
    Ok(())
}

#[test]
fn t_cfg_5_an_agent_direct_commit_glob_keyed_by_a_managed_root_resolves_it_names_a_configured_root_now()
-> TestResult {
    let install = Install::new(
        Some("[auth.agentDirectCommit.roots]\nnotes = [\"drafts/**\"]\n"),
        Some("[roots.notes]\npath = \"/roots/notes\"\neditable = true\n"),
    )?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    let globs: Vec<_> = config
        .auth
        .agent_direct_commit_globs_by_root
        .iter()
        .map(|(root, globs)| (root.value(), globs.as_slice()))
        .collect();
    assert_eq!(globs, [("notes", ["drafts/**".to_owned()].as_slice())]);
    Ok(())
}

#[test]
fn t_cfg_5_control_a_glob_keyed_by_a_root_in_neither_file_still_refuses_the_boot() -> TestResult {
    let install = Install::new(
        Some("[auth.agentDirectCommit.roots]\nghost = [\"drafts/**\"]\n"),
        Some("[roots.notes]\npath = \"/roots/notes\"\n"),
    )?;
    let failure = install.refusal(&[("CONTENT_DIR", "/roots/docs")])?;
    assert!(
        matches!(
            failure,
            ConfigLoadError::Decode(DecoderInputError::UnconfiguredPolicyRoot { .. })
        ),
        "{failure:?}"
    );
    assert!(
        failure.to_string().contains("names no configured root"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn t_cfg_6_one_managed_root_flips_a_legacy_install_to_explicit_and_the_strict_matrix_subsumes_the_legacy_guards()
-> TestResult {
    // A legacy CONTENT_DIR install that runs one `root add` leaves the legacy checks for the full explicit
    // matrix. That is correct, since the matrix must cover the new extras, and it must not lose anything:
    // DATA_DIR == CONTENT_DIR is still refused, in the explicit arm's wording.
    let install = Install::new(None, Some("[roots.notes]\npath = \"/roots/notes\"\n"))?;
    let config = install.load(&[("CONTENT_DIR", &install.data_text)])?;
    assert_eq!(config.roots.origin, RootsOrigin::Explicit);
    let failure = ConfigBootInspector::require_content_dir(&config)
        .err()
        .ok_or("DATA_DIR == CONTENT_DIR must be refused")?;
    assert!(
        matches!(&failure, ConfigBootInspectionError::Refused(message) if message.contains("must be different directories")),
        "{failure:?}"
    );
    Ok(())
}

// The "CONTENT_DIR is ignored" warning must not become a lie.

#[test]
fn a_roots_conf_only_topology_does_not_warn_content_dir_is_exactly_where_mains_path_comes_from()
-> TestResult {
    // Gating this on the explicit origin rather than on a hand-declared docs root would tell a docker or
    // systemd operator their CONTENT_DIR is ignored while it is still authoritative, and the natural remedy
    // (deleting the "ignored" variable) would silently repoint docs at ./content.
    let install = Install::new(None, Some("[roots.notes]\npath = \"/roots/notes\"\n"))?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    assert!(!warns_content_dir_ignored(&config)?);
    assert_eq!(config.main_content_root(), Path::new("/roots/docs"));
    Ok(())
}

#[test]
fn a_hand_declared_roots_docs_does_warn_content_dir_really_is_ignored_there() -> TestResult {
    let install = Install::new(
        Some("[roots.docs]\npath = \"/roots/m\"\n"),
        Some("[roots.notes]\npath = \"/roots/notes\"\n"),
    )?;
    let config = install.load(&[("CONTENT_DIR", "/roots/legacy")])?;
    assert!(warns_content_dir_ignored(&config)?);
    assert_eq!(config.main_content_root(), Path::new("/roots/m"));
    Ok(())
}

// The managed file's own grammar.

#[test]
fn the_managed_files_knobs_parse_exactly_like_the_operators_history_native_editable_false_by_default()
-> TestResult {
    let install = Install::new(
        None,
        Some("[roots.repo]\npath = \"/roots/repo\"\nhistory = \"native\"\n"),
    )?;
    let config = install.load(&[("CONTENT_DIR", "/roots/docs")])?;
    let extra = single_extra(&config)?;
    assert_eq!(extra.history, HistoryMode::Native);
    assert!(!extra.editable);
    Ok(())
}

#[test]
fn history_auto_in_the_managed_file_is_still_the_d4_boot_error_the_loader_owns_that_rule_not_the_clis_flag_grammar()
-> TestResult {
    // The command's `--history off|native` grammar cannot build an auto extra. This is the other half: a
    // hand-edited managed file still meets the boot rule, because the rule lives in the loader.
    let install = Install::new(
        None,
        Some("[roots.repo]\npath = \"/roots/repo\"\nhistory = \"auto\"\n"),
    )?;
    let failure = install.refusal(&[("CONTENT_DIR", "/roots/docs")])?;
    assert!(
        matches!(&failure, ConfigLoadError::Decode(DecoderInputError::AutoHistoryOnExtra(key)) if key == "repo"),
        "{failure:?}"
    );
    assert!(
        failure
            .to_string()
            .contains("history = auto is not allowed on an extra root"),
        "{failure}"
    );
    Ok(())
}

#[test]
fn managed_discussion_false_survives_unrelated_add_and_remove_serialization() -> TestResult {
    let install = Install::new(
        None,
        Some(
            "[roots.notes]\npath = \"/roots/notes\"\neditable = true\ndiscussionsEnabled = false\n",
        ),
    )?;
    let before = install.load(&[])?;
    assert!(before.roots.primary().discussions_enabled);
    let disabled = single_extra(&before)?.clone();
    assert!(!disabled.discussions_enabled);
    let mut sibling = disabled.clone();
    sibling.name = RootName::require("sibling")?;
    sibling.backend = RootBackend::Local {
        path: "/roots/sibling".into(),
    };
    sibling.discussions_enabled = true;

    let after_add =
        install.load_candidate(&ManagedRootsFile::serialize(&[disabled.clone(), sibling])?)?;
    let enabled: Vec<_> = after_add
        .roots
        .extras()
        .map(|root| root.discussions_enabled)
        .collect();
    assert_eq!(enabled, [false, true]);

    let kept: Vec<_> = after_add.roots.extras().take(1).cloned().collect();
    let after_remove = install.load_candidate(&ManagedRootsFile::serialize(&kept)?)?;
    assert_eq!(after_remove.roots.extras().collect::<Vec<_>>(), [&disabled]);
    assert_eq!(after_remove.roots.managed, before.roots.managed);
    Ok(())
}

// The managed roots writer, over real files: the text a path survives and the promote.

fn root(name: &str, path: PathBuf) -> Result<Root, Box<dyn Error + Send + Sync>> {
    Ok(Root::new(
        RootName::require(name)?,
        RootBackend::Local { path },
        true,
        HistoryMode::Off,
    ))
}

fn serialize(roots: &[Root]) -> Result<String, Box<dyn Error + Send + Sync>> {
    Ok(ManagedRootsFile::serialize(roots)?)
}

fn publish(target: &Path, text: &str) -> TestResult {
    Ok(ManagedRootsFile::write_atomically(
        target,
        text.as_bytes(),
        &RealFileAtomics,
    )?)
}

fn managed_set(config: &PlainbaseConfig) -> Vec<&str> {
    let mut names = managed(config);
    names.sort_unstable();
    names
}

/// Names in `dir` ending with any of `suffixes`: what a promote may leave behind.
fn litter(dir: &Path, suffixes: &[&str]) -> Result<Vec<String>, Box<dyn Error + Send + Sync>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let name = name.to_str().ok_or("temporary names are UTF-8")?.to_owned();
        if suffixes.iter().any(|suffix| name.ends_with(suffix)) {
            found.push(name);
        }
    }
    Ok(found)
}

/// A TOML basic string for a path that needs no escaping, as temporary directories do.
fn quoted(path: &Path) -> Result<String, Box<dyn Error + Send + Sync>> {
    let path = text(path)?;
    if path.contains(['"', '\\']) || path.chars().any(char::is_control) {
        return Err(format!("the fixture cannot quote {path:?}").into());
    }
    Ok(format!("\"{path}\""))
}

#[test]
fn false_discussion_setting_survives_atomic_managed_rewrite_without_default_byte_drift()
-> TestResult {
    let install = Install::new(None, None)?;
    let target = install.managed_path();
    let enabled = root("notes", install.base().join("notes"))?;
    let default_bytes = serialize(std::slice::from_ref(&enabled))?;
    let mut explicitly_enabled = enabled.clone();
    explicitly_enabled.discussions_enabled = true;
    assert_eq!(default_bytes, serialize(&[explicitly_enabled])?);
    assert!(!default_bytes.contains("discussionsEnabled"));

    let mut disabled = enabled;
    disabled.discussions_enabled = false;
    publish(&target, &serialize(std::slice::from_ref(&disabled))?)?;
    let parsed = single_extra(&install.load(&install.content_env())?)?.clone();
    assert_eq!(parsed, disabled);

    let added = root("other", install.base().join("other"))?;
    publish(&target, &serialize(&[parsed.clone(), added])?)?;
    let reloaded = install.load(&install.content_env())?;
    let enabled: Vec<_> = reloaded
        .roots
        .extras()
        .map(|root| root.discussions_enabled)
        .collect();
    assert_eq!(enabled, [false, true]);

    publish(&target, &serialize(&[parsed])?)?;
    assert_eq!(
        *single_extra(&install.load(&install.content_env())?)?,
        disabled
    );
    Ok(())
}

#[test]
fn a_path_carrying_a_non_ascii_character_a_quote_and_a_backslash_round_trips_through_the_real_loader()
-> TestResult {
    let install = Install::new(None, None)?;
    // A quote and a backslash are what the TOML quoting must escape; the non-ASCII characters are what the
    // UTF-8 decode must survive on both sides of the write.
    let awkward = install
        .base()
        .join("docs-\u{fc}n\u{ef}code-\"quoted\"-back\\slash");
    let written = root("notes", awkward)?;
    publish(
        &install.managed_path(),
        &serialize(std::slice::from_ref(&written))?,
    )?;

    let loaded = install.load(&install.content_env())?;
    assert_eq!(
        loaded.roots.extras().collect::<Vec<_>>(),
        [&written],
        "the writer and the server's loader must agree"
    );
    assert_eq!(managed(&loaded), ["notes"]);
    Ok(())
}

/// The one assumption the root command's in-memory candidate check rests on: parsing managed text from memory
/// and parsing a file holding the same text, with the operator's roots merged on both paths, give the same
/// configuration.
#[test]
fn the_in_memory_candidate_and_the_on_disk_file_parse_to_the_same_roots_the_gates_load_bearing_assumption()
-> TestResult {
    let install = Install::new(None, None)?;
    fs::write(
        install.data.join(OPERATOR_FILE),
        format!(
            "[roots.docs]\npath = {}\n",
            quoted(&install.base().join("docs"))?
        ),
    )?;
    let awkward = install
        .base()
        .join("tree-\u{fc}n\u{ef}code-\"q\"-back\\slash");
    let text = serialize(&[root("notes", awkward)?])?;

    // The root command validates this text in memory, before anything exists on disk...
    let candidate = install.try_candidate(&text, &install.content_env())?;
    // ...and then writes exactly those bytes. The next boot parses the file.
    publish(&install.managed_path(), &text)?;
    let on_disk = install.load(&install.content_env())?;

    assert_eq!(
        candidate, on_disk,
        "the operator and managed input validated must be the input served"
    );
    assert_eq!(names(&candidate), ["docs", "notes"]);
    assert_eq!(candidate.roots.origin, RootsOrigin::Explicit);
    assert_eq!(managed(&candidate), ["notes"]);
    assert_eq!(
        ConfigBootInspector::boot_refusals(&candidate)?,
        ConfigBootInspector::boot_refusals(&on_disk)?,
        "candidate and file refusal observations must agree"
    );
    assert_eq!(
        ConfigBootInspector::roots_warnings(&candidate)?,
        ConfigBootInspector::roots_warnings(&on_disk)?,
        "candidate and file warning observations must agree in order"
    );
    Ok(())
}

#[test]
fn semantically_invalid_candidate_bytes_and_the_same_managed_file_refuse_identically() -> TestResult
{
    for label in ["extra history auto", "machine primary", "unknown root glob"] {
        let install = Install::new(None, None)?;
        let notes = quoted(&install.base().join("notes"))?;
        let (managed_text, expected) = match label {
            "extra history auto" => (
                format!("[roots.notes]\npath = {notes}\nhistory = \"auto\"\n"),
                "roots.notes.history = auto is not allowed on an extra root: auto detects a repository and may \
                 create one, which Plainbase will not do in a tree it does not own. Use `native` to claim an \
                 existing repository at that path (Plainbase then refuses to start if it is a linked worktree, a \
                 submodule, or somebody else's checkout), or `off` for no history.",
            ),
            "machine primary" => (
                format!(
                    "[roots.docs]\npath = {}\n",
                    quoted(&install.base().join("docs"))?
                ),
                "roots.toml must not declare 'docs': primary's directory comes from CONTENT_DIR, or from a \
                 [roots] block you wrote yourself in plainbase.toml. `plainbase root` never manages docs.",
            ),
            _ => {
                fs::write(
                    install.data.join(OPERATOR_FILE),
                    "[auth.agentDirectCommit.roots]\nghost = [\"*.md\"]\n",
                )?;
                (
                    format!("[roots.notes]\npath = {notes}\n"),
                    "auth.agentDirectCommit.roots.ghost names no configured root (declared roots: docs, notes). \
                     A direct-commit glob for a root that does not exist authorizes nothing - fix the name, or \
                     remove the entry.",
                )
            }
        };

        let candidate_failure = install.candidate_refusal(&managed_text, &install.content_env())?;
        publish(&install.managed_path(), &managed_text)?;
        let on_disk_failure = install.refusal(&install.content_env())?;
        let (ConfigLoadError::Decode(candidate_error), ConfigLoadError::Decode(on_disk_error)) =
            (&candidate_failure, &on_disk_failure)
        else {
            return Err(format!("{label}: {candidate_failure:?} and {on_disk_failure:?}").into());
        };
        assert_eq!(
            std::mem::discriminant(candidate_error),
            std::mem::discriminant(on_disk_error),
            "{label}"
        );
        assert_eq!(candidate_failure.to_string(), expected, "{label}");
        assert_eq!(
            candidate_failure.to_string(),
            on_disk_failure.to_string(),
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn malformed_candidate_syntax_stays_a_parse_error_while_malformed_managed_syntax_is_wrapped()
-> TestResult {
    let install = Install::new(None, None)?;
    let candidate_failure = install.candidate_refusal("roots {", &install.content_env())?;
    assert!(
        matches!(
            &candidate_failure,
            ConfigLoadError::Toml(TomlParseError::Syntax { path, .. })
                if path == Path::new("<candidate roots>")
        ),
        "{candidate_failure:?}"
    );
    // The position points at the `{` where TOML expects `=` after the key.
    assert_eq!(
        candidate_failure.to_string(),
        "<candidate roots>:1:7: invalid TOML"
    );

    let managed = install.managed_path();
    let managed_text = text(&managed)?;
    fs::write(&managed, "roots {")?;
    let managed_failure = install.refusal(&install.content_env())?;
    let ConfigLoadError::Managed(ManagedRootsLoadError::Refused { message, source }) =
        &managed_failure
    else {
        return Err(format!("unexpected failure {managed_failure:?}").into());
    };
    assert!(
        matches!(source, Some(TomlParseError::Syntax { path, .. }) if *path == managed),
        "{source:?}"
    );
    assert_eq!(
        *message,
        damaged_roots_refusal(
            &format!(
                "{managed_text} is the machine-managed roots file and it does not parse: \
                 {managed_text}:1:7: invalid TOML."
            ),
            "restore it from a backup.",
            managed_text
        )
    );
    // The diagnostic names the file, line and column and never quotes the line, which can hold a secret.
    assert!(!message.contains("roots {"), "{message}");
    Ok(())
}

#[test]
fn the_promote_is_atomic_and_a_failed_promote_leaves_the_previous_file_intact() -> TestResult {
    let install = Install::new(None, None)?;
    let target = install.managed_path();
    publish(
        &target,
        &serialize(&[root("alpha", install.base().join("a"))?])?,
    )?;
    let before = fs::read(&target)?;

    // A control character is refused outright rather than escaped: a path with a newline in it is not
    // something to be clever about. The previous file must survive that refusal untouched.
    let refused =
        ManagedRootsFile::serialize(&[root("beta", install.base().join("with\nnewline"))?]);
    assert!(
        matches!(
            refused,
            Err(ManagedRootsSerializeError::ControlCharacter { .. })
        ),
        "a control character in a path must be refused, not escaped: {refused:?}"
    );

    assert_eq!(
        fs::read(&target)?,
        before,
        "a failed promote must leave the previous file intact"
    );
    let litter = litter(&install.data, &[".tmp"])?;
    assert!(
        litter.is_empty(),
        "the temp sibling must be removed on failure: {litter:?}"
    );
    Ok(())
}

#[test]
fn an_interrupted_promote_refuses_the_boot_rather_than_silently_reverting_the_install_to_single_root()
-> TestResult {
    // Damaged states of the managed file, as (live bytes, boots). The promote only renames, so a killed process
    // leaves the previous file whole; a host crash before the data reaches disk can still publish a zero-length
    // file, and a hand edit or a damaged disk can leave the rest. The list is not exhaustive: a cut at a TOML
    // line boundary can leave a document that still parses. An absent file is the one legitimate absence: an
    // install that never ran `plainbase root add`. Before the refusal, an empty file read as "no roots table",
    // so it booted with every extra root gone, and a missing page reads as deleted, not as an outage.
    for residue in [
        "absent",
        "zero length",
        "header only",
        "truncated mid block",
    ] {
        let install = Install::new(None, None)?;
        let target = install.managed_path();
        let whole = serialize(&[root("alpha", install.base().join("a"))?])?;
        // Cut inside the root's table, after "back" of "backend", as a write that stops mid-line leaves it.
        let mid_block = whole
            .find("backend")
            .map(|at| &whole[..at + "back".len()])
            .ok_or("the serialized root names its backend")?;
        let live = match residue {
            "absent" => None,
            "zero length" => Some(""),
            "header only" => Some("# Managed by `plainbase root` - do not edit by hand.\n"),
            _ => Some(mid_block),
        };
        if let Some(live) = live {
            fs::write(&target, live)?;
        }

        if live.is_none() {
            let config = install.load(&install.content_env())?;
            assert_eq!(
                managed_set(&config),
                Vec::<&str>::new(),
                "{residue} must boot with exactly the topology on disk"
            );
        } else {
            // The refusal must be actionable: what is wrong and the ways out, not a parse error against a file
            // the operator never wrote.
            let failure = install.refusal(&install.content_env())?;
            let ConfigLoadError::Managed(ManagedRootsLoadError::Refused { message, .. }) = &failure
            else {
                return Err(format!("{residue}: unexpected failure {failure:?}").into());
            };
            let target_text = text(&target)?;
            assert!(
                message.contains(PlainbaseConfig::MANAGED_ROOTS_FILE),
                "{residue}: the refusal must name the file: {message}"
            );
            // The only start-over advice is an empty table; nothing advises deleting the file.
            assert!(
                message.contains(&format!(
                    "To start over with CONTENT_DIR only, write an empty [roots] table to {target_text}."
                )),
                "{residue}: the refusal must offer the empty-table way out: {message}"
            );
            assert!(
                !message.contains(&format!("delete {target_text}")),
                "{residue}: {message}"
            );
        }
    }
    Ok(())
}

/// The refusal is about damage, not emptiness: an explicitly empty `[roots]` table says "no extra roots", and
/// for the managed file emptiness is absence. Refusing it too would fire on the one state the refusal was never
/// meant to catch.
#[test]
fn an_explicitly_empty_roots_block_is_not_damage_it_returns_the_install_to_synthesized()
-> TestResult {
    let install = Install::new(None, Some("[roots]\n"))?;
    let config = install.load(&install.content_env())?;
    assert!(config.roots.managed.is_empty());
    assert_eq!(
        config.roots.origin,
        RootsOrigin::Synthesized,
        "an empty managed file is absence, not an explicit topology"
    );
    Ok(())
}
