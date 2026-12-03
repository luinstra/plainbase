//! Port of `server/src/test/kotlin/com/plainbase/ServerHomeCliTest.kt`.
//! Exercises the real working-directory and environment entry points with disposable state.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Request, StatusCode};
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use plainbase_domain::compat;
use plainbase_fs::close_file;
use tokio::net::TcpStream;
use tokio::runtime::Builder;
use tokio::time::timeout;

const DURABLE_THEME: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/durable-theme.css"
));
const LEGACY_THEME: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/legacy-theme.css"
));
const BOOT_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/boot.toml"
));
const BOOT_ROOTS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/roots.toml"
));
const GIT_DISABLED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/git-disabled.toml"
));
const MALFORMED_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/malformed.toml"
));
const EXPLICIT_CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_home_cli/explicit.toml"
));

#[test]
fn unreadable_implicit_state_exits_one_without_creating_state() -> io::Result<()> {
    with_home_fixture(|base| {
        let state = base.join("home/.plainbase");
        fs::create_dir_all(&state)?;
        fs::create_dir(base.join("content"))?;
        let permissions = state.metadata()?.permissions();
        fs::set_permissions(&state, fs::Permissions::from_mode(0o000))?;
        let result = command(base, &["serve"], &[]);
        fs::set_permissions(&state, permissions)?;
        let (status, diagnostic) = result?;
        assert_eq!(status, 1, "{diagnostic}");
        assert!(fs::read_dir(&state)?.next().transpose()?.is_none());
        Ok(())
    })
}

#[test]
fn legacy_state_refuses_before_creating_home_state() -> io::Result<()> {
    with_home_fixture(|base| {
        let old = base.join("data");
        fs::create_dir(&old)?;
        write_fixture(&old.join("custom.css"), DURABLE_THEME)?;
        let home = base.join("home");
        let data = home.join(".plainbase");
        let extra = base.join("extra");
        let commands = [
            &["serve"][..],
            &[],
            &["admin"],
            &["adopt"],
            &["reindex"],
            &["root", "list"],
            &["root", "add", "extra", path_text(&extra)?],
            &["root", "remove", "extra"],
        ];
        for args in commands {
            let (status, diagnostic) = command(base, args, &[])?;
            let clue = format!("{args:?}: {diagnostic}");
            assert_eq!(status, 1, "{clue}");
            let prefix = if args == ["root", "list"] {
                "root list"
            } else {
                args.first().copied().unwrap_or("serve")
            };
            assert!(
                diagnostic.contains(&format!("{prefix}: Legacy state")),
                "{clue}"
            );
            assert!(diagnostic.contains("absolute DATA_DIR"), "{clue}");
            assert!(diagnostic.contains(path_text(&old)?), "{clue}");
            assert!(diagnostic.contains(path_text(&data)?), "{clue}");
            assert!(
                diagnostic.contains(
                    "https://github.com/luinstra/plainbase/blob/main/docs/operating-plainbase.md"
                ),
                "{clue}"
            );
            assert!(!diagnostic.contains("Exception"), "{clue}");
            assert!(!home.exists(), "{clue}");
            let entries = fs::read_dir(&old)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            assert_eq!(entries, ["custom.css"], "{clue}");
        }
        Ok(())
    })
}

#[test]
fn serve_and_no_subcommand_boot_using_distinguishable_home_config() -> io::Result<()> {
    with_home_fixture(|base| {
        let content = base.join("content");
        let extra = base.join("extra");
        let data = base.join("home/.plainbase");
        fs::create_dir(&content)?;
        fs::create_dir(&extra)?;
        fs::create_dir_all(&data)?;
        // Hex keeps the fixture's suffix distinct in a lowercase root name for the health assertion.
        let suffix = base
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix("pb-home-cli"))
            .ok_or_else(|| io::Error::other("HOME fixture has no generated suffix"))?;
        let mut root_name = String::from("home-");
        for byte in suffix.bytes() {
            write!(root_name, "{byte:02x}").expect("writing to a String is infallible");
        }
        let config = BOOT_CONFIG.replace("@CONTENT@", &toml_string(path_text(&content)?)?);
        let roots = BOOT_ROOTS
            .replace("@ROOT@", &toml_string(&root_name)?)
            .replace("@EXTRA@", &toml_string(path_text(&extra)?)?);
        write_fixture(&data.join("plainbase.toml"), &config)?;
        write_fixture(&data.join("roots.toml"), &roots)?;

        for args in [&["serve"][..], &[]] {
            with_child(base, args, &[("CONTENT_DIR", None)], |process, log| {
                let deadline = Instant::now() + Duration::from_secs(25);
                let mut health = None;
                while Instant::now() < deadline && health.is_none() {
                    let output = fs::read_to_string(log)?;
                    assert!(process.is_alive()?, "exited before health: {output}");
                    // Use the child's port-zero binding without reserving a port in the test.
                    health = bound_endpoint(&output).and_then(read_health);
                    if health.is_none() {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                let output = fs::read_to_string(log)?;
                let clue = format!("health deadline or child exit: {output}");
                assert!(process.is_alive()?, "{clue}");
                assert!(health.expect(&clue).contains(&root_name), "{clue}");
                assert!(data.join("plainbase.db").is_file());
                assert!(!base.join("data").exists());
                Ok(())
            })?;
        }
        Ok(())
    })
}

#[test]
fn root_list_add_and_remove_share_home_managed_config() -> io::Result<()> {
    with_home_fixture(|base| {
        fs::create_dir(base.join("content"))?;
        let extra = base.join("extra");
        fs::create_dir(&extra)?;
        let data = base.join("home/.plainbase");
        fs::create_dir_all(&data)?;
        write_fixture(&data.join("plainbase.toml"), GIT_DISABLED)?;
        assert_eq!(command(base, &["root", "list"], &[])?.0, 0);
        let (status, diagnostic) =
            command(base, &["root", "add", "extra", path_text(&extra)?], &[])?;
        assert_eq!(status, 0, "{diagnostic}");
        let roots = data.join("roots.toml");
        assert!(roots.is_file());
        let (status, diagnostic) = command(base, &["root", "list"], &[])?;
        assert_eq!(status, 0, "{diagnostic}");
        assert!(
            compat::lines(&diagnostic)
                .any(|line| line.starts_with("extra") && line.contains("roots.toml")),
            "{diagnostic}"
        );
        let (status, diagnostic) = command(base, &["root", "remove", "extra"], &[])?;
        assert_eq!(status, 0, "{diagnostic}");
        assert!(!roots.exists());
        assert!(!base.join("data").exists());
        Ok(())
    })
}

#[test]
fn admin_adopt_and_reindex_select_malformed_home_hocon_before_mutation() -> io::Result<()> {
    with_home_fixture(|base| {
        let data = base.join("home/.plainbase");
        fs::create_dir_all(&data)?;
        let config = data.join("plainbase.toml");
        write_fixture(&config, MALFORMED_CONFIG)?;
        for verb in ["admin", "adopt", "reindex"] {
            let (status, diagnostic) = command(base, &[verb], &[])?;
            assert_eq!(status, 1, "{diagnostic}");
            assert!(diagnostic.contains(&format!("{verb}:")), "{diagnostic}");
            assert!(diagnostic.contains(path_text(&config)?), "{diagnostic}");
            assert!(!data.join("plainbase.db").exists(), "{diagnostic}");
            assert!(!data.join("plainbase.lock").exists(), "{diagnostic}");
            assert!(!base.join("data").exists(), "{diagnostic}");
        }
        Ok(())
    })
}

#[test]
fn explicit_data_dir_operates_with_home_absent_and_bypasses_legacy_evidence() -> io::Result<()> {
    with_home_fixture(|base| {
        let old = base.join("data");
        fs::create_dir(&old)?;
        write_fixture(&old.join("custom.css"), LEGACY_THEME)?;
        let selected = base.join("explicit");
        fs::create_dir(&selected)?;
        write_fixture(&selected.join("plainbase.toml"), EXPLICIT_CONFIG)?;
        let (status, diagnostic) = command(
            base,
            &["root", "list"],
            &[
                ("HOME", None),
                ("DATA_DIR", Some(selected.as_os_str())),
                ("CONTENT_DIR", None),
            ],
        )?;
        assert_eq!(status, 0, "{diagnostic}");
        assert!(
            diagnostic.contains(path_text(&base.join("explicit-content"))?),
            "{diagnostic}"
        );
        assert!(!base.join("home").exists(), "{diagnostic}");
        Ok(())
    })
}

#[test]
fn missing_home_and_blank_data_dir_use_concise_prelock_root_errors() -> io::Result<()> {
    with_home_fixture(|base| {
        let extra = base.join("extra");
        for env_override in [("HOME", None), ("DATA_DIR", Some(OsStr::new(" \t ")))] {
            let (status, diagnostic) = command(
                base,
                &["root", "add", "extra", path_text(&extra)?],
                &[env_override],
            )?;
            assert_eq!(status, 1, "{diagnostic}");
            assert!(diagnostic.starts_with("root:"), "{diagnostic}");
            assert!(!diagnostic.contains("Exception"), "{diagnostic}");
            assert!(!base.join("home").exists(), "{diagnostic}");
            assert!(!base.join("data").exists(), "{diagnostic}");
        }
        Ok(())
    })
}

fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    let written = file.write_all(text.as_bytes());
    written.and(close_file(file))
}

fn path_text(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| io::Error::other(format!("fixture path is not UTF-8: {}", path.display())))
}

fn toml_string(value: &str) -> io::Result<String> {
    // JSON string escapes also work in TOML, which additionally requires escaping DEL.
    Ok(serde_json::to_string(value)?.replace('\u{7f}', "\\u007F"))
}

pub fn with_home_fixture<T>(run: impl FnOnce(&Path) -> io::Result<T>) -> io::Result<T> {
    let fixture = tempfile::Builder::new().prefix("pb-home-cli").tempdir()?;
    run(&std::path::absolute(fixture.path())?)
}

pub fn command(
    base: &Path,
    args: &[&str],
    overrides: &[(&str, Option<&OsStr>)],
) -> io::Result<(i32, String)> {
    with_child(base, args, overrides, |child, log| {
        let status = child.wait_for_exit(Duration::from_secs(20))?;
        let output = fs::read_to_string(log)?;
        let status = status.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("child timed out: {output}"),
            )
        })?;
        let code = status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal))
            .ok_or_else(|| io::Error::other(format!("child had no exit status: {status}")))?;
        Ok((code, output))
    })
}

pub fn with_child<T>(
    base: &Path,
    args: &[&str],
    overrides: &[(&str, Option<&OsStr>)],
    run: impl FnOnce(&mut HomeChild, &Path) -> io::Result<T>,
) -> io::Result<T> {
    let (capture, log) = tempfile::Builder::new()
        .prefix("child-")
        .suffix(".log")
        .tempfile_in(base)?
        .into_parts();
    let mut command = Command::new(env!("CARGO_BIN_EXE_plainbase"));
    command
        .current_dir(base)
        .args(args)
        .env_clear()
        .env("HOME", base.join("home"))
        .env("CONTENT_DIR", base.join("content"));
    for &(key, value) in overrides {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    // One file description preserves the order of writes to both output channels.
    let process = command
        .stdin(Stdio::null())
        .stdout(capture.try_clone()?)
        .stderr(capture)
        .spawn()?;
    drop(command);
    let mut child = HomeChild(process);
    let result = run(&mut child, &log);
    child.close().and(result)
}

#[derive(Debug)]
pub struct HomeChild(Child);

impl HomeChild {
    pub fn is_alive(&mut self) -> io::Result<bool> {
        Ok(self.0.try_wait()?.is_none())
    }

    fn wait_for_exit(&mut self, timeout: Duration) -> io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            let status = self.0.try_wait()?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            if status.is_some() || remaining.is_zero() {
                return Ok(status);
            }
            thread::sleep(remaining.min(Duration::from_millis(25)));
        }
    }

    fn close(&mut self) -> io::Result<()> {
        if self.is_alive()? {
            // The child cannot be reaped by another caller between checking and signalling it.
            let pid = self.0.id().to_string();
            let _ = Command::new("/bin/kill")
                .args(["-TERM", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if self.wait_for_exit(Duration::from_secs(15))?.is_none() {
                self.0.kill()?;
                if self.wait_for_exit(Duration::from_secs(5))?.is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "owned child did not terminate",
                    ));
                }
            }
        }
        Ok(())
    }
}

impl Drop for HomeChild {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[must_use]
pub fn bound_endpoint(output: &str) -> Option<u32> {
    const PREFIX: &str = "Responding at http://127.0.0.1:";
    output.match_indices(PREFIX).find_map(|(start, _)| {
        let rest = &output[start + PREFIX.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=5).contains(&digits) || rest.starts_with('0') {
            return None;
        }
        // The startup marker ends at the end of the log or at ASCII whitespace.
        if rest
            .as_bytes()
            .get(digits)
            .is_some_and(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\x0B' | b'\x0C' | b'\r'))
        {
            return None;
        }
        rest[..digits].parse().ok()
    })
}

#[must_use]
pub fn read_health(port: u32) -> Option<String> {
    const HTTP_TIMEOUT: Duration = Duration::from_millis(500);
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, u16::try_from(port).ok()?));
    let runtime = Builder::new_current_thread().enable_all().build().ok()?;
    runtime.block_on(async {
        let socket = timeout(HTTP_TIMEOUT, TcpStream::connect(address))
            .await
            .ok()?
            .ok()?;
        timeout(HTTP_TIMEOUT, async {
            let (mut send, connection) =
                hyper::client::conn::http1::handshake(TokioIo::new(socket))
                    .await
                    .ok()?;
            let request = Request::get("/healthz")
                .header(http::header::HOST, address.to_string())
                .header(http::header::CONNECTION, "close")
                .body(Empty::<Bytes>::new())
                .ok()?;
            let response = async {
                let response = send.send_request(request).await.ok()?;
                if response.status() != StatusCode::OK {
                    return None;
                }
                let body = response.into_body().collect().await.ok()?.to_bytes();
                Some(compat::decode_to_string(&body))
            };
            tokio::pin!(response, connection);
            tokio::select! {
                biased;
                result = &mut response => result,
                finished = &mut connection => {
                    finished.ok()?;
                    response.await
                }
            }
        })
        .await
        .ok()
        .flatten()
    })
}
