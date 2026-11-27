//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/RootCommandNativeHistoryTest.kt`.
//!
//! The CLI checks the whole candidate topology through the same gate as the server.
//! A list of CLI checks missed existing invalid roots, the Git binary and version checks,
//! and repository access. It also refused missing extra roots that the server allows at boot
//! and serves as unavailable (503). These fixtures use real Git so the gate sees each topology.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use indexmap::IndexMap;
use plainbase_cli::boot_gate_for;
use plainbase_cli::cli::RootCommand;
use plainbase_config::{InvocationInputs, PlainbaseConfig};
use plainbase_domain::kt;
use plainbase_domain::root::HistoryMode;
use plainbase_fs::close_file;

#[path = "support/command.rs"]
pub mod command;
pub use command::NativeCommandOutputCapture;

const DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native_history/doc.md"
));
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native_history/readme.md"
));
const NESTED_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native_history/p.md"
));
const BROKEN_ROOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root_command_native_history/broken_root.toml"
));

/// Run fixture Git outside the executor being tested, retaining the combined failure diagnostic.
pub fn git(dir: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<()> {
    let mut command = Command::new("git");
    let (mut reader, writer) = io::pipe()?;
    command
        .current_dir(dir)
        .args(args)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer);
    let mut child = command.spawn()?;
    // Keeping the parent's pipe writers open would prevent the drain from reaching EOF.
    drop(command);
    let mut output = Vec::new();
    let read = reader.read_to_end(&mut output);
    let closed = close_file(reader);
    let status = child.wait();
    read.and(closed)?;
    if status?.success() {
        return Ok(());
    }

    let args = args
        .iter()
        .map(|arg| arg.as_ref().to_string_lossy())
        .collect::<Vec<_>>();
    Err(io::Error::other(format!(
        "git {} failed in {}: {}",
        args.join(" "),
        dir.display(),
        kt::decode_to_string(&output)
    )))
}

fn write_fixture(path: &Path, content: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(content.as_bytes());
    written.and(close_file(file))
}

pub fn repo(dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    git(dir, &["init", "-q"])?;
    git(dir, &["config", "user.email", "t@example.com"])?;
    git(dir, &["config", "user.name", "T"])?;
    write_fixture(&dir.join("doc.md"), DOC)?;
    git(dir, &["add", "."])?;
    git(dir, &["commit", "-qm", "seed"])?;
    Ok(dir.to_owned())
}

#[derive(Debug)]
pub struct World {
    pub base: PathBuf,
    pub data: PathBuf,
    pub content: PathBuf,
    pub env: IndexMap<String, String>,
}

impl World {
    pub fn roots_conf(&self) -> PathBuf {
        self.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE)
    }

    pub fn add(
        &self,
        name: &str,
        path: &Path,
        extra: &[&str],
        capture: &NativeCommandOutputCapture,
    ) -> i32 {
        let mut args = vec![OsString::from("add"), name.into(), path.into()];
        args.extend(extra.iter().map(OsString::from));
        RootCommand::run(&args, self.env.clone(), &capture.current())
    }
}

pub type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn world<T>(block: impl FnOnce(&World) -> TestResult<T>) -> TestResult<T> {
    let temporary = tempfile::Builder::new()
        .prefix("pb-root-native-history")
        .tempdir()?;
    let base = temporary.path().to_owned();
    let data = base.join("data");
    let content = base.join("content");
    fs::create_dir(&data)?;
    fs::create_dir(&content)?;
    write_fixture(&content.join("readme.md"), README)?;
    let mut env = IndexMap::new();
    for (key, path) in [("DATA_DIR", &data), ("CONTENT_DIR", &content)] {
        let value = path.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fixture path is not valid UTF-8: {path:?}"),
            )
        })?;
        env.insert(key.to_owned(), value.to_owned());
    }
    block(&World {
        base,
        data,
        content,
        env,
    })
}

/// A refusal must keep the managed roots file absent and leave no temporary sibling.
pub fn assert_refused(world: &World, exit: i32) -> TestResult {
    assert_eq!(
        exit, 1,
        "the CLI accepted a `native` root that `serve` would refuse to boot on"
    );
    assert!(
        !world.roots_conf().try_exists()?,
        "a refusal must write NOTHING"
    );
    let mut litter = Vec::new();
    for entry in fs::read_dir(&world.data)? {
        let name = entry?.file_name();
        if name.as_encoded_bytes().ends_with(b".tmp") {
            litter.push(name);
        }
    }
    assert!(
        litter.is_empty(),
        "a temp sibling survived a refusal: {litter:?}"
    );
    Ok(())
}

/// Capture only the operator-facing channel for this invocation.
pub fn capture_stderr(block: impl FnOnce(&NativeCommandOutputCapture)) -> String {
    NativeCommandOutputCapture::default().capture_stderr(block)
}

#[test]
fn a_a_plain_readable_directory_that_is_not_a_repo_at_all_is_refused() -> TestResult {
    world(|w| {
        let plain = w.base.join("plain");
        fs::create_dir(&plain)?;
        let exit = w.add(
            "plain",
            &plain,
            &["--history", "native"],
            &NativeCommandOutputCapture::default(),
        );
        assert_refused(w, exit)
    })
}

#[test]
fn b_a_linked_worktree_is_refused_plainbase_must_never_commit_into_somebody_elses_checkout()
-> TestResult {
    world(|w| {
        let origin = repo(&w.base.join("origin"))?;
        let linked = w.base.join("linked");
        add_worktree(&origin, &linked)?;
        let exit = w.add(
            "linked",
            &linked,
            &["--history", "native"],
            &NativeCommandOutputCapture::default(),
        );
        assert_refused(w, exit)
    })
}

#[test]
fn c_a_submodule_is_refused() -> TestResult {
    world(|w| {
        let inner = repo(&w.base.join("inner"))?;
        let outer = repo(&w.base.join("outer"))?;
        // Limit the file-transport exception to fixture setup. Git disallows it for submodules by default.
        git(
            &outer,
            &[
                "-c".as_ref(),
                "protocol.file.allow=always".as_ref(),
                "submodule".as_ref(),
                "add".as_ref(),
                "-q".as_ref(),
                inner.as_os_str(),
                "sub".as_ref(),
            ],
        )?;
        let exit = w.add(
            "sub",
            &outer.join("sub"),
            &["--history", "native"],
            &NativeCommandOutputCapture::default(),
        );
        assert_refused(w, exit)
    })
}

#[test]
fn d_a_directory_nested_inside_a_surrounding_checkout_is_refused_the_case_that_would_commit_into_the_operators_real_repo()
-> TestResult {
    world(|w| {
        let surrounding = repo(&w.base.join("surrounding"))?;
        let nested = surrounding.join("docs");
        fs::create_dir_all(&nested)?;
        write_fixture(&nested.join("p.md"), NESTED_PAGE)?;
        let exit = w.add(
            "nested",
            &nested,
            &["--history", "native"],
            &NativeCommandOutputCapture::default(),
        );
        assert_refused(w, exit)
    })
}

#[test]
fn the_control_a_real_standalone_repo_is_accepted() -> TestResult {
    world(|w| {
        let standalone = repo(&w.base.join("standalone"))?;
        assert_eq!(
            w.add(
                "standalone",
                &standalone,
                &["--history", "native"],
                &NativeCommandOutputCapture::default(),
            ),
            0
        );
        assert!(w.roots_conf().try_exists()?);
        let config = InvocationInputs::capture_for(w.env.clone())?.load()?;
        let histories: Vec<_> = config.roots.extras().map(|root| root.history).collect();
        assert_eq!(histories, [HistoryMode::Native]);
        Ok(())
    })
}

#[test]
fn the_second_control_history_off_over_that_same_plain_directory_is_accepted() -> TestResult {
    world(|w| {
        let plain = w.base.join("plain");
        fs::create_dir(&plain)?;
        assert_eq!(
            w.add("plain", &plain, &[], &NativeCommandOutputCapture::default()),
            0
        );
        assert!(w.roots_conf().try_exists()?);
        Ok(())
    })
}

#[test]
fn the_probe_first_direction_a_native_root_on_a_path_that_is_not_there_is_accepted_because_serve_degrades_it_to_503()
-> TestResult {
    world(|w| {
        // A missing extra is allowed to serve 503. Git checks resume at boot when it is available.
        assert_eq!(
            w.add(
                "notyet",
                Path::new("/mnt/definitely-not-mounted"),
                &["--history", "native"],
                &NativeCommandOutputCapture::default(),
            ),
            0
        );
        assert!(w.roots_conf().try_exists()?);
        Ok(())
    })
}

#[test]
fn instance_seven_an_unrelated_off_add_over_an_existing_native_root_that_went_bad_warns_names_it_and_proceeds()
-> TestResult {
    world(|w| {
        seed_broken_root(w)?;
        let before = fs::read(w.roots_conf())?;
        let unrelated = w.base.join("unrelated");
        fs::create_dir(&unrelated)?;

        // Reporting an inherited fault lets the operator see it while still making unrelated changes.
        let err = capture_stderr(|capture| {
            assert_eq!(
                w.add("unrelated", &unrelated, &[], capture),
                0,
                "a pre-existing fault must not block an unrelated add"
            );
        });
        assert!(err.contains("WARNING"), "expected a warning: {err}");
        assert!(
            err.contains("broken"),
            "the warning must name the root: {err}"
        );
        assert_ne!(
            fs::read(w.roots_conf())?,
            before,
            "the add should have been written"
        );
        let config = InvocationInputs::capture_for(w.env.clone())?.load()?;
        let names: Vec<_> = config
            .roots
            .list()
            .iter()
            .map(|root| root.name.value())
            .collect();
        assert_eq!(names, ["docs", "broken", "unrelated"]);
        Ok(())
    })
}

#[test]
fn the_sibling_on_that_same_broken_install_an_add_that_introduces_a_new_fault_is_refused_and_the_message_names_the_new_one()
-> TestResult {
    world(|w| {
        seed_broken_root(w)?;
        let before = fs::read(w.roots_conf())?;
        let nested_in_main = w.content.join("deeper");
        fs::create_dir_all(&nested_in_main)?;

        let err = capture_stderr(|capture| {
            assert_eq!(
                w.add("deeper", &nested_in_main, &[], capture),
                1,
                "an add that introduces a nesting violation must be refused"
            );
        });
        assert!(
            err.contains("roots.deeper"),
            "the refusal must name the new fault: {err}"
        );
        assert_eq!(
            fs::read(w.roots_conf())?,
            before,
            "a refusal writes nothing"
        );
        Ok(())
    })
}

#[test]
fn an_invalid_root_can_always_be_removed_the_operator_is_never_trapped_inside_a_config_only_this_command_can_repair()
-> TestResult {
    world(|w| {
        seed_broken_root(w)?;
        let inputs = InvocationInputs::capture_for(w.env.clone())?;
        assert!(
            !boot_gate_for(&inputs.load()?)?.refusals.is_empty(),
            "precondition: the current install must refuse to boot"
        );

        capture_stderr(|capture| {
            assert_eq!(
                RootCommand::run(
                    &["remove".into(), "broken".into()],
                    w.env.clone(),
                    &capture.current()
                ),
                0
            );
        });
        assert!(!w.roots_conf().try_exists()?);
        assert!(
            boot_gate_for(&inputs.load()?)?.refusals.is_empty(),
            "removing the offending root must make the config bootable again"
        );
        Ok(())
    })
}

fn add_worktree(origin: &Path, worktree: &Path) -> io::Result<()> {
    git(
        origin,
        &[
            "worktree".as_ref(),
            "add".as_ref(),
            "-q".as_ref(),
            worktree.as_os_str(),
        ],
    )
}

fn seed_broken_root(w: &World) -> TestResult {
    let broken = repo(&w.base.join("broken"))?;
    let path = broken.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "fixture path is not valid UTF-8",
        )
    })?;
    assert_eq!(BROKEN_ROOT.matches("__ROOT_PATH__").count(), 1);
    let text = BROKEN_ROOT.replace("__ROOT_PATH__", &serde_json::to_string(path)?);
    write_fixture(&w.roots_conf(), &text)?;

    // Replace a once-valid repository with a linked checkout after declaring it in the managed file.
    let host = repo(&w.base.join("host"))?;
    fs::remove_dir_all(&broken)?;
    add_worktree(&host, &broken)?;
    Ok(())
}
