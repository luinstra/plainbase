//! The `paths` command: reports the selected state paths without decoding config or acquiring state.

use std::ffi::OsString;
use std::path::Path;

use clap::{ArgGroup, CommandFactory, Parser};
use indexmap::IndexMap;
use plainbase_config::{ConfigLoadError, InvocationInputs, PlainbaseConfig, StatePathsError};
use serde::Serialize;

use crate::cli::argv::{TailKind, parse_tail};
use crate::cli::{
    LaunchContextError, LocalLaunchContext, LocalLaunchContextValidator, PathFrameTooLarge,
    PathTextError, PathWire, PathsByteOutput, UNSAFE_PATH_INPUT,
};

const SIZE_ERROR: &str = "path result exceeds 65536 UTF-8 bytes; use shorter absolute paths";
const INVALID_DATA_DIR: &str = "DATA_DIR is not a valid path; set an explicit absolute DATA_DIR";
const UNEXPECTED: &str = "failed to inspect paths";
const OUTPUT_FAILED: &str = "paths: output failed";
/// The operator file the selected state directory would hold. It is named here, never read.
const OPERATOR_FILE: &str = "plainbase.toml";

/// Path metadata only: no config decoding, state acquisition, stdin, logging or startup.
#[derive(Debug)]
pub struct PathsCommand;

#[derive(Debug, Parser)]
#[command(
    name = "plainbase paths",
    about = "Print the selected state and configuration paths.",
    disable_help_flag = true,
    group(ArgGroup::new("action").required(true).args(["json", "help"]))
)]
struct PathsArgs {
    /// Print a JSON report.
    #[arg(long)]
    json: bool,
    /// Print help.
    #[arg(short, long)]
    help: bool,
}

impl PathsCommand {
    pub(super) fn help_command() -> clap::Command {
        PathsArgs::command()
    }

    /// Runs over the process environment and working directory. They are captured only once the arguments
    /// ask for `--json`, so help and usage never depend on them.
    pub fn run_as_main(args: &[OsString], output: &dyn PathsByteOutput) -> i32 {
        Self::dispatch(args, output, || {
            let inputs = InvocationInputs::capture().map_err(|_| Refusal::Unexpected)?;
            response(
                inputs.environment(),
                inputs.cwd(),
                inputs.legacy_probe_dir(),
            )
        })
    }

    /// Runs over supplied invocation inputs: 0 after publishing a result, 2 after printing usage, else 1.
    pub fn run(
        args: &[OsString],
        output: &dyn PathsByteOutput,
        env: &IndexMap<String, String>,
        invocation_cwd: &Path,
        legacy_probe_dir: &Path,
    ) -> i32 {
        Self::dispatch(args, output, || {
            response(env, invocation_cwd, legacy_probe_dir)
        })
    }

    fn dispatch(
        args: &[OsString],
        output: &dyn PathsByteOutput,
        json: impl FnOnce() -> Result<String, Refusal>,
    ) -> i32 {
        let outcome =
            match parse_tail::<PathsArgs>(None, args, TailKind::Flagged { native_path: None }) {
                Ok(args) if args.json => {
                    json().and_then(|json| publish_result(output, &frame(&json)?))
                }
                Ok(_) => {
                    let help = Self::help_command().render_help().to_string();
                    frame(help.trim_end_matches('\n'))
                        .and_then(|help| publish_result(output, &help))
                }
                // A generated synopsis leaves refused tokens out of the byte frame.
                Err(_) => frame(&PathsArgs::command().render_usage().to_string())
                    .map(|usage| if output.error(&usage) { 2 } else { 1 }),
            };
        // This public boundary never discloses the text of an unexpected failure.
        outcome.unwrap_or_else(|refusal| refuse(output, refusal.message()))
    }
}

/// A refused `paths` run, carrying the one diagnostic an operator may see.
#[derive(Debug)]
enum Refusal {
    TooLarge,
    InvalidDataDir,
    UnsafePathInput,
    /// A state path or legacy refusal whose own text is safe to print.
    Shown(String),
    Unexpected,
}

impl Refusal {
    fn message(&self) -> &str {
        match self {
            Self::TooLarge => SIZE_ERROR,
            Self::InvalidDataDir => INVALID_DATA_DIR,
            Self::UnsafePathInput => UNSAFE_PATH_INPUT,
            Self::Shown(message) => message,
            Self::Unexpected => UNEXPECTED,
        }
    }
}

impl From<PathFrameTooLarge> for Refusal {
    fn from(_: PathFrameTooLarge) -> Self {
        Self::TooLarge
    }
}

impl From<LaunchContextError> for Refusal {
    fn from(error: LaunchContextError) -> Self {
        match error {
            LaunchContextError::UnsafePathInput => Self::UnsafePathInput,
            LaunchContextError::Load(ConfigLoadError::Paths(error)) => match error {
                // The refused DATA_DIR may hold a secret, so its text is never echoed.
                StatePathsError::InvalidPath { .. } => Self::InvalidDataDir,
                safe @ (StatePathsError::InvalidInvocationCwd
                | StatePathsError::BlankDataDir
                | StatePathsError::InvalidHome) => Self::Shown(safe.to_string()),
            },
            LaunchContextError::Load(legacy @ ConfigLoadError::LegacyState(_)) => {
                Self::Shown(legacy.to_string())
            }
            LaunchContextError::Load(_) => Self::Unexpected,
        }
    }
}

impl From<PathTextError> for Refusal {
    fn from(error: PathTextError) -> Self {
        match error {
            PathTextError::NonUtf8Path => Self::UnsafePathInput,
            PathTextError::EmptyFrame | PathTextError::InvalidUtf8(_) => Self::Unexpected,
        }
    }
}

fn response(
    env: &IndexMap<String, String>,
    cwd: &Path,
    legacy_probe_dir: &Path,
) -> Result<String, Refusal> {
    let paths = LocalLaunchContextValidator::observe(env, cwd, legacy_probe_dir)?;
    let context = LocalLaunchContext::from(&paths)?;
    let value = PathsResponse {
        schema_version: 1,
        kind: "paths",
        context,
        config_files: PathsConfigFiles {
            operator: path_text(&paths.data_dir.join(OPERATOR_FILE))?,
            managed_roots: path_text(&paths.data_dir.join(PlainbaseConfig::MANAGED_ROOTS_FILE))?,
        },
        configuration: "not_checked",
        local_attach_protocol: None,
    };
    serde_json::to_string(&value).map_err(|_| Refusal::Unexpected)
}

fn path_text(path: &Path) -> Result<String, Refusal> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(Refusal::UnsafePathInput)
}

fn frame(text: &str) -> Result<Vec<u8>, Refusal> {
    Ok(PathWire::encode(text)?)
}

fn publish_result(output: &dyn PathsByteOutput, result: &[u8]) -> Result<i32, Refusal> {
    if output.result(result) {
        return Ok(0);
    }
    output.error(&frame(OUTPUT_FAILED)?);
    Ok(1)
}

fn refuse(output: &dyn PathsByteOutput, message: &str) -> i32 {
    let frame = PathWire::encode(&format!("paths: {}", escape_diagnostic(message)))
        // The fixed size refusal is far below the limit, so it is framed directly with its LF.
        .unwrap_or_else(|PathFrameTooLarge| format!("paths: {SIZE_ERROR}\n").into_bytes());
    output.error(&frame);
    1
}

/// Keeps a diagnostic on one line. Every escaped character is a single UTF-16 unit, so walking scalars
/// escapes exactly the characters a UTF-16 walk would.
fn escape_diagnostic(message: &str) -> String {
    let mut escaped = String::with_capacity(message.len());
    for ch in message.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\r' => escaped.push_str("\\r"),
            '\n' => escaped.push_str("\\n"),
            '\t' => escaped.push_str("\\t"),
            '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' => {
                escaped.push_str(&format!("\\u{:04x}", u32::from(ch)));
            }
            other => escaped.push(other),
        }
    }
    escaped
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PathsResponse {
    schema_version: i32,
    kind: &'static str,
    context: LocalLaunchContext,
    config_files: PathsConfigFiles,
    configuration: &'static str,
    local_attach_protocol: Option<i32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PathsConfigFiles {
    operator: String,
    managed_roots: String,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;
    use std::fs::{self, File};
    use std::io::{self, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::{Arc, Mutex};

    use plainbase_config::ConfigLoader;
    use plainbase_fs::Marker;
    use serde::Deserialize;

    use super::*;
    use crate::cli::{CommandStream, StreamPathsByteOutput};

    macro_rules! fixture {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/paths_command/",
                $name
            ))
        };
    }

    const CHILD: &str = "PLAINBASE_PATHS_COMMAND_CHILD";
    const CHILD_RESULT: &str = "paths-command-child-result:";
    const CHILD_TEST: &str = "cli::paths_command::tests::unsafe_contributing_scalars_refuse_before_legacy_observation_and_explicit_ignores_home";
    const USAGE: &str = "Usage: plainbase paths <--json|--help>";

    #[derive(Clone, Default)]
    struct Bytes(Arc<Mutex<Vec<u8>>>);

    impl Bytes {
        fn get(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Write for Bytes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct PathsCapture {
        out: Bytes,
        err: Bytes,
        output: StreamPathsByteOutput,
    }

    impl PathsCapture {
        fn new() -> Self {
            let out = Bytes::default();
            let err = Bytes::default();
            let output = StreamPathsByteOutput::new(
                CommandStream::new(out.clone()),
                CommandStream::new(err.clone()),
            );
            Self { out, err, output }
        }

        fn run(&self, args: &[&str], env: &[(&str, &str)], cwd: &Path) -> i32 {
            PathsCommand::run(&strings(args), &self.output, &environment(env), cwd, cwd)
        }
    }

    /// Counts write calls; a broken stream fails each one with an ordinary I/O error.
    #[derive(Clone)]
    struct CountingStream(Arc<Mutex<Counted>>);

    struct Counted {
        broken: bool,
        writes: usize,
        bytes: Vec<u8>,
    }

    impl CountingStream {
        fn new(broken: bool) -> Self {
            Self(Arc::new(Mutex::new(Counted {
                broken,
                writes: 0,
                bytes: Vec::new(),
            })))
        }

        fn stream(&self) -> CommandStream {
            CommandStream::new(self.clone())
        }

        fn writes(&self) -> usize {
            self.0.lock().unwrap().writes
        }

        fn bytes(&self) -> Vec<u8> {
            self.0.lock().unwrap().bytes.clone()
        }
    }

    impl Write for CountingStream {
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            let mut counted = self.0.lock().unwrap();
            counted.writes += 1;
            if counted.broken {
                return Err(io::Error::other("synthetic failure"));
            }
            counted.bytes.extend_from_slice(frame);
            Ok(frame.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Puts a directory's permissions back so the temporary tree can be removed; never panics.
    struct RestoreMode(PathBuf, fs::Permissions);

    impl Drop for RestoreMode {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, self.1.clone());
        }
    }

    fn fixture_base() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("pb-paths-command")
            .tempdir()
            .unwrap();
        // A child process reports its working directory with symlinks resolved.
        let base = dir.path().canonicalize().unwrap();
        (dir, base)
    }

    fn strings(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn environment(pairs: &[(&str, &str)]) -> IndexMap<String, String> {
        pairs
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    fn encoded(text: &str) -> Vec<u8> {
        PathWire::encode(text).unwrap()
    }

    fn entries(dir: &Path) -> Vec<PathBuf> {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        entries
    }

    fn expected_response(data: &Path, source: &str, mode: &str, cwd: &Path) -> String {
        let lines: Vec<_> = fixture!("response.json").split_terminator('\n').collect();
        assert_eq!(lines.len(), 1);
        lines[0]
            .replace("$DATA", text(data))
            .replace("$SOURCE", source)
            .replace("$MODE", mode)
            .replace("$CWD", text(cwd))
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    /// Runs the production entry point in a child process whose real environment is exactly `env`.
    fn captured_child(cwd: &Path, env: &[(&str, &[u8])]) -> (i32, String, String) {
        let output = Command::new(std::env::current_exe().unwrap())
            .args([CHILD_TEST, "--exact", "--nocapture"])
            .current_dir(cwd)
            .env_clear()
            .envs(
                env.iter()
                    .map(|&(name, value)| (name, OsStr::from_bytes(value))),
            )
            .env(CHILD, "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // Requiring the result line keeps a child that ran no test from passing.
        let (_, result) = stdout
            .split_once(CHILD_RESULT)
            .unwrap_or_else(|| panic!("no child result in {stdout:?}"));
        serde_json::from_str(result.split('\n').next().unwrap()).unwrap()
    }

    fn regular_files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(next) = pending.pop() {
            for entry in fs::read_dir(&next).unwrap() {
                let path = entry.unwrap().path();
                let kind = fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_dir() {
                    pending.push(path);
                } else if kind.is_file() {
                    let name = path.strip_prefix(dir).unwrap().to_owned();
                    files.insert(name, fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    #[test]
    fn us_ascii_printstreams_publish_exact_unicode_utf8_json_and_help_bytes() {
        let (_dir, base) = fixture_base();
        let home = base.join("home ü \u{1f332}");
        let capture = PathsCapture::new();
        assert_eq!(capture.run(&["--json"], &[("HOME", text(&home))], &base), 0);
        let data = home.join(".plainbase");
        let expected = expected_response(&data, "home_env", "implicit_home", &base);
        assert_eq!(capture.out.get(), encoded(&expected));
        assert!(capture.err.get().is_empty());
        assert!(!home.exists());
        let help = PathsCapture::new();
        assert_eq!(help.run(&["--help"], &[], &base), 0);
        let help_text = PathWire::decode(&help.out.get()).unwrap();
        assert!(help_text.contains("Print the selected state and configuration paths."));
        assert!(help_text.contains(USAGE));
        assert!(help.err.get().is_empty());
        assert!(entries(&base).is_empty());
    }

    #[derive(Deserialize)]
    struct ControlNames {
        cwd: String,
        home: String,
    }

    #[test]
    fn whole_legacy_diagnostic_is_unicode_utf8_and_controls_become_exactly_one_escaped_line() {
        let names: ControlNames = serde_json::from_str(fixture!("control-names.json")).unwrap();
        let (_dir, base) = fixture_base();
        let cwd = base.join(&names.cwd);
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(cwd.join("data")).unwrap();
        File::create_new(cwd.join("data/custom.css")).unwrap();
        let home = base.join(&names.home);
        let env = environment(&[("HOME", text(&home))]);
        let ordinary = ConfigLoader::data_dir_from(&env, &cwd, &cwd).unwrap_err();
        assert!(matches!(ordinary, ConfigLoadError::LegacyState(_)));
        let ordinary = ordinary.to_string();
        assert!(ordinary.contains('\n'));
        let capture = PathsCapture::new();
        assert_eq!(
            PathsCommand::run(&strings(&["--json"]), &capture.output, &env, &cwd, &cwd),
            1
        );
        let escaped = ordinary
            .replace('\\', "\\\\")
            .replace('\r', "\\r")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
            .replace('\u{1}', "\\u0001")
            .replace('\u{7f}', "\\u007f")
            .replace('\u{85}', "\\u0085");
        assert_eq!(capture.err.get(), encoded(&format!("paths: {escaped}")));
        assert!(capture.out.get().is_empty());
        assert!(!home.exists());
    }

    #[test]
    fn argument_errors_have_no_result_and_exact_status_two_usage() {
        #[derive(Deserialize)]
        struct ArgvCase {
            argv: Vec<String>,
            status: i32,
        }

        let (_dir, base) = fixture_base();
        let cases: Vec<ArgvCase> = serde_json::from_str(fixture!("arguments.json")).unwrap();
        assert_eq!(cases.len(), 7);
        for case in cases {
            let args: Vec<_> = case.argv.into_iter().map(OsString::from).collect();
            let capture = PathsCapture::new();
            let status = PathsCommand::run(&args, &capture.output, &IndexMap::new(), &base, &base);
            assert_eq!(status, case.status, "{args:?}");
            assert!(capture.out.get().is_empty());
            assert_eq!(capture.err.get(), encoded(USAGE));
        }
    }

    #[test]
    fn unsafe_contributing_scalars_refuse_before_legacy_observation_and_explicit_ignores_home() {
        if std::env::var_os(CHILD).is_some() {
            // The child runs the production entry point over its real, deliberately malformed environment.
            let capture = PathsCapture::new();
            let status = PathsCommand::run_as_main(&strings(&["--json"]), &capture.output);
            let out = String::from_utf8(capture.out.get()).unwrap();
            let err = String::from_utf8(capture.err.get()).unwrap();
            println!(
                "{CHILD_RESULT}{}",
                serde_json::to_string(&(status, out, err)).unwrap()
            );
            return;
        }
        assert_eq!(UNSAFE_PATH_INPUT, PathTextError::NonUtf8Path.to_string());
        let (_dir, base) = fixture_base();
        symlink(base.join("missing-legacy"), base.join("data")).unwrap();
        let refused = String::from_utf8(encoded(&format!("paths: {UNSAFE_PATH_INPUT}"))).unwrap();
        let explicit = base.join("explicit");
        let values: Vec<_> = fixture!("unsafe-values.tsv")
            .split_terminator('\n')
            .map(|row| hex(row.split('\t').nth(1).unwrap()))
            .collect();
        assert_eq!(values.len(), 3);
        for bad in &values {
            if let Ok(bad) = std::str::from_utf8(bad) {
                let home = format!("/home/{bad}");
                let data = format!("/data/{bad}");
                for env in [
                    vec![("HOME", home.as_str())],
                    vec![("DATA_DIR", data.as_str()), ("HOME", text(&base))],
                ] {
                    let capture = PathsCapture::new();
                    assert_eq!(capture.run(&["--json"], &env, &base), 1);
                    assert_eq!(capture.err.get(), refused.as_bytes());
                    assert!(capture.out.get().is_empty());
                }
                let ignored = PathsCapture::new();
                let env = [("DATA_DIR", text(&explicit)), ("HOME", bad)];
                assert_eq!(ignored.run(&["--json"], &env, &base), 0);
                assert!(!PathWire::safe_path_text(&format!("/cwd/{bad}")));
            }
            // An invocation directory with the same bytes is refused too, whether or not they are UTF-8.
            let cwd = base.join(OsStr::from_bytes(&[b"cwd ".as_slice(), bad].concat()));
            let capture = PathsCapture::new();
            assert_eq!(
                capture.run(&["--json"], &[("DATA_DIR", "/explicit")], &cwd),
                1
            );
            assert_eq!(capture.err.get(), refused.as_bytes());
            // In the real process environment, bytes that are not UTF-8 reach the check as U+FFFD.
            let home = [b"/home/".as_slice(), bad].concat();
            let data = [b"/data/".as_slice(), bad].concat();
            let base_bytes = base.as_os_str().as_bytes();
            let explicit_bytes = explicit.as_os_str().as_bytes();
            assert_eq!(
                captured_child(&base, &[("HOME", &home)]),
                (1, String::new(), refused.clone())
            );
            assert_eq!(
                captured_child(&base, &[("DATA_DIR", &data), ("HOME", base_bytes)]),
                (1, String::new(), refused.clone())
            );
            let json = expected_response(&explicit, "data_dir_env", "explicit", &base);
            assert_eq!(
                captured_child(&base, &[("DATA_DIR", explicit_bytes), ("HOME", bad)]),
                (0, format!("{json}\n"), String::new())
            );
        }
        // The old pure resolver deliberately retains its released U+FFFD behavior.
        let config =
            ConfigLoader::from_env(&environment(&[("HOME", "/home/\u{fffd}")]), &base).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/home/\u{fffd}/.plainbase"));
        assert_eq!(entries(&base), vec![base.join("data")]);
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct InvalidPaths {
        absolute_cwd: Vec<BTreeMap<String, String>>,
        relative_cwd: Vec<BTreeMap<String, String>>,
    }

    #[test]
    fn new_boundary_translates_invalid_path_errors_safely_and_cwd_error_is_seam_only() {
        let (_dir, base) = fixture_base();
        let cases: InvalidPaths = serde_json::from_str(fixture!("invalid-paths.json")).unwrap();
        assert_eq!(cases.absolute_cwd.len(), 6);
        assert_eq!(cases.relative_cwd.len(), 5);
        let json = strings(&["--json"]);
        for env in cases.absolute_cwd {
            let invalid_data_dir = env.get("DATA_DIR").map(String::as_str) == Some("secret\0data");
            let env: IndexMap<_, _> = env.into_iter().collect();
            let capture = PathsCapture::new();
            assert_eq!(
                PathsCommand::run(&json, &capture.output, &env, &base, &base),
                1,
                "{env:?}"
            );
            assert!(capture.out.get().is_empty());
            let diagnostic = String::from_utf8(capture.err.get()).unwrap();
            assert!(diagnostic.starts_with("paths: "));
            assert!(!diagnostic.contains("secret"));
            assert!(!diagnostic.contains("Exception"));
            if invalid_data_dir {
                assert_eq!(
                    diagnostic,
                    "paths: DATA_DIR is not a valid path; set an explicit absolute DATA_DIR\n"
                );
            }
        }
        let relative = Path::new("relative");
        for env in cases.relative_cwd {
            let env: IndexMap<_, _> = env.into_iter().collect();
            let capture = PathsCapture::new();
            assert_eq!(
                PathsCommand::run(&json, &capture.output, &env, relative, relative),
                1,
                "{env:?}"
            );
            assert!(capture.out.get().is_empty());
            assert_eq!(
                String::from_utf8(capture.err.get()).unwrap(),
                "paths: invocation CWD must be an absolute path\n"
            );
        }
    }

    #[test]
    fn oversized_result_and_legacy_diagnostic_refuse_before_stdout_publication() {
        let (_dir, base) = fixture_base();
        let capture = PathsCapture::new();
        let data_dir = format!("/{}", "ü".repeat(20_000));
        assert_eq!(
            capture.run(&["--json"], &[("DATA_DIR", &data_dir)], &base),
            1
        );
        assert!(capture.out.get().is_empty());
        let fixed =
            encoded("paths: path result exceeds 65536 UTF-8 bytes; use shorter absolute paths");
        assert_eq!(capture.err.get(), fixed);
        fs::create_dir(base.join("data")).unwrap();
        File::create_new(base.join("data/plainbase.db")).unwrap();
        let legacy = PathsCapture::new();
        let home = format!("/{}", "ü".repeat(40_000));
        assert_eq!(legacy.run(&["--json"], &[("HOME", &home)], &base), 1);
        assert!(legacy.out.get().is_empty());
        assert_eq!(legacy.err.get(), fixed);
    }

    #[test]
    fn runtime_only_legacy_entries_and_proven_alias_succeed_but_both_populated_refuse() {
        let (_dir, base) = fixture_base();
        let old = base.join("data");
        fs::create_dir(&old).unwrap();
        let runtime: Vec<_> = fixture!("runtime-entries.txt")
            .split_terminator('\n')
            .collect();
        assert_eq!(runtime.len(), 5);
        for name in runtime {
            File::create_new(old.join(name)).unwrap();
        }
        let home = base.join("home");
        let env = [("HOME", text(&home))];
        assert_eq!(PathsCapture::new().run(&["--json"], &env, &base), 0);
        let data = home.join(".plainbase");
        fs::create_dir_all(&data).unwrap();
        // The operator file is named in the result but never read, so malformed text cannot refuse.
        fs::write(data.join("plainbase.toml"), "malformed = {").unwrap();
        File::create_new(old.join("custom.css")).unwrap();
        assert_eq!(PathsCapture::new().run(&["--json"], &env, &base), 1);
        let explicit = [("HOME", text(&home)), ("DATA_DIR", text(&data))];
        assert_eq!(PathsCapture::new().run(&["--json"], &explicit, &base), 0);
        fs::remove_dir_all(&old).unwrap();
        symlink(&data, &old).unwrap();
        assert_eq!(PathsCapture::new().run(&["--json"], &env, &base), 0);
        fs::remove_file(&old).unwrap();
        symlink(base.join("dangling"), &old).unwrap();
        assert_eq!(PathsCapture::new().run(&["--json"], &env, &base), 1);
    }

    #[test]
    fn permission_denied_inspection_refuses_at_command_boundary_when_permissions_apply() {
        let (_dir, base) = fixture_base();
        let old = base.join("data");
        fs::create_dir(&old).unwrap();
        File::create_new(old.join("plainbase.db")).unwrap();
        let _restore = RestoreMode(old.clone(), fs::metadata(&old).unwrap().permissions());
        fs::set_permissions(&old, fs::Permissions::from_mode(0o000)).unwrap();
        // An elevated user, or a filesystem without permissions, can still inspect the entry.
        if fs::symlink_metadata(old.join("plainbase.db")).is_ok() {
            return;
        }
        let capture = PathsCapture::new();
        let home = base.join("home");
        assert_eq!(capture.run(&["--json"], &[("HOME", text(&home))], &base), 1);
        let diagnostic = String::from_utf8(capture.err.get()).unwrap();
        assert!(diagnostic.starts_with("paths: Cannot inspect legacy"));
        assert!(capture.out.get().is_empty());
        assert!(!home.exists());
    }

    #[test]
    fn broken_stdout_stderr_or_both_return_one_with_no_result_retry_or_recursive_diagnostic() {
        let (_dir, base) = fixture_base();
        let empty = IndexMap::new();
        for (bad_out, bad_err) in [(true, false), (false, true), (true, true)] {
            let out = CountingStream::new(bad_out);
            let err = CountingStream::new(bad_err);
            let output = StreamPathsByteOutput::new(out.stream(), err.stream());
            let args = if bad_out {
                strings(&["--help"])
            } else {
                Vec::new()
            };
            assert_eq!(PathsCommand::run(&args, &output, &empty, &base, &base), 1);
            assert_eq!(out.writes(), usize::from(bad_out));
            assert_eq!(err.writes(), 1);
            if !bad_err {
                // One write call carried the whole frame.
                assert_eq!(err.bytes(), encoded("paths: output failed"));
            }
        }
        let json = strings(&["--json"]);
        let out = CountingStream::new(true);
        let err = CountingStream::new(false);
        let output = StreamPathsByteOutput::new(out.stream(), err.stream());
        let home = environment(&[("HOME", text(&base))]);
        assert_eq!(PathsCommand::run(&json, &output, &home, &base, &base), 1);
        assert_eq!(out.writes(), 1);
        assert_eq!(err.writes(), 1);
        let broken = CountingStream::new(true);
        let output = StreamPathsByteOutput::new(out.stream(), broken.stream());
        assert_eq!(PathsCommand::run(&json, &output, &empty, &base, &base), 1);
        assert_eq!(broken.writes(), 1);
    }

    #[test]
    fn blank_selection_and_real_legacy_path_refusal_have_invalid_paths_and_null_datadir() {
        let (_dir, base) = fixture_base();
        let home = base.join("home");
        fs::create_dir(&home).unwrap();
        let legacy = base.join("data");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("plainbase.db"), "already present").unwrap();
        let home_env = environment(&[("HOME", text(&home))]);
        let refusal = ConfigLoader::observe_state_paths(&home_env, &base, &base).unwrap_err();
        assert!(matches!(refusal, ConfigLoadError::LegacyState(_)));
        let cases = [
            (
                environment(&[("DATA_DIR", " ")]),
                "paths: DATA_DIR must be nonblank; set an explicit absolute DATA_DIR\n".to_owned(),
            ),
            (home_env, format!("paths: {refusal}\n")),
        ];
        for (env, expected) in cases {
            let capture = PathsCapture::new();
            let json = strings(&["--json"]);
            assert_eq!(
                PathsCommand::run(&json, &capture.output, &env, &base, &base),
                1
            );
            assert!(capture.out.get().is_empty());
            assert_eq!(String::from_utf8(capture.err.get()).unwrap(), expected);
        }
    }

    #[test]
    fn paths_json_succeeds_without_state_changes_over_the_ordinary_sidecar_states() {
        let states: Vec<Vec<_>> = fixture!("sidecar-states.tsv")
            .split_terminator('\n')
            .map(|row| row.split('\t').collect())
            .collect();
        assert_eq!(states.len(), 5);
        for row in states {
            let [kind, file, content] = row[..] else {
                panic!("malformed sidecar state {row:?}");
            };
            let (_dir, base) = fixture_base();
            let state = base.join("home/.plainbase");
            let content_dir = base.join("content");
            fs::create_dir_all(&state).unwrap();
            fs::create_dir(&content_dir).unwrap();
            match content.split_once(':') {
                Some(("text", value)) => fs::write(state.join(file), value).unwrap(),
                Some(("sql", sql)) => rusqlite::Connection::open(state.join(file))
                    .unwrap()
                    .execute_batch(sql)
                    .unwrap(),
                _ => {
                    assert_eq!(content, "empty");
                    File::create_new(state.join(file)).unwrap();
                }
            }
            for marker in [Marker::DataDir, Marker::Roots] {
                File::create_new(state.join(marker.file_name())).unwrap();
            }
            let env = environment(&[
                ("DATA_DIR", text(&state)),
                ("CONTENT_DIR", text(&content_dir)),
                ("PLAINBASE_AUTH_MODE", "builtin"),
                ("PLAINBASE_GIT_ENABLED", "false"),
            ]);
            let before = regular_files(&state);
            let capture = PathsCapture::new();
            let json = strings(&["--json"]);
            let status = PathsCommand::run(&json, &capture.output, &env, &base, &base);
            assert_eq!(status, 0, "{kind}");
            assert_eq!(regular_files(&state), before, "{kind}");
        }
    }
}
