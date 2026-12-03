//! Process-level CLI contracts: `paths`, help, usage, version and argument acceptance.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::os::unix::ffi::OsStrExt;
use std::panic::{catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use plainbase_config::PlainbaseConfig;
use plainbase_domain::compat::decode_to_string;
use plainbase_fs::{DataDirLock, Marker};
use serde::Deserialize;
use serde_json::Value;

#[path = "support/process_logging_native.rs"]
mod process_logging_native;

const USAGE: &[u8] = b"Usage: plainbase paths <--json|--help>\n";
const SMOKE_USAGE: &[u8] = b"Usage: plainbase s3-smoke\n";
const WORKER_TIMEOUT: Duration = Duration::from_secs(5);
const CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/paths-cli/cases.json"
));

#[derive(Debug, Deserialize)]
struct Cases {
    argument_errors: Vec<Vec<String>>,
    input_errors: Vec<InputError>,
    malformed_configs: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct InputError {
    env: BTreeMap<String, String>,
    stderr: String,
}

#[test]
fn paths_observes_one_home_from_two_actual_invocation_directories_without_creating_state() {
    let (_fixture, base) = paths_fixture();
    let home = base.join("missing home ü");
    for name in ["first", "second"] {
        let cwd = base.join(name);
        fs::create_dir(&cwd).unwrap();
        let result = paths_child(&cwd, &["paths", "--json"], [("HOME", path_text(&home))]);
        assert_success(&result);
        assert_eq!(
            result.stdout.iter().filter(|&&byte| byte == b'\n').count(),
            1
        );
        assert!(result.stdout.ends_with(b"\n"));
        let json = path_result(&result);
        let keys: BTreeSet<_> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from([
                "schemaVersion",
                "kind",
                "context",
                "configFiles",
                "configuration",
                "localAttachProtocol"
            ])
        );
        let context = &json["context"];
        assert_eq!(context["dataDir"], path_text(&home.join(".plainbase")));
        assert_eq!(context["invocationCwd"], path_text(&cwd));
        assert_eq!(context["source"], "home_env");
        assert_eq!(context["pathMode"], "implicit_home");
        assert!(!home.try_exists().unwrap());
        assert_eq!(fs::read_dir(cwd).unwrap().count(), 0);
    }
}

#[test]
fn unknown_command_usage_includes_the_new_public_paths_command() {
    let (_fixture, base) = paths_fixture();
    let result = paths_child(&base, &["unknown"], []);
    assert_refusal(
        &result,
        2,
        b"Unknown command: unknown (expected: serve | adopt | reindex | admin | root | paths)\n",
    );
}

#[test]
fn main_argv_acceptance_matches_fixture() {
    #[derive(Deserialize)]
    struct ArgvCase {
        argv: Vec<String>,
        status: i32,
    }

    let cases: Vec<ArgvCase> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/main/arguments.json"
    )))
    .unwrap();
    assert_eq!(cases.len(), 8);
    let (_fixture, base) = paths_fixture();
    let mut mismatches = Vec::new();
    for case in cases {
        let result = paths_child(&base, &case.argv, []);
        if case.status == 0 {
            if result.status.code() != Some(0)
                || result.stdout.is_empty()
                || !result.stderr.is_empty()
            {
                mismatches.push((
                    case.argv,
                    result.status.code(),
                    decode_to_string(&result.stderr),
                ));
            }
            continue;
        }
        let diagnostic = format!(
            "Unknown command: {} (expected: serve | adopt | reindex | admin | root | paths)\n",
            case.argv[0]
        );
        assert_refusal(&result, case.status, diagnostic.as_bytes());
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn version_reports_the_health_version_before_events_config_and_state_lock() {
    let (_fixture, base) = paths_fixture();
    let state = base.join("state");
    let held = DataDirLock::try_acquire(&state, Marker::DataDir)
        .unwrap()
        .unwrap();
    fs::write(state.join("plainbase.toml"), "malformed = {").unwrap();
    let env = [
        ("DATA_DIR", path_text(&state)),
        ("PLAINBASE_COMMAND_EVENTS", "invalid"),
    ];
    let expected = format!("plainbase {}\n", PlainbaseConfig::VERSION);
    let results = ["--version", "-V"].map(|arg| (arg, paths_child(&base, &[arg], env)));
    for (arg, result) in results {
        assert_eq!(result.status.code(), Some(0), "{arg}: {:?}", result.stderr);
        assert_eq!(result.stdout, expected.as_bytes(), "{arg}");
        assert!(result.stderr.is_empty(), "{arg}");
    }
    assert_eq!(fs::read_dir(&state).unwrap().count(), 2);
    held.release().unwrap();
}

#[test]
fn top_level_help_aliases_share_public_usage_without_state() {
    let (_fixture, base) = paths_fixture();
    let state = base.join("state");
    fs::write(&state, b"not a directory").unwrap();
    let env = [
        ("DATA_DIR", path_text(&state)),
        ("PLAINBASE_COMMAND_EVENTS", "invalid"),
    ];
    let results = ["--help", "-h", "help"].map(|arg| paths_child(&base, &[arg], env));
    for result in &results {
        assert_success(result);
        assert_eq!(result.stdout, results[0].stdout);
    }
    assert_eq!(fs::read(&state).unwrap(), b"not a directory");
    let help = std::str::from_utf8(&results[0].stdout).unwrap();
    assert!(help.contains("Usage: plainbase [COMMAND]"));
    for name in ["serve", "adopt", "reindex", "admin", "root", "paths"] {
        assert!(
            help.lines().any(|line| {
                line.trim_start()
                    .strip_prefix(name)
                    .is_some_and(|description| {
                        description.starts_with(' ') && description.trim().ends_with('.')
                    })
            }),
            "{name}: {help}",
        );
    }
    for option in ["--version", "--help"] {
        assert!(help.contains(option), "{option}: {help}");
    }
    for private in ["desktop-serve", "s3-smoke"] {
        assert!(!help.contains(private), "{private}: {help}");
    }
}

#[test]
fn public_subcommands_and_groups_print_scoped_help() {
    let (_fixture, base) = paths_fixture();
    let state = base.join("state");
    fs::write(&state, b"not a directory").unwrap();
    let env = [
        ("DATA_DIR", path_text(&state)),
        ("PLAINBASE_COMMAND_EVENTS", "invalid"),
    ];
    let mut mismatches = Vec::new();
    for command in [
        &["serve"][..],
        &["adopt"],
        &["reindex"],
        &["paths"],
        &["admin"],
        &["admin", "mint-token"],
        &["admin", "revoke-token"],
        &["admin", "list-tokens"],
        &["admin", "grant-role"],
        &["admin", "force-retire"],
        &["admin", "setup-token"],
        &["root"],
        &["root", "add"],
        &["root", "remove"],
        &["root", "list"],
    ] {
        let usage = format!("Usage: plainbase {}", command.join(" "));
        let mut variants = vec![[command, &["-h"]].concat(), [command, &["--help"]].concat()];
        if let [group @ ("admin" | "root"), leaf] = command {
            variants.push(vec![group, "help", leaf]);
        } else if matches!(command, ["admin" | "root"]) {
            variants.push([command, &["help"]].concat());
        }
        for args in variants {
            let result = paths_child(&base, &args, env);
            let stdout = decode_to_string(&result.stdout);
            if result.status.code() != Some(0)
                || !result.stderr.is_empty()
                || !stdout.contains(&usage)
                || !stdout.contains("-h")
                || !stdout.contains("--help")
                || stdout.contains("--version")
                || stdout.contains('—')
            {
                mismatches.push((
                    args,
                    result.status.code(),
                    stdout,
                    decode_to_string(&result.stderr),
                ));
            }
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    assert_eq!(fs::read(&state).unwrap(), b"not a directory");
}

#[test]
fn bad_subcommand_flags_keep_status_two_and_existing_usage() {
    let (_fixture, base) = paths_fixture();
    let state = base.join("state");
    let env = [("DATA_DIR", path_text(&state))];
    assert_refusal(
        &paths_child(&base, &["reindex", "--bogus"], env),
        2,
        b"usage: plainbase reindex\n",
    );
    for args in [["paths", "--bogus"], ["paths", "--version"]] {
        assert_refusal(&paths_child(&base, &args, env), 2, USAGE);
    }
}

#[test]
fn unknown_command_exits_one_when_stderr_write_fails() {
    let (_fixture, base) = paths_fixture();
    let (reader, stderr) = io::pipe().unwrap();
    drop(reader);
    for stderr in [
        Stdio::from(fs::File::open("/dev/null").unwrap()), // EBADF
        Stdio::from(stderr),                               // EPIPE
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_plainbase"))
            .arg("unknown")
            .current_dir(&base)
            .env_clear()
            .stderr(stderr)
            .output()
            .unwrap();
        assert_refusal(&output, 1, b"");
    }
}

#[test]
fn paths_exits_one_when_its_byte_stream_write_fails() {
    let (_fixture, base) = paths_fixture();
    let output = Command::new(env!("CARGO_BIN_EXE_plainbase"))
        .arg("paths")
        .current_dir(&base)
        .env_clear()
        .stderr(fs::File::open("/dev/null").unwrap())
        .output()
        .unwrap();
    assert_refusal(&output, 1, b"");

    let output = Command::new(env!("CARGO_BIN_EXE_plainbase"))
        .args(["paths", "--help"])
        .current_dir(&base)
        .env_clear()
        .stdout(fs::File::open("/dev/null").unwrap())
        .output()
        .unwrap();
    assert_refusal(&output, 1, b"paths: output failed\n");
}

#[test]
fn invalid_command_event_mode_precedes_ordinary_dispatch() {
    let (_fixture, base) = paths_fixture();
    for args in [["unknown", "--help"], ["s3-smoke", "--help"]] {
        let result = paths_child(&base, &args, [("PLAINBASE_COMMAND_EVENTS", "invalid")]);
        assert_refusal(
            &result,
            1,
            b"PLAINBASE_COMMAND_EVENTS must be plain or json\n",
        );
    }
}

#[test]
fn command_tails_refuse_bare_marker_and_non_utf8_argv() {
    let (_fixture, base) = paths_fixture();
    for (name, diagnostic) in [("paths", USAGE), ("s3-smoke", SMOKE_USAGE)] {
        for token in [OsStr::new("--"), OsStr::from_bytes(b"\xff")] {
            let args = [OsString::from(name), token.to_os_string()];
            assert_refusal(&paths_child(&base, &args, []), 2, diagnostic);
        }
    }
}

#[test]
fn smoke_construction_error_exits_one_and_prints_once_with_logging_off() {
    let (_fixture, base) = paths_fixture();
    let mut env: BTreeMap<String, String> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/s3-smoke/config.json"
    )))
    .unwrap();
    assert_eq!(env.len(), 5);
    env.insert(
        "PLAINBASE_SMOKE_ENDPOINT".into(),
        "https://127.0.0.1:99999".into(),
    );
    for level in ["OFF", "INFO"] {
        env.insert("PLAINBASE_LOG_LEVEL".into(), level.into());
        let result = paths_child(
            &base,
            &["s3-smoke"],
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        );
        assert_eq!(result.status.code(), Some(1));
        let stdout = std::str::from_utf8(&result.stdout).unwrap();
        let lines: Vec<_> = stdout.lines().collect();
        assert_eq!(lines.len(), 2, "{stdout}");
        assert_eq!(
            lines[0],
            "s3-smoke: endpoint=https://127.0.0.1:99999 bucket=scratch region=auto"
        );
        assert!(lines[1].starts_with("s3-smoke: addressing=path_style prefix=smoke-"));
        let stderr = std::str::from_utf8(&result.stderr).unwrap();
        assert!(stderr.starts_with("s3-smoke failed: "), "{level}: {stderr}");
        assert_eq!(
            stderr
                .matches("Port must be between 0 and 65535, or 0 if not set. Provided: 99999")
                .count(),
            1,
            "{level}: {stderr}"
        );
        assert_eq!(stderr.lines().count(), 1, "{level}: {stderr}");
    }
}

#[test]
fn paths_json_writes_only_its_frame_to_stdout() {
    let (_fixture, base) = paths_fixture();
    let home = base.join("missing home");
    let data = home.join(".plainbase");
    let expected = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/paths_command/response.json"
    ))
    .replace("$SOURCE", "home_env")
    .replace("$MODE", "implicit_home")
    .replace("$CWD", &json_path(&base))
    .replace("$DATA", &json_path(&data));
    for format in ["plain", "json"] {
        let result = paths_child(
            &base,
            &["paths", "--json"],
            [
                ("HOME", path_text(&home)),
                ("PLAINBASE_LOG_LEVEL", "TRACE"),
                ("PLAINBASE_LOG_FORMAT", format),
                ("PLAINBASE_COMMAND_EVENTS", "json"),
            ],
        );
        assert_success(&result);
        assert_eq!(result.stdout, expected.as_bytes(), "{format}");
    }
    assert_eq!(fs::read_dir(base).unwrap().count(), 0);
}

#[test]
fn signal_intake_failure_exits_one_before_touching_state() {
    let (_fixture, base) = paths_fixture();
    let state = base.join("state");
    fs::create_dir(base.join("content")).unwrap();
    let notes = base.join("notes");
    fs::create_dir(&notes).unwrap();
    let args = [
        "root",
        "add",
        "notes",
        path_text(&notes),
        "--history",
        "off",
    ];
    let env = [("DATA_DIR", path_text(&state))];

    // With stdin, stdout and stderr open there is one descriptor left, too few for the signal socket pair.
    let mut fault = Command::new("/bin/sh");
    fault
        .args([
            "-c",
            "set -e\nulimit -Sn 4\nexec \"$@\"",
            "signal-intake-probe",
        ])
        .arg(env!("CARGO_BIN_EXE_plainbase"))
        .args(args)
        .current_dir(&base)
        .env_clear()
        .envs(env);
    let result = run_child(&mut fault, Duration::from_secs(5));
    let error = io::Error::from_raw_os_error(libc::EMFILE);
    let stderr = format!("root: cannot install signal handlers: {error}\n");
    assert_refusal(&result, 1, stderr.as_bytes());
    assert!(!state.try_exists().unwrap());
    assert_eq!(fs::read_dir(&notes).unwrap().count(), 0);

    let control = paths_child(&base, &args, env);
    assert_success(&control);
    assert!(state.join("roots.toml").is_file());
}

#[test]
fn forced_ascii_process_streams_preserve_unicode_bytes_with_utf8_invocation_input() {
    let (_fixture, base) = paths_fixture();
    let home = base.join("home ü 🌲");
    let args = ["paths", "--json"];
    let env = [("HOME", path_text(&home))];
    let invalid_mode = [env[0], ("PLAINBASE_COMMAND_EVENTS", "invalid")];
    let result = paths_child(&base, &args, invalid_mode);
    assert_success(&result);
    let ordinary = paths_child(&base, &args, env);
    assert_eq!(result.stdout, ordinary.stdout);
    assert_eq!(
        path_result(&result)["context"]["dataDir"],
        path_text(&home.join(".plainbase"))
    );

    fs::create_dir(base.join("data")).unwrap();
    fs::File::create(base.join("data/custom.css")).unwrap();
    let refusal = paths_child(&base, &args, invalid_mode);
    let normal_refusal = paths_child(&base, &args, env);
    assert_refusal(&refusal, 1, &normal_refusal.stderr);
    assert!(
        std::str::from_utf8(&refusal.stderr)
            .unwrap()
            .contains(path_text(&home))
    );
    assert!(!home.try_exists().unwrap());
}

#[test]
fn paths_cli_argument_and_contributing_input_failures_keep_streams_separate() {
    let (_fixture, base) = paths_fixture();
    let cases: Cases = serde_json::from_str(CASES).unwrap();
    assert_eq!(cases.argument_errors.len(), 5);
    for tail in &cases.argument_errors {
        let args: Vec<_> = std::iter::once("paths")
            .chain(tail.iter().map(String::as_str))
            .collect();
        let result = paths_child(&base, &args, []);
        assert_refusal(&result, 2, USAGE);
    }
    let help = paths_child(&base, &["paths", "--help"], []);
    assert_success(&help);
    assert!(
        decode_to_string(&help.stdout)
            .contains("Print the selected state and configuration paths.")
    );
    let short_help = paths_child(&base, &["paths", "-h"], []);
    assert_success(&short_help);
    assert_eq!(short_help.stdout, help.stdout);

    assert_eq!(cases.input_errors.len(), 5);
    for case in &cases.input_errors {
        let env = case
            .env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()));
        let result = paths_child(&base, &["paths", "--json"], env);
        assert_refusal(&result, 1, case.stderr.as_bytes());
    }
    let explicit = paths_child(
        &base,
        &["paths", "--json"],
        [("DATA_DIR", "relative ü"), ("HOME", "invalid")],
    );
    assert_eq!(explicit.status.code(), Some(0));
    assert_eq!(
        path_result(&explicit)["context"]["dataDir"],
        path_text(&base.join("relative ü"))
    );
    assert_eq!(fs::read_dir(base).unwrap().count(), 0);
}

#[test]
fn malformed_secret_bearing_files_and_file_or_url_includes_are_never_parsed_or_changed() {
    let (_fixture, base) = paths_fixture();
    let home = base.join("home");
    let data = home.join(".plainbase");
    fs::create_dir_all(&data).unwrap();
    let config = data.join("plainbase.toml");
    let roots = data.join("roots.toml");
    let backup = data.join("roots.conf.bak");
    let included = base.join("included.conf");
    fs::write(&roots, "roots { secret-roots =").unwrap();
    fs::write(&backup, "secret-backup").unwrap();
    fs::write(&included, "secret-file-include {").unwrap();
    let env = [
        ("HOME", path_text(&home)),
        ("SECRET_TOKEN", "secret-env-sentinel"),
        ("PLAINBASE_AUTH_MODE", "invalid"),
    ];

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind include request observer");
    let address = listener.local_addr().unwrap().to_string();
    listener.set_nonblocking(true).unwrap();
    let (stop, stopped) = mpsc::channel();
    let (accepted, observer) = spawn_worker(move || observe_include_request(listener, stopped));
    let fixture_result = catch_unwind(|| {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        assert_eq!(cases.malformed_configs.len(), 3);
        for text in cases.malformed_configs {
            fs::write(
                &config,
                text.replace("{included}", path_text(&included))
                    .replace("{address}", &address),
            )
            .unwrap();
            let before = tree_entries(&base);
            let files =
                [&config, &roots, &backup, &included].map(|path| (path, fs::read(path).unwrap()));
            let result = paths_child(&base, &["paths", "--json"], env);
            assert_success(&result);
            assert!(
                !std::str::from_utf8(&result.stdout)
                    .unwrap()
                    .contains("secret-")
            );
            assert_eq!(path_result(&result)["configuration"], "not_checked");
            for (path, bytes) in files {
                assert_eq!(fs::read(path).unwrap(), bytes, "{}", path.display());
            }
            assert_eq!(tree_entries(&base), before);
        }
    });
    drop(stop);
    let requests = accepted.recv_timeout(WORKER_TIMEOUT);
    let termination = await_workers([observer]);
    if let Err(payload) = fixture_result {
        resume_unwind(payload);
    }
    termination.unwrap_or_else(|failure| panic!("include request observer {failure}"));
    assert_eq!(
        requests
            .expect("include request observer did not report a result")
            .unwrap(),
        0
    );
}

fn paths_fixture() -> (tempfile::TempDir, PathBuf) {
    let fixture = tempfile::Builder::new()
        .prefix("pb-paths-cli")
        .tempdir()
        .unwrap();
    let base = fixture.path().canonicalize().unwrap();
    (fixture, base)
}

fn paths_child<'a>(
    cwd: &Path,
    args: &[impl AsRef<OsStr>],
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plainbase"));
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .env("LANG", "C.UTF-8")
        .env("LC_ALL", "C.UTF-8");
    run_child(&mut command, Duration::from_secs(20))
}

fn run_child(command: &mut Command, deadline: Duration) -> Output {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (stdout, stdout_reader) = capture(child.stdout.take().unwrap());
    let (stderr, stderr_reader) = capture(child.stderr.take().unwrap());
    let status = wait_for_exit(&mut child, deadline);
    if !matches!(status, Ok(Some(_))) {
        let _ = child.kill();
        assert!(
            wait_for_exit(&mut child, Duration::from_secs(5))
                .unwrap()
                .is_some(),
            "owned CLI child did not terminate"
        );
    }
    let captured = stdout
        .recv_timeout(WORKER_TIMEOUT)
        .and_then(|out| stderr.recv_timeout(WORKER_TIMEOUT).map(|err| [out, err]));
    await_workers([stdout_reader, stderr_reader])
        .unwrap_or_else(|failure| panic!("CLI stream reader {failure}"));
    let [out, err] = captured
        .expect("CLI stream reader did not report a result")
        .map(|bytes| {
            let bytes = bytes.expect("CLI stream reader failed");
            assert!(bytes.len() <= 65_536, "CLI child exceeded capture bound");
            bytes
        });
    let status = status.unwrap().unwrap_or_else(|| {
        panic!("owned CLI child exceeded {deadline:?}: stdout={out:?}, stderr={err:?}");
    });
    Output {
        status,
        stdout: out,
        stderr: err,
    }
}

fn spawn_worker<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> (mpsc::Receiver<T>, thread::JoinHandle<()>) {
    let (complete, capture) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let _ = complete.send(work());
    });
    (capture, worker)
}

fn capture(
    stream: impl Read + Send + 'static,
) -> (mpsc::Receiver<io::Result<Vec<u8>>>, thread::JoinHandle<()>) {
    spawn_worker(move || {
        let mut bytes = Vec::new();
        stream.take(65_537).read_to_end(&mut bytes).map(|_| bytes)
    })
}

fn await_workers(
    workers: impl IntoIterator<Item = thread::JoinHandle<()>>,
) -> Result<(), &'static str> {
    let deadline = Instant::now() + WORKER_TIMEOUT;
    for worker in workers {
        while !worker.is_finished() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("did not terminate");
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        worker.join().map_err(|_| "panicked")?;
        if Instant::now() > deadline {
            return Err("did not terminate");
        }
    }
    Ok(())
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn observe_include_request(
    listener: TcpListener,
    stopped: mpsc::Receiver<()>,
) -> io::Result<usize> {
    loop {
        let stopping = !matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty));
        // Check for a queued connection once more after the final child exits.
        match listener.accept() {
            Ok((mut socket, _)) => {
                socket.set_nonblocking(true)?;
                let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                return Ok(1);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if stopping {
                    return Ok(0);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error),
        }
    }
}

fn tree_entries(path: &Path) -> BTreeSet<PathBuf> {
    let mut entries = BTreeSet::from([path.to_path_buf()]);
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            entries.extend(tree_entries(&entry.path()));
        } else {
            entries.insert(entry.path());
        }
    }
    entries
}

fn assert_success(result: &Output) {
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        decode_to_string(&result.stderr)
    );
    assert!(result.stderr.is_empty(), "{:?}", result.stderr);
}

fn assert_refusal(result: &Output, status: i32, stderr: &[u8]) {
    assert_eq!(
        result.status.code(),
        Some(status),
        "{}",
        decode_to_string(&result.stderr)
    );
    assert!(result.stdout.is_empty(), "{:?}", result.stdout);
    assert_eq!(result.stderr, stderr);
}

fn path_result(result: &Output) -> Value {
    serde_json::from_slice(&result.stdout).unwrap()
}

fn path_text(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn json_path(path: &Path) -> String {
    let literal = serde_json::to_string(path_text(path)).unwrap();
    literal[1..literal.len() - 1].to_owned()
}
