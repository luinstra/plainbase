//! Port of `server/src/test/kotlin/com/plainbase/ServerBootCliContractTest.kt`.
//! Supervises the real CLI so each child uses the shipped process boundary.

use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::Request;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use indexmap::IndexMap;
use plainbase_domain::compat;
use plainbase_fs::{DataDirLock, Marker, close_file};
use plainbase_git::{GitExecutor, GitResult};
use plainbase_lifecycle::LifecycleFailure;
use plainbase_objectstore::SigV4Signer;
use plainbase_store::search::SearchDb;
use rusqlite::{Connection, OpenFlags};
use tempfile::TempDir;
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};

const BINARY: &str = env!("CARGO_BIN_EXE_plainbase");
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_boot_cli_contract/index.md"
));
const V17_SQL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_boot_cli_contract/v17.sql"
));
const MIRROR_SENTINEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_boot_cli_contract/mirror-sentinel.md"
));
const BOOT: Duration = Duration::from_secs(30);
const PROCESS: Duration = Duration::from_secs(30);
const SHUTDOWN: Duration = Duration::from_secs(15);
const STREAM: Duration = Duration::from_secs(5);
const STREAM_CLOSE_JOIN: Duration = Duration::from_millis(500);
const CLEANUP: Duration = Duration::from_secs(10);
const FORCE_KILL_REAP: Duration = Duration::from_secs(2);
const SUITE: Duration = Duration::from_secs(460);
const HTTP_TIMEOUT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(100);
const REAP_POLL: Duration = Duration::from_millis(25);
pub const SIGTERM_EXIT_STATUS: i32 = 143;

const OBJECT_ENV: &[(&str, &str)] = &[
    ("PLAINBASE_S3_ENDPOINT", "https://127.0.0.1:1"),
    ("PLAINBASE_S3_BUCKET", "docs"),
    ("PLAINBASE_S3_ACCESS_KEY_ID", "key"),
    ("PLAINBASE_S3_SECRET_ACCESS_KEY", "secret"),
];

#[test]
fn invalid_local_config() -> TestResult<()> {
    Suite::run_case("invalidLocalConfig", |suite| {
        Fixture::with(
            "invalid-local",
            suite,
            FixtureOptions::default(),
            |fixture| {
                let result = fixture.run(
                    "invalidLocalConfig",
                    BootOptions {
                        port: Some("80x0"),
                        ..BootOptions::default()
                    },
                )?;
                assert_eq!(result.exit_code, 1);
                let stderr = result.stderr_text();
                assert!(
                    stderr.contains("serve: PLAINBASE_PORT must be an integer, got '80x0'"),
                    "{stderr}"
                );
                Ok(())
            },
        )
    })
}

#[test]
fn missing_primary_root() -> TestResult<()> {
    Suite::run_case("missingPrimaryRoot", |suite| {
        Fixture::with(
            "missing-primary",
            suite,
            FixtureOptions {
                missing_content: true,
                ..FixtureOptions::default()
            },
            |fixture| {
                let result = fixture.run_healthy("missingPrimaryRoot", "off")?;
                let warning = format!(
                    "root 'docs' is not available at {}: it will serve 503 until the path is \
                     restored and the server restarted (its pages, aliases and checkpoints are left untouched)",
                    fixture.content.display()
                );
                assert_eq!(result.health_status, 200);
                let body = &result.health_body;
                for expected in [
                    r#""status":"ok""#,
                    r#""root":"docs""#,
                    r#""available":false"#,
                    r#""reason":"missing_at_boot""#,
                ] {
                    assert!(body.contains(expected), "{body}");
                }
                let stderr = result.stderr_text();
                assert!(stderr.contains(&warning), "{stderr}");
                assert_eq!(result.signal_exit_code, 0);
                assert_eq!(result.exit_code, SIGTERM_EXIT_STATUS);
                Ok(())
            },
        )
    })
}

#[test]
fn invalid_git_repository() -> TestResult<()> {
    Suite::run_case("invalidGitRepository", |suite| {
        Fixture::with(
            "invalid-git",
            suite,
            FixtureOptions {
                git_repository: true,
                ..FixtureOptions::default()
            },
            |fixture| {
                let git = GitExecutor::new(&fixture.content, &fixture.home);
                let version = git.version_probe();
                assert!(version.ok(), "{version:?}");
                let banner = version.stdout_text();
                const PREFIX: &str = "git version ";
                let (major, minor) = banner
                    .match_indices(PREFIX)
                    .find_map(|(start, _)| {
                        let tail = &banner[start + PREFIX.len()..];
                        let major_len = tail.bytes().take_while(u8::is_ascii_digit).count();
                        let after_dot = tail[major_len..].strip_prefix('.')?;
                        let minor_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
                        (major_len > 0 && minor_len > 0)
                            .then(|| (&tail[..major_len], &after_dot[..minor_len]))
                    })
                    .ok_or_else(|| {
                        io::Error::other(format!("unrecognized Git version: {banner}"))
                    })?;
                let major = major.parse::<i32>().map_err(Failure::error)?;
                let minor = minor.parse::<i32>().map_err(Failure::error)?;
                assert!(major > 2 || (major == 2 && minor >= 31), "{banner}");
                assert!(banner.contains("git version"), "{banner}");

                let access = git.run(&["rev-parse", "--is-inside-work-tree"], &[], None, None);
                suite.write_git_preflight_evidence(&version, &access)?;
                assert!(!access.ok(), "{access:?}");
                assert_eq!(access.exit_code, 128, "{access:?}");
                assert!(!compat::is_blank(&access.stderr), "{access:?}");
                assert_eq!(compat::trim(&access.stdout_text()), "");

                let result = fixture.run(
                    "invalidGitRepository",
                    BootOptions {
                        git_enabled: true,
                        ..BootOptions::default()
                    },
                )?;
                assert_eq!(result.exit_code, 1);
                let stderr = result.stderr_text();
                let inaccessible = format!(
                    "serve: Git mode is on but the repository at {} is not accessible",
                    fixture.content.display()
                );
                assert!(stderr.contains(&inaccessible), "{stderr}");
                assert!(
                    stderr.contains("set PLAINBASE_GIT_ENABLED=false to run without history"),
                    "{stderr}"
                );
                Ok(())
            },
        )
    })
}

#[test]
fn invalid_object_endpoint_remains_pre_lock() -> TestResult<()> {
    Suite::run_case("invalidObjectEndpointRemainsPreLock", |suite| {
        Fixture::with(
            "invalid-object-endpoint",
            suite,
            FixtureOptions::default(),
            |fixture| {
                let mut environment = OBJECT_ENV.to_vec();
                environment[0].1 = "not-an-http-url";
                let result = fixture.run_holding_data_dir_lock(
                    "invalidObjectEndpointRemainsPreLock",
                    BootOptions {
                        storage_backend: "object",
                        extra_environment: &environment,
                        ..BootOptions::default()
                    },
                )?;
                assert_eq!(result.exit_code, 1);
                let stderr = result.stderr_text();
                assert!(
                    stderr
                        .contains("serve: storage.object.endpoint is not an absolute http(s) URL"),
                    "{stderr}"
                );
                assert!(
                    !stderr.contains("another Plainbase process is holding"),
                    "{stderr}"
                );
                Ok(())
            },
        )
    })
}

#[test]
fn missing_object_credentials_remain_pre_lock() -> TestResult<()> {
    Suite::run_case("missingObjectCredentialsRemainPreLock", |suite| {
        Fixture::with(
            "missing-object-credentials",
            suite,
            FixtureOptions::default(),
            |fixture| {
                let result = fixture.run_holding_data_dir_lock(
                    "missingObjectCredentialsRemainPreLock",
                    BootOptions {
                        storage_backend: "object",
                        extra_environment: &OBJECT_ENV[..2],
                        ..BootOptions::default()
                    },
                )?;
                assert_eq!(result.exit_code, 1);
                let stderr = result.stderr_text();
                assert!(
                    stderr.contains(
                        "serve: PLAINBASE_S3_ACCESS_KEY_ID and PLAINBASE_S3_SECRET_ACCESS_KEY are required"
                    ),
                    "{stderr}"
                );
                assert!(
                    !stderr.contains("another Plainbase process is holding"),
                    "{stderr}"
                );
                Ok(())
            },
        )
    })
}

#[test]
fn held_data_lock() -> TestResult<()> {
    Suite::run_case("heldDataLock", |suite| {
        Fixture::with(
            "held-data-lock",
            suite,
            FixtureOptions::default(),
            |fixture| {
                seed_cli_v17_database(&fixture.data.join("plainbase.db"))?;
                seed_cli_search_database(&fixture.data.join("search.db"))?;
                let mirror = fixture.data.join("mirror");
                fs::create_dir_all(&mirror)?;
                write_evidence_file(&mirror.join("sentinel.md"), MIRROR_SENTINEL)?;
                let before = capture_cli_held_lock_observation(&fixture.data, &mirror)?;
                let lock =
                    DataDirLock::try_acquire(&fixture.data, Marker::DataDir)?.ok_or_else(|| {
                        io::Error::other("could not acquire the fixture data directory lock")
                    })?;
                let result = Failure::capture(|| {
                    let refusal = format!(
                        "serve: another Plainbase process is holding {}",
                        fixture.data.display()
                    );
                    let result = fixture.run("heldDataLock", BootOptions::default())?;
                    assert_eq!(result.exit_code, 1);
                    let stderr = result.stderr_text();
                    assert!(stderr.contains(&refusal), "{stderr}");
                    assert!(
                        stderr.contains("stop it before starting a second instance"),
                        "{stderr}"
                    );

                    let object = fixture.run(
                        "heldDataLockObjectPriorSchema",
                        BootOptions {
                            storage_backend: "object",
                            extra_environment: OBJECT_ENV,
                            ..BootOptions::default()
                        },
                    )?;
                    assert_eq!(object.exit_code, 1);
                    let stderr = object.stderr_text();
                    assert!(stderr.contains(&refusal), "{stderr}");
                    let after = capture_cli_held_lock_observation(&fixture.data, &mirror)?;
                    assert_eq!(after, before);
                    suite.write_cli_held_lock_observation(&before, &after)?;
                    Ok(())
                });
                finish(result, lock.release())
            },
        )
    })
}

#[test]
fn warning_before_bind_refusal() -> TestResult<()> {
    Suite::run_case("warningBeforeBindRefusal", |suite| {
        Fixture::with(
            "warning-before-bind",
            suite,
            FixtureOptions {
                content_inside_data: true,
                ..FixtureOptions::default()
            },
            |fixture| {
                let result = fixture.run(
                    "warningBeforeBindRefusal",
                    BootOptions {
                        host: "0.0.0.0",
                        ..BootOptions::default()
                    },
                )?;
                let warning = format!(
                    "roots.docs ({}) is INSIDE DATA_DIR ({}). This serves correctly, \
                     but DATA_DIR is app-owned state whose contents are routinely wiped and rebuilt \
                     (`search.db` and the object mirror are explicitly disposable) - a wipe here takes this root's \
                     content with it. Move the root outside DATA_DIR.",
                    fixture.content.canonicalize()?.display(),
                    fixture.data.canonicalize()?.display()
                );
                let refusal = "serve: binds 0.0.0.0 with auth.mode=off but no TLS/trusted-proxy and no insecure override. \
                     Remedies: (1) front with a TLS proxy and set PLAINBASE_TRUSTED_PROXY CIDRs; \
                     (2) bind loopback (PLAINBASE_HOST=127.0.0.1) behind the proxy; \
                     (3) set PLAINBASE_INSECURE_HTTP=1 to knowingly serve plaintext.";
                assert_eq!(result.exit_code, 1);
                let stderr = result.stderr_text();
                let warning_at = stderr.find(&warning).unwrap_or_else(|| panic!("{stderr}"));
                let refusal_at = stderr.find(refusal).unwrap_or_else(|| panic!("{stderr}"));
                // Only the relative order is observed, so byte offsets are sufficient.
                assert!(warning_at < refusal_at, "{stderr}");
                Ok(())
            },
        )
    })
}

#[test]
fn healthy_local_sigterm() -> TestResult<()> {
    Suite::run_case("healthyLocalSigterm", |suite| {
        Fixture::with(
            "healthy-local",
            suite,
            FixtureOptions::default(),
            |fixture| {
                let result = fixture.run_healthy("healthyLocalSigterm", "builtin")?;
                assert_eq!(result.health_status, 200);
                let body = &result.health_body;
                assert!(body.contains(r#""status":"ok""#), "{body}");
                assert!(body.contains(r#""available":true"#), "{body}");
                assert_eq!(result.protected_path, "/api/v1/tree");
                assert_eq!(result.protected_status, 401);
                let protected = &result.protected_body;
                assert!(
                    protected.contains(r#""code":"unauthorized""#),
                    "{protected}"
                );
                assert_eq!(result.signal_exit_code, 0);
                assert_eq!(result.exit_code, SIGTERM_EXIT_STATUS);
                Ok(())
            },
        )
    })
}

#[test]
fn occupied_port() -> TestResult<()> {
    Suite::run_case("occupiedPort", |suite| {
        Fixture::with(
            "occupied-port",
            suite,
            FixtureOptions::default(),
            |fixture| {
                let occupied = loopback_socket()?;
                let port = occupied.local_addr()?.port().to_string();
                let result = fixture.run(
                    "occupiedPort",
                    BootOptions {
                        port: Some(&port),
                        ..BootOptions::default()
                    },
                )?;
                assert_ne!(result.exit_code, 0);
                let stderr = result.stderr_text();
                assert!(stderr.contains("Address already in use"), "{stderr}");
                Ok(())
            },
        )
    })
}

type Environment = IndexMap<OsString, OsString>;
pub type TestResult<T> = Result<T, Failure>;

#[derive(Debug)]
pub struct Failure {
    primary: LifecycleFailure,
    followups: Vec<LifecycleFailure>,
}

impl Failure {
    pub fn error(error: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        Self {
            primary: LifecycleFailure::error(error),
            followups: Vec::new(),
        }
    }

    fn capture<T>(operation: impl FnOnce() -> TestResult<T>) -> TestResult<T> {
        match catch_unwind(AssertUnwindSafe(operation)) {
            Ok(result) => result,
            Err(payload) => Err(Self {
                primary: LifecycleFailure::Panic(payload),
                followups: Vec::new(),
            }),
        }
    }

    fn add(&mut self, failure: Self) {
        self.followups.push(failure.primary);
        self.followups.extend(failure.followups);
    }

    fn record(&mut self, result: Result<(), impl Into<Box<dyn Error + Send + Sync>>>) {
        if let Err(error) = result {
            self.add(Self::error(error));
        }
    }

    fn write_entries(&self, text: &mut String) {
        text.push_str(&format!("failure_message={}\n", self.primary.render()));
        for failure in &self.followups {
            text.push_str(&format!("suppressed={}\n", failure.render()));
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::error(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.primary.render())?;
        for failure in &self.followups {
            write!(f, "\nsuppressed: {}", failure.render())?;
        }
        Ok(())
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.primary {
            LifecycleFailure::Error(error) => Some(error.as_ref()),
            LifecycleFailure::Panic(_) => None,
        }
    }
}

static SUITE_STATE: Mutex<Option<Suite>> = Mutex::new(None);

#[derive(Debug)]
pub struct Suite {
    pub evidence: PathBuf,
    deadline: Instant,
    http: Runtime,
}

impl Suite {
    /// Runs each case with the shared HTTP client and an absolute suite deadline.
    pub fn run_case<T>(name: &str, run: impl FnOnce(&Self) -> TestResult<T>) -> TestResult<T> {
        // The cases share one suite and may be scheduled concurrently by the test runner.
        let mut state = SUITE_STATE.lock().unwrap_or_else(PoisonError::into_inner);
        if state.is_none() {
            *state = Some(Self::start()?);
        }
        let suite = state.as_ref().expect("the suite has been initialized");
        suite.check()?;
        let (cancel, alarm) = suite.start_alarm(name)?;
        let result = Failure::capture(|| run(suite));
        let _ = cancel.send(());
        let alarm = alarm
            .join()
            .map_err(|_| io::Error::other("suite watchdog panicked"))
            .and_then(|result| result);
        let result = finish(result, alarm).and_then(|value| {
            suite.check()?;
            Ok(value)
        });
        let result = match result {
            Ok(value) => suite
                .write_case_outcome(name, "PASS")
                .map(|()| value)
                .map_err(Failure::from),
            Err(failure) => Err(failure),
        };
        result.map_err(|mut failure| {
            failure.record(suite.write_case_failure(name, &failure));
            eprintln!("boot CLI evidence at {}", suite.evidence.display());
            if let LifecycleFailure::Panic(payload) = failure.primary {
                resume_unwind(payload);
            }
            failure
        })
    }

    fn start() -> io::Result<Self> {
        let deadline = Instant::now() + SUITE;
        let http = Builder::new_current_thread().enable_all().build()?;
        let evidence = tempfile::Builder::new()
            .prefix("plainbase-boot-cli-evidence-")
            .tempdir_in(env!("CARGO_TARGET_TMPDIR"))?;
        let suite = Self {
            evidence: evidence.keep(),
            deadline,
            http,
        };
        suite.verify_server_binary()?;
        Ok(suite)
    }

    fn verify_server_binary(&self) -> io::Result<()> {
        self.check()?;
        check_executable(Path::new(BINARY))?;
        write_evidence_file(
            &self.evidence.join("plainbase-binary.txt"),
            format!("{BINARY}\n"),
        )?;
        write_evidence_file(
            &self.evidence.join("rust-encoding.txt"),
            format!(
                "stdout.encoding=UTF-8\nstderr.encoding=UTF-8\nlocale={}\n",
                locale()
            ),
        )
    }

    fn start_alarm(
        &self,
        name: &str,
    ) -> io::Result<(mpsc::Sender<()>, JoinHandle<io::Result<()>>)> {
        let (cancel, cancellation) = mpsc::channel();
        let deadline = self.deadline;
        let outcome = self.evidence.join(format!("{name}.outcome"));
        let alarm = thread::Builder::new()
            .name("plainbase-cli-suite-watchdog".into())
            .spawn(move || {
                if cancellation.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    == Err(mpsc::RecvTimeoutError::Timeout)
                {
                    let mut text = String::from("outcome=FAILURE\n");
                    Failure::from(suite_timeout()).write_entries(&mut text);
                    write_evidence_file(&outcome, text)?;
                }
                Ok(())
            })?;
        Ok((cancel, alarm))
    }

    fn check(&self) -> io::Result<()> {
        if Instant::now() >= self.deadline {
            Err(suite_timeout())
        } else {
            Ok(())
        }
    }

    fn operation_deadline(&self, duration: Duration) -> io::Result<Instant> {
        self.check()?;
        Ok(self.deadline.min(Instant::now() + duration))
    }

    fn write_case_outcome(&self, name: &str, outcome: &str) -> io::Result<()> {
        write_evidence_file(
            &self.evidence.join(format!("{name}.outcome")),
            format!("outcome={outcome}\n"),
        )
    }

    fn write_case_failure(&self, name: &str, failure: &Failure) -> io::Result<()> {
        let mut text = String::from("outcome=FAILURE\n");
        failure.write_entries(&mut text);
        write_evidence_file(&self.evidence.join(format!("{name}.outcome")), text)
    }

    pub fn write_git_preflight_evidence(
        &self,
        version: &GitResult,
        access: &GitResult,
    ) -> io::Result<()> {
        let mut text = String::new();
        for (key, argv, result) in [
            ("version", "git --version", version),
            ("rev-parse", "git rev-parse --is-inside-work-tree", access),
        ] {
            writeln!(text, "{key}.argv={argv}\n{key}.exit={}", result.exit_code)
                .expect("writing to a string succeeds");
            for (stream, output) in [
                ("stdout", &result.stdout_text()),
                ("stderr", &result.stderr),
            ] {
                writeln!(text, "{key}.{stream}.begin").expect("writing to a string succeeds");
                text.push_str(output);
                if !output.ends_with('\n') {
                    text.push('\n');
                }
                writeln!(text, "{key}.{stream}.end").expect("writing to a string succeeds");
            }
        }
        write_evidence_file(
            &self.evidence.join("invalidGitRepository.git-preflight"),
            text,
        )
    }

    pub fn write_cli_held_lock_observation(
        &self,
        before: &CliHeldLockObservation,
        after: &CliHeldLockObservation,
    ) -> io::Result<()> {
        let text = format!(
            "before.app_family={:?}\nafter.app_family={:?}\n\
             before.search_family={:?}\nafter.search_family={:?}\n\
             before.app_schema={:?}\nafter.app_schema={:?}\n\
             before.mirror={:?}\nafter.mirror={:?}\n",
            before.app_family,
            after.app_family,
            before.search_family,
            after.search_family,
            before.app_schema,
            after.app_schema,
            before.mirror,
            after.mirror,
        );
        write_evidence_file(
            &self.evidence.join("heldDataLockObjectPriorSchema.state"),
            text,
        )
    }

    fn get(
        &self,
        port: u16,
        path: &str,
        deadline: Instant,
    ) -> Result<(u16, String), Box<dyn Error + Send + Sync>> {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(HTTP_TIMEOUT);
        // The same runtime drives each request; all transport handles finish inside its deadline.
        self.http.block_on(async {
            tokio::time::timeout(timeout, async {
                let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                let socket = TcpStream::connect(address).await?;
                let (mut send, connection) =
                    hyper::client::conn::http1::handshake(TokioIo::new(socket)).await?;
                let request = Request::get(path)
                    .header(http::header::HOST, address.to_string())
                    .header(http::header::CONNECTION, "close")
                    .body(Empty::<Bytes>::new())?;
                let response = async {
                    let response = send.send_request(request).await?;
                    let status = response.status().as_u16();
                    let body = response.into_body().collect().await?.to_bytes();
                    Ok::<_, hyper::Error>((status, compat::decode_to_string(&body)))
                };
                tokio::pin!(response, connection);
                let result = tokio::select! {
                    biased;
                    result = &mut response => result,
                    finished = &mut connection => {
                        finished?;
                        response.await
                    }
                }?;
                Ok::<_, Box<dyn Error + Send + Sync>>(result)
            })
            .await?
        })
    }
}

fn suite_timeout() -> io::Error {
    timed_out(format!("suite watchdog exceeded {}ms", SUITE.as_millis()))
}

#[derive(Debug, Default)]
pub struct FixtureOptions {
    pub missing_content: bool,
    pub content_inside_data: bool,
    pub git_repository: bool,
}

pub struct BootOptions<'a> {
    pub port: Option<&'a str>,
    pub host: &'a str,
    pub git_enabled: bool,
    pub storage_backend: &'a str,
    pub extra_environment: &'a [(&'a str, &'a str)],
}

impl fmt::Debug for BootOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BootOptions")
            .field("port", &self.port)
            .field("host", &self.host)
            .field("git_enabled", &self.git_enabled)
            .field("storage_backend", &self.storage_backend)
            .finish_non_exhaustive()
    }
}

impl Default for BootOptions<'_> {
    fn default() -> Self {
        Self {
            port: None,
            host: "127.0.0.1",
            git_enabled: false,
            storage_backend: "local",
            extra_environment: &[],
        }
    }
}

#[derive(Debug)]
pub struct Fixture<'a> {
    pub work: PathBuf,
    pub data: PathBuf,
    pub home: PathBuf,
    pub content: PathBuf,
    tmp: PathBuf,
    root: TempDir,
    suite: &'a Suite,
}

impl<'a> Fixture<'a> {
    /// Finalizes the fixture after a failed case as well as after a successful one.
    pub fn with<T>(
        name: &str,
        suite: &'a Suite,
        options: FixtureOptions,
        run: impl FnOnce(&Self) -> TestResult<T>,
    ) -> TestResult<T> {
        let fixture = Self::new(name, suite, options)?;
        let result = Failure::capture(|| run(&fixture));
        finish(result, fixture.close())
    }

    pub fn new(name: &str, suite: &'a Suite, options: FixtureOptions) -> io::Result<Self> {
        let root = tempfile::Builder::new()
            .prefix(&format!("plainbase-cli-{name}-"))
            .tempdir()?;
        let fixture = root.path();
        let work = fixture.join("work");
        let data = fixture.join("data");
        let home = fixture.join("home");
        let tmp = fixture.join("tmp");
        for path in [&work, &data, &home, &tmp] {
            fs::create_dir(path)?;
        }
        let content = if options.missing_content {
            fixture.join("missing/content")
        } else if options.content_inside_data {
            data.join("content")
        } else {
            fixture.join("content")
        };
        suite.check()?;
        if !options.missing_content {
            fs::create_dir(&content)?;
            assert_eq!(
                PAGE.lines().filter(|line| line.starts_with("# ")).count(),
                1
            );
            write_evidence_file(&content.join("index.md"), PAGE)?;
        }
        if options.git_repository {
            fs::create_dir(content.join(".git"))?;
        }
        Ok(Self {
            work,
            data,
            home,
            content,
            tmp,
            root,
            suite,
        })
    }

    pub fn run(&self, case: &str, options: BootOptions<'_>) -> TestResult<CompletedChild> {
        self.with_child(case, options, |child| child.await_exit(PROCESS))
    }

    pub fn run_holding_data_dir_lock(
        &self,
        case: &str,
        options: BootOptions<'_>,
    ) -> TestResult<CompletedChild> {
        let lock = DataDirLock::try_acquire(&self.data, Marker::DataDir)?
            .ok_or_else(|| io::Error::other("could not acquire the fixture data directory lock"))?;
        let result = self.run(case, options);
        finish(result, lock.release())
    }

    pub fn run_healthy(&self, case: &str, auth_mode: &str) -> TestResult<CompletedChild> {
        let options = BootOptions {
            extra_environment: &[("PLAINBASE_AUTH_MODE", auth_mode)],
            ..BootOptions::default()
        };
        self.with_child(case, options, |child| {
            let health = child.await_health()?;
            let protected = if auth_mode == "builtin" {
                Some(child.await_protected_tree()?)
            } else {
                None
            };
            let signal = child.send_sigterm()?;
            let mut result = child.await_exit(SHUTDOWN)?;
            result.health_status = health.status;
            result.health_body = health.body;
            result.startup_ms = health.startup_ms;
            if let Some(protected) = protected {
                result.protected_path = protected.path.into();
                result.protected_status = protected.status;
                result.protected_body = protected.body;
            }
            result.signal_action = signal.action;
            result.signal_exit_code = signal.exit_code;
            Ok(result)
        })
    }

    fn with_child(
        &self,
        case: &str,
        options: BootOptions<'_>,
        run: impl FnOnce(&mut RunningChild<'_>) -> TestResult<CompletedChild>,
    ) -> TestResult<CompletedChild> {
        let mut child = match self.launch(case, options) {
            Ok(child) => child,
            Err(error) => {
                let mut failure = Failure::from(error);
                failure.record(self.suite.write_case_failure(case, &failure));
                return Err(failure);
            }
        };
        let mut result = Failure::capture(|| {
            let result = run(&mut child)?;
            result.write(&self.suite.evidence, case, "OBSERVED", None)?;
            Ok(result)
        });
        if let Err(failure) = &mut result {
            failure.record(child.write_failure_evidence(case, failure));
        }
        if let Err(mut cleanup) = child.close() {
            match &mut result {
                Err(primary) => {
                    let evidence = child.append_failure(case, &cleanup);
                    primary.add(cleanup);
                    primary.record(evidence);
                }
                Ok(_) => {
                    cleanup.record(child.write_failure_evidence(case, &cleanup));
                    return Err(cleanup);
                }
            }
        }
        result
    }

    fn launch(&self, case: &str, options: BootOptions<'_>) -> io::Result<RunningChild<'_>> {
        self.suite.check()?;
        let port = match options.port {
            Some(port) => port.to_owned(),
            None => loopback_socket()?.local_addr()?.port().to_string(),
        };
        let git = resolved_git()?;
        let git_dir = git.parent().expect("an absolute git binary has a parent");
        let path = std::env::join_paths([git_dir, Path::new("/usr/bin"), Path::new("/bin")])
            .map_err(io::Error::other)?;
        let env = [
            ("PATH", path),
            ("HOME", self.home.as_os_str().into()),
            ("TMPDIR", self.tmp.as_os_str().into()),
            ("LANG", locale().into()),
            ("LC_ALL", locale().into()),
            ("DATA_DIR", self.data.as_os_str().into()),
            ("CONTENT_DIR", self.content.as_os_str().into()),
            ("PLAINBASE_STORAGE_BACKEND", options.storage_backend.into()),
            (
                "PLAINBASE_GIT_ENABLED",
                options.git_enabled.to_string().into(),
            ),
            ("PLAINBASE_AUTH_MODE", "off".into()),
            ("PLAINBASE_HOST", options.host.into()),
            ("PLAINBASE_PORT", port.as_str().into()),
            ("PLAINBASE_LOG_LEVEL", "INFO".into()),
        ]
        .into_iter()
        .map(|(key, value)| (key.into(), value))
        .chain(
            options
                .extra_environment
                .iter()
                .map(|&(key, value)| (key.into(), value.into())),
        )
        .collect();
        let port = compat::to_int_or_null(&port).unwrap_or(0);
        RunningChild::spawn(case, self.suite, &self.work, port, env)
    }

    pub fn close(self) -> io::Result<()> {
        let deadline = Instant::now() + CLEANUP;
        let root = self.root.keep();
        delete_tree(&root, deadline)?;
        if root.try_exists()? {
            return Err(io::Error::other(format!(
                "fixture cleanup left files at {}",
                root.display()
            )));
        }
        Ok(())
    }
}

pub fn loopback_socket() -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
}

fn locale() -> &'static str {
    if cfg!(target_os = "macos") {
        "en_US.UTF-8"
    } else {
        "C.UTF-8"
    }
}

fn check_executable(path: &Path) -> io::Result<()> {
    let metadata = path.metadata()?;
    if metadata.is_file()
        && Command::new("/bin/test")
            .arg("-x")
            .arg(path)
            .status()?
            .success()
    {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not executable", path.display()),
        ))
    }
}

pub fn resolved_git() -> io::Result<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|candidate| check_executable(candidate).is_ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "git is required on the test PATH"))?
        .canonicalize()
}

#[derive(Debug, PartialEq, Eq)]
struct CliV17Signature {
    user_version: i64,
    columns: Vec<String>,
    observation: i64,
}

type FileFingerprints = IndexMap<PathBuf, String>;

#[derive(Debug, PartialEq, Eq)]
pub struct CliHeldLockObservation {
    app_family: FileFingerprints,
    search_family: FileFingerprints,
    app_schema: CliV17Signature,
    mirror: FileFingerprints,
}

pub fn seed_cli_v17_database(path: &Path) -> TestResult<()> {
    assert_eq!(
        V17_SQL
            .lines()
            .filter(|line| line.starts_with("INSERT INTO root_observation"))
            .count(),
        1,
    );
    let raw = Connection::open(path).map_err(Failure::error)?;
    let seeded = raw.execute_batch(V17_SQL).map_err(Failure::error);
    finish(seeded, raw.close().map_err(|(_, error)| error))
}

pub fn seed_cli_search_database(path: &Path) -> TestResult<()> {
    SearchDb::new(path)
        .and_then(|db| db.close())
        .map_err(Failure::error)
}

pub fn capture_cli_held_lock_observation(
    data: &Path,
    mirror: &Path,
) -> TestResult<CliHeldLockObservation> {
    let app_family = cli_file_family(data, "plainbase.db")?;
    let search_family = cli_file_family(data, "search.db")?;
    let app_schema = cli_v17_signature(&data.join("plainbase.db"))?;
    let mut mirror_files = FileFingerprints::new();
    cli_tree_fingerprints(mirror, Path::new(""), &mut mirror_files)?;
    Ok(CliHeldLockObservation {
        app_family,
        search_family,
        app_schema,
        mirror: mirror_files,
    })
}

fn cli_v17_signature(path: &Path) -> TestResult<CliV17Signature> {
    // The observation must never create a missing file or migrate the schema it is checking.
    let raw = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(Failure::error)?;
    let signature = (|| {
        let user_version = raw.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let columns = raw
            .prepare("PRAGMA table_info(root_observation)")?
            .query_map([], |row| row.get("name"))?
            .collect::<rusqlite::Result<_>>()?;
        let observation = raw.query_row(
            "SELECT observation_id FROM root_observation WHERE root = 'docs'",
            [],
            |row| row.get(0),
        )?;
        Ok::<_, rusqlite::Error>(CliV17Signature {
            user_version,
            columns,
            observation,
        })
    })();
    finish(
        signature.map_err(Failure::error),
        raw.close().map_err(|(_, error)| error),
    )
}

fn cli_file_family(dir: &Path, stem: &str) -> io::Result<FileFingerprints> {
    let mut files = FileFingerprints::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let name = PathBuf::from(format!("{stem}{suffix}"));
        let path = dir.join(&name);
        if path.try_exists()? {
            files.insert(name, SigV4Signer::sha256_hex_of_file(&path)?);
        }
    }
    Ok(files)
}

fn cli_tree_fingerprints(
    path: &Path,
    relative: &Path,
    files: &mut FileFingerprints,
) -> io::Result<()> {
    // A linked regular file contributes bytes; linked directories stay outside the walk.
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            cli_tree_fingerprints(&entry.path(), &relative.join(entry.file_name()), files)?;
        }
    } else if metadata.is_file() || (metadata.is_symlink() && path.is_file()) {
        files.insert(relative.to_owned(), SigV4Signer::sha256_hex_of_file(path)?);
    }
    Ok(())
}

fn delete_tree(path: &Path, deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(timed_out(format!(
            "fixture cleanup exceeded {}ms",
            CLEANUP.as_millis()
        )));
    }
    let removed = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            for entry in fs::read_dir(path)? {
                delete_tree(&entry?.path(), deadline)?;
            }
            fs::remove_dir(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn write_evidence_file(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes.as_ref());
    written.and(close_file(file))
}

fn finish<T>(
    result: TestResult<T>,
    cleanup: Result<(), impl Into<Box<dyn Error + Send + Sync>>>,
) -> TestResult<T> {
    match result {
        Ok(value) => cleanup.map(|()| value).map_err(Failure::error),
        Err(mut failure) => {
            failure.record(cleanup);
            Err(failure)
        }
    }
}

fn timed_out(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, message.into())
}

struct RunningChild<'a> {
    case: String,
    suite: &'a Suite,
    port: i32,
    environment: Environment,
    process: Child,
    started: Instant,
    signal_sent: Option<Instant>,
    stdout: Capture,
    stderr: Capture,
    drain_failure: Arc<Mutex<Option<io::Error>>>,
    descendants: IndexMap<u32, ProcessIdentity>,
    inspect_descendants: bool,
    streams_finished: bool,
    closed: bool,
}

impl<'a> RunningChild<'a> {
    fn spawn(
        case: &str,
        suite: &'a Suite,
        cwd: &Path,
        port: i32,
        environment: Environment,
    ) -> io::Result<Self> {
        let drain_failure = Arc::new(Mutex::new(None));
        let (stdout, out) = Capture::new(format!("{case}-stdout"), &drain_failure)?;
        let (stderr, err) = Capture::new(format!("{case}-stderr"), &drain_failure)?;
        let process = Command::new(BINARY)
            .arg("serve")
            .current_dir(cwd)
            .env_clear()
            .envs(&environment)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()?;
        Ok(Self {
            case: case.into(),
            suite,
            port,
            environment,
            process,
            started: Instant::now(),
            signal_sent: None,
            stdout,
            stderr,
            drain_failure,
            descendants: IndexMap::new(),
            inspect_descendants: true,
            streams_finished: false,
            closed: false,
        })
    }

    fn await_health(&mut self) -> TestResult<HealthObservation> {
        let deadline = self.suite.operation_deadline(BOOT)?;
        let port = self.http_port()?;
        let mut last_failure = "no response".to_owned();
        while Instant::now() < deadline {
            self.suite.check()?;
            if self.process.try_wait()?.is_some() {
                return Err(io::Error::other(format!(
                    "{} exited before healthz: {}",
                    self.case,
                    self.diagnostics()
                ))
                .into());
            }
            self.refresh_descendants(true, deadline)?;
            match self.suite.get(port, "/healthz", deadline) {
                Ok((200, body)) => {
                    return Ok(HealthObservation {
                        status: 200,
                        body,
                        startup_ms: elapsed_ms(self.started),
                    });
                }
                Ok((status, body)) => last_failure = format!("HTTP {status}: {body}"),
                Err(error) => last_failure = compat::error_chain(error.as_ref()),
            }
            sleep_until(deadline, POLL);
        }
        Err(timed_out(format!(
            "{} did not reach healthz within {}ms: {last_failure}; {}",
            self.case,
            BOOT.as_millis(),
            self.diagnostics()
        ))
        .into())
    }

    fn await_protected_tree(&self) -> TestResult<ProtectedObservation> {
        let path = "/api/v1/tree";
        let deadline = self.suite.operation_deadline(HTTP_TIMEOUT)?;
        let (status, body) = self
            .suite
            .get(self.http_port()?, path, deadline)
            .map_err(Failure::error)?;
        Ok(ProtectedObservation { path, status, body })
    }

    fn http_port(&self) -> io::Result<u16> {
        u16::try_from(self.port).map_err(io::Error::other)
    }

    fn send_sigterm(&mut self) -> io::Result<SignalObservation> {
        if self.process.try_wait()?.is_some() {
            return Err(io::Error::other(format!(
                "{} child is not alive before SIGTERM",
                self.case
            )));
        }
        let pid = self.process.id().to_string();
        self.signal_sent = Some(Instant::now());
        let action = format!("/bin/kill -TERM {pid}");
        let status = send_signal("-TERM", &[pid], Instant::now() + STREAM)?;
        let exit_code = exit_code(status);
        if !status.success() {
            return Err(io::Error::other(format!(
                "{} {action} exited {exit_code}",
                self.case
            )));
        }
        Ok(SignalObservation { action, exit_code })
    }

    fn await_exit(&mut self, timeout: Duration) -> TestResult<CompletedChild> {
        let result = (|| {
            let deadline = self.suite.operation_deadline(timeout)?;
            if !self.wait_for_exit(deadline)? {
                let mut failure = Failure::from(timed_out(format!(
                    "{} child did not exit within {}ms: {}",
                    self.case,
                    timeout.as_millis(),
                    self.diagnostics()
                )));
                failure.record(self.write_failure_evidence(
                    &format!("{}.timeout-before-teardown", self.case),
                    &failure,
                ));
                if let Err(cleanup) = self.terminate_owned() {
                    failure.add(cleanup);
                }
                return Err(failure);
            }
            self.finish_streams()?;
            Ok(self.snapshot()?)
        })();
        match result {
            Ok(result) => Ok(result),
            Err(mut failure) => {
                let owned_alive = match self.owned_alive(Instant::now() + HTTP_TIMEOUT) {
                    Ok(alive) => alive,
                    Err(error) => {
                        failure.add(error.into());
                        true
                    }
                };
                if owned_alive {
                    failure.record(self.write_failure_evidence(
                        &format!("{}.failure-before-teardown", self.case),
                        &failure,
                    ));
                    if let Err(cleanup) = self.terminate_owned() {
                        failure.add(cleanup);
                    }
                }
                Err(failure)
            }
        }
    }

    fn close(&mut self) -> TestResult<()> {
        self.closed = true;
        let stop = self.terminate_owned();
        finish(stop, self.finish_streams())
    }

    fn wait_for_exit(&mut self, deadline: Instant) -> io::Result<bool> {
        while self.process.try_wait()?.is_none() {
            self.suite.check()?;
            if Instant::now() >= deadline {
                return Ok(false);
            }
            self.refresh_descendants(true, deadline)?;
            sleep_until(deadline, POLL);
        }
        Ok(true)
    }

    fn terminate_owned(&mut self) -> TestResult<()> {
        let deadline = Instant::now() + CLEANUP;
        let graceful = deadline - FORCE_KILL_REAP;
        let result = (|| {
            if !self.owned_alive(graceful)? || !self.inspect_descendants {
                return Ok(());
            }
            self.signal_owned("-TERM", graceful)?;
            if self.wait_for_owned(graceful)?
                || !self.owned_alive(deadline)?
                || !self.inspect_descendants
            {
                return Ok(());
            }
            self.signal_owned("-KILL", deadline)?;
            if self.wait_for_owned(deadline)? {
                return Ok(());
            }
            let survivors = self
                .descendants
                .keys()
                .copied()
                .chain(
                    self.process
                        .try_wait()?
                        .is_none()
                        .then(|| self.process.id()),
                )
                .map(|pid| pid.to_string())
                .collect::<Vec<_>>()
                .join(",");
            Err(timed_out(format!(
                "{} owned process survivors after {}ms: {survivors}",
                self.case,
                CLEANUP.as_millis()
            )))
        })();
        match result {
            Ok(()) if self.inspect_descendants => Ok(()),
            Ok(()) => self.terminate_process_group(deadline),
            Err(error) => {
                let mut failure = Failure::from(error);
                if let Err(cleanup) = self.terminate_process_group(deadline) {
                    failure.add(cleanup);
                }
                Err(failure)
            }
        }
    }

    fn signal_owned(&mut self, signal: &str, deadline: Instant) -> io::Result<()> {
        let targets: Vec<_> = self
            .descendants
            .keys()
            .rev()
            .copied()
            .chain(
                self.process
                    .try_wait()?
                    .is_none()
                    .then(|| self.process.id()),
            )
            .map(|pid| pid.to_string())
            .collect();
        if !targets.is_empty() {
            // A process can finish between the live snapshot and the signal. The reap checks survivors.
            send_signal(signal, &targets, deadline)?;
        }
        Ok(())
    }

    fn wait_for_owned(&mut self, deadline: Instant) -> io::Result<bool> {
        while Instant::now() < deadline {
            if !self.owned_alive(deadline)? {
                return Ok(true);
            }
            sleep_until(deadline, REAP_POLL);
        }
        Ok(false)
    }

    fn owned_alive(&mut self, deadline: Instant) -> io::Result<bool> {
        let leader_alive = self.process.try_wait()?.is_none();
        if leader_alive || !self.descendants.is_empty() {
            self.refresh_descendants(leader_alive, deadline)?;
        }
        Ok(leader_alive || !self.descendants.is_empty())
    }

    fn refresh_descendants(&mut self, leader_alive: bool, deadline: Instant) -> io::Result<()> {
        if !self.inspect_descendants {
            return Ok(());
        }
        let snapshot = match process_snapshot(deadline) {
            Ok(snapshot) => snapshot,
            Err(error)
                if error.kind() == io::ErrorKind::PermissionDenied
                    && self.descendants.is_empty() =>
            {
                // Some hosts restrict process inspection. The owned group can still be cleaned up.
                let _ = writeln!(
                    io::stderr().lock(),
                    "{}: process inventory denied; cleanup is limited to the owned group: {error}",
                    self.case
                );
                self.inspect_descendants = false;
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        track_descendants(
            &mut self.descendants,
            &snapshot,
            self.process.id(),
            leader_alive,
        );
        Ok(())
    }

    fn terminate_process_group(&mut self, deadline: Instant) -> TestResult<()> {
        if self.process.try_wait()?.is_some() {
            return Ok(());
        }
        // If the process inventory fails, the directly owned child still needs bounded cleanup.
        let graceful = deadline - FORCE_KILL_REAP;
        let pid = self.process.id();
        let mut result = Ok(());
        if Instant::now() < graceful {
            result = send_signal(
                "-TERM",
                &[pid.to_string()],
                (Instant::now() + STREAM).min(graceful),
            )
            .map(|_| ())
            .map_err(Failure::from);
            match wait_for_exit(&mut self.process, graceful) {
                Ok(Some(_)) => return result,
                Ok(None) => {}
                Err(error) => result = finish(result, Err(error)),
            }
        }

        // Keep the leader unreaped while signalling the private group so its ID cannot be reused.
        // Graceful TERM gives the server's own Git supervisor time to stop its separate groups.
        let force = send_signal(
            "-KILL",
            &[format!("-{pid}")],
            deadline - Duration::from_secs(1),
        );
        if !matches!(force, Ok(status) if status.success()) {
            result = finish(result, force.map(|_| ()));
            result = finish(result, self.process.kill());
        }
        let reaped = wait_for_exit(&mut self.process, deadline).and_then(|status| {
            status.map(|_| ()).ok_or_else(|| {
                timed_out(format!(
                    "{} owned process survivors after {}ms: {pid}",
                    self.case,
                    CLEANUP.as_millis()
                ))
            })
        });
        finish(result, reaped)
    }

    fn finish_streams(&mut self) -> io::Result<()> {
        if self.streams_finished {
            return Ok(());
        }
        let deadline = Instant::now() + STREAM;
        let graceful = deadline - STREAM_CLOSE_JOIN;
        while (self.stdout.pending() || self.stderr.pending()) && Instant::now() < graceful {
            sleep_until(graceful, Duration::from_millis(10));
        }
        if self.stdout.pending() || self.stderr.pending() {
            self.stdout.cancel();
            self.stderr.cancel();
        }
        let stdout = self.stdout.join(deadline);
        let stderr = self.stderr.join(deadline);
        if let Err(error) = stdout.and(stderr) {
            if error.kind() == io::ErrorKind::TimedOut {
                return Err(timed_out(format!(
                    "{} stream drain exceeded {}ms: {}",
                    self.case,
                    STREAM.as_millis(),
                    self.diagnostics()
                )));
            }
            return Err(error);
        }
        self.streams_finished = true;
        if let Some(error) = self
            .drain_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            return Err(io::Error::new(
                error.kind(),
                DrainError(self.case.clone(), error),
            ));
        }
        Ok(())
    }

    fn write_failure_evidence(&mut self, case: &str, failure: &Failure) -> io::Result<()> {
        self.snapshot()?
            .write(&self.suite.evidence, case, "FAILURE", Some(failure))
    }

    fn append_failure(&self, case: &str, failure: &Failure) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.suite.evidence.join(format!("{case}.cleanup-failure")))?;
        let written = writeln!(file, "{failure}");
        written.and(close_file(file))
    }

    fn snapshot(&mut self) -> io::Result<CompletedChild> {
        Ok(CompletedChild {
            argv: [BINARY, "serve"],
            environment: self.environment.clone(),
            exit_code: self.process.try_wait()?.map_or(-1, exit_code),
            stdout: self.stdout.snapshot(),
            stderr: self.stderr.snapshot(),
            duration_ms: elapsed_ms(self.started),
            shutdown_ms: self.signal_sent.map_or(-1, elapsed_ms),
            startup_ms: -1,
            signal_exit_code: -1,
            health_status: 0,
            health_body: String::new(),
            protected_path: String::new(),
            protected_status: 0,
            protected_body: String::new(),
            signal_action: String::new(),
        })
    }

    fn diagnostics(&self) -> String {
        format!(
            "stdout={} stderr={}",
            compat::decode_to_string(&self.stdout.snapshot()),
            compat::decode_to_string(&self.stderr.snapshot())
        )
    }
}

impl Drop for RunningChild<'_> {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.close();
        }
    }
}

#[derive(Debug)]
struct DrainError(String, io::Error);

impl fmt::Display for DrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} stream drain failed", self.0)
    }
}

impl Error for DrainError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.1)
    }
}

#[derive(Debug)]
struct HealthObservation {
    status: u16,
    body: String,
    startup_ms: i64,
}

#[derive(Debug)]
struct ProtectedObservation {
    path: &'static str,
    status: u16,
    body: String,
}

#[derive(Debug)]
struct SignalObservation {
    action: String,
    exit_code: i32,
}

pub struct CompletedChild {
    argv: [&'static str; 2],
    environment: Environment,
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub duration_ms: i64,
    pub health_status: u16,
    pub health_body: String,
    pub startup_ms: i64,
    pub protected_path: String,
    pub protected_status: u16,
    pub protected_body: String,
    pub shutdown_ms: i64,
    pub signal_action: String,
    pub signal_exit_code: i32,
}

impl fmt::Debug for CompletedChild {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompletedChild")
            .field("exit_code", &self.exit_code)
            .field("duration_ms", &self.duration_ms)
            .finish_non_exhaustive()
    }
}

impl CompletedChild {
    pub fn stdout_text(&self) -> String {
        compat::decode_to_string(&self.stdout)
    }

    pub fn stderr_text(&self) -> String {
        compat::decode_to_string(&self.stderr)
    }

    fn write(
        &self,
        directory: &Path,
        case: &str,
        outcome: &str,
        failure: Option<&Failure>,
    ) -> io::Result<()> {
        write_evidence_file(&directory.join(format!("{case}.stdout")), &self.stdout)?;
        write_evidence_file(&directory.join(format!("{case}.stderr")), &self.stderr)?;

        let mut meta = format!(
            "outcome={outcome}\nargv=\n{}\nenvironment=\n",
            self.argv.join("\n")
        );
        for (key, value) in &self.environment {
            writeln!(
                meta,
                "{}={}",
                key.to_string_lossy(),
                value.to_string_lossy()
            )
            .expect("writing to a string succeeds");
        }
        let Self {
            exit_code,
            duration_ms,
            startup_ms,
            shutdown_ms,
            protected_path,
            protected_status,
            protected_body,
            health_status,
            health_body,
            signal_action,
            signal_exit_code,
            ..
        } = self;
        writeln!(meta, "exit={exit_code}\nduration_ms={duration_ms}\nstartup_ms={startup_ms}\nshutdown_ms={shutdown_ms}\nprotected_path={protected_path}\nprotected_status={protected_status}\nprotected_body={protected_body}\nhealth_status={health_status}\nhealth_body={health_body}\nsignal={signal_action}\nsignal_exit={signal_exit_code}")
            .expect("writing to a string succeeds");
        if let Some(failure) = failure {
            failure.write_entries(&mut meta);
        }
        write_evidence_file(&directory.join(format!("{case}.meta")), meta)
    }
}

struct Capture {
    control: UnixStream,
    bytes: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
}

impl Capture {
    fn new(name: String, failure: &Arc<Mutex<Option<io::Error>>>) -> io::Result<(Self, Stdio)> {
        let (control, write_end) = UnixStream::pair()?;
        let mut read_end = control.try_clone()?;
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&bytes);
        let failure = Arc::clone(failure);
        // A socket pair has the same byte stream as a pipe and lets the owner wake a stuck read.
        let reader = thread::Builder::new().name(name).spawn(move || {
            let result = (|| {
                let mut buffer = [0; 8192];
                loop {
                    match read_end.read(&mut buffer) {
                        Ok(0) => return Ok(()),
                        Ok(count) => output
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .extend_from_slice(&buffer[..count]),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(error) => return Err(error),
                    }
                }
            })();
            let closed = close_file(read_end);
            if let Err(error) = result.and(closed) {
                failure
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert(error);
            }
        })?;
        let capture = Self {
            control,
            bytes,
            reader: Some(reader),
        };
        Ok((capture, Stdio::from(std::os::fd::OwnedFd::from(write_end))))
    }

    fn snapshot(&self) -> Vec<u8> {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn pending(&self) -> bool {
        self.reader
            .as_ref()
            .is_some_and(|reader| !reader.is_finished())
    }

    fn cancel(&self) {
        let _ = self.control.shutdown(Shutdown::Read);
    }

    fn join(&mut self, deadline: Instant) -> io::Result<()> {
        while self.pending() {
            if Instant::now() >= deadline {
                return Err(timed_out("child output reader did not end"));
            }
            sleep_until(deadline, Duration::from_millis(10));
        }
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .map_err(|_| io::Error::other("child output reader panicked"))?;
        }
        Ok(())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ProcessIdentity {
    group: u32,
    // shortcut: ps reports whole seconds, use stable process handles when available on both hosts.
    started: String,
}

struct ProcessRow {
    parent: u32,
    identity: ProcessIdentity,
    live: bool,
}

impl ProcessRow {
    fn parse(line: &str) -> Option<(u32, Self)> {
        let mut fields = line.split_ascii_whitespace();
        let pid = fields.next()?.parse().ok()?;
        let parent = fields.next()?.parse().ok()?;
        let group = fields.next()?.parse().ok()?;
        let live = !fields.next()?.starts_with('Z');
        let started = fields.collect::<Vec<_>>().join(" ");
        (pid > 0 && !started.is_empty()).then_some((
            pid,
            Self {
                parent,
                identity: ProcessIdentity { group, started },
                live,
            },
        ))
    }
}

fn track_descendants(
    descendants: &mut IndexMap<u32, ProcessIdentity>,
    snapshot: &IndexMap<u32, ProcessRow>,
    leader: u32,
    leader_alive: bool,
) {
    descendants.retain(|pid, known| {
        snapshot
            .get(pid)
            .is_some_and(|row| row.live && row.identity == *known)
    });
    // A tracked child stays ours after reparenting, and Git may run in a separate group.
    let mut parents: Vec<_> = descendants.keys().copied().collect();
    parents.extend(leader_alive.then_some(leader));
    let mut next = 0;
    while let Some(&parent) = parents.get(next) {
        for (&pid, row) in snapshot {
            if pid != leader && row.live && row.parent == parent && !descendants.contains_key(&pid)
            {
                descendants.insert(pid, row.identity.clone());
                parents.push(pid);
            }
        }
        next += 1;
    }
}

fn process_snapshot(deadline: Instant) -> io::Result<IndexMap<u32, ProcessRow>> {
    // File-backed output keeps the helper from blocking on a full pipe while we wait for exit.
    let mut output = tempfile::tempfile_in(env!("CARGO_TARGET_TMPDIR"))?;
    let mut command = Command::new("/bin/ps");
    command
        .args([
            "-ax", "-o", "pid=", "-o", "ppid=", "-o", "pgid=", "-o", "stat=", "-o", "lstart=",
        ])
        .env_clear()
        .envs([("LC_ALL", "C"), ("TZ", "UTC")])
        .stdout(output.try_clone()?);
    let deadline = deadline.min(Instant::now() + HTTP_TIMEOUT);
    let result = (|| {
        let status = run_helper(command, "/bin/ps", deadline)?;
        if !status.success() {
            return Err(io::Error::other(format!("/bin/ps exited {status}")));
        }
        let mut snapshot = String::new();
        output.rewind()?;
        output.read_to_string(&mut snapshot)?;
        snapshot
            .lines()
            .filter(|line| matches!(line.split_ascii_whitespace().next(), Some(pid) if pid != "0"))
            .map(|line| {
                ProcessRow::parse(line).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid process row: {line}"),
                    )
                })
            })
            .collect()
    })();
    let closed = close_file(output);
    result.and_then(|snapshot| closed.map(|()| snapshot))
}

fn send_signal(signal: &str, targets: &[String], deadline: Instant) -> io::Result<ExitStatus> {
    let action = format!("/bin/kill {signal} {}", targets.join(" "));
    let mut command = Command::new("/bin/kill");
    command.args([signal, "--"]).args(targets);
    run_helper(command, &action, deadline)
}

fn run_helper(mut command: Command, action: &str, deadline: Instant) -> io::Result<ExitStatus> {
    if Instant::now() >= deadline {
        return Err(timed_out(format!("{action} timed out")));
    }
    command.stdin(Stdio::null()).stderr(Stdio::null());
    let mut child = command.spawn()?;
    if let Some(status) = wait_for_exit(&mut child, deadline)? {
        return Ok(status);
    }
    child.kill()?;
    let status = wait_for_exit(&mut child, Instant::now() + HTTP_TIMEOUT)?;
    let detail = if status.is_some() {
        "timed out"
    } else {
        "did not terminate"
    };
    Err(timed_out(format!("{action} {detail}")))
}

fn wait_for_exit(child: &mut Child, deadline: Instant) -> io::Result<Option<ExitStatus>> {
    loop {
        let status = child.try_wait()?;
        if status.is_some() || Instant::now() >= deadline {
            return Ok(status);
        }
        sleep_until(deadline, REAP_POLL);
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(-1)
}

fn sleep_until(deadline: Instant, max: Duration) {
    thread::sleep(deadline.saturating_duration_since(Instant::now()).min(max));
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}
