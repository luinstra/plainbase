use super::*;
use std::net::SocketAddr;
use std::os::unix::process::ExitStatusExt;

use plainbase_cli::run_owned_server;
use plainbase_lifecycle::CleanupDomain;

pub(super) const INHERIT_IGNORED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/serve_child_process/inherit-ignored.sh"
));
const DRAINED_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/serve_child_process/drained-page.md"
));

#[test]
fn admin_mint_token_checks_the_data_lock_before_its_missing_label() -> io::Result<()> {
    let mut lock = None;
    let mut child = ServeChild::spawn(&["admin", "mint-token"], true, None, |data| {
        lock = Some(
            DataDirLock::try_acquire(data, Marker::DataDir)?
                .ok_or_else(|| io::Error::other("fixture data directory was already locked"))?,
        );
        Ok(())
    })?;
    assert_exit(&mut child, 1)?;
    assert!(child.stdout_tail().is_empty());
    assert_eq!(
        child.stderr(),
        format!(
            "admin mint-token: a Plainbase server is holding {} \u{2014} stop it before running this command\n",
            child.data.display()
        )
    );
    lock.expect("fixture preparation acquired the lock")
        .release()?;
    child.close()
}

#[test]
fn serve_ignores_an_extra_argument_and_answers_healthz() -> io::Result<()> {
    let mut child = ServeChild::spawn(&["serve", "extra"], true, None, |_| Ok(()))?;
    assert_healthy(child.normal_port()?)?;
    signal_owned_child(&mut child.process)?;
    finish_signal(child, 143)
}

#[test]
fn healthy_serve_exits_by_code_130_after_sigint() -> io::Result<()> {
    signal_exit("INT", 130)
}

#[test]
fn healthy_serve_exits_by_code_129_after_sighup() -> io::Result<()> {
    signal_exit("HUP", 129)
}

#[test]
fn serve_survives_inherited_ignored_sigint() -> io::Result<()> {
    inherited_ignored("INT", "TERM", 143)
}

#[test]
fn serve_survives_inherited_ignored_sighup() -> io::Result<()> {
    inherited_ignored("HUP", "TERM", 143)
}

#[test]
fn serve_survives_inherited_ignored_sigterm() -> io::Result<()> {
    inherited_ignored("TERM", "INT", 130)
}

#[test]
fn second_sigterm_waits_for_the_admitted_write_and_exits_143() -> io::Result<()> {
    let mut child = ServeChild::new()?;
    let port = child.normal_port()?;
    let path = format!("/api/v1/pages/{PAGE_ID}");
    let get = raw_http(port, "GET", &path, None)?;
    assert!(get.starts_with("HTTP/1.1 200 "), "{get}");
    let etag = get
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find_map(|(key, value)| key.eq_ignore_ascii_case("etag").then_some(value))
        .ok_or_else(|| io::Error::other(format!("response lacks ETag: {get}")))?;
    let page = child.content.join("readme.md");
    let original = fs::read(&page)?;
    assert_eq!(DRAINED_PAGE.lines().count(), 8);
    let updated = DRAINED_PAGE.replace("{id}", PAGE_ID);
    let mut socket =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), CLEANUP_WAIT)?;
    socket.set_read_timeout(Some(CLEANUP_WAIT))?;
    socket.set_write_timeout(Some(CLEANUP_WAIT))?;
    write!(
        socket,
        "PUT {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nIf-Match: {etag}\r\nContent-Type: text/markdown\r\nContent-Length: {}\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n",
        updated.len()
    )?;
    let mut response = BufReader::new(socket);
    let mut interim = String::new();
    response.by_ref().take(128).read_line(&mut interim)?;
    assert!(interim.starts_with("HTTP/1.1 100 "), "{interim:?}");
    interim.clear();
    response.by_ref().take(128).read_line(&mut interim)?;
    assert_eq!(interim, "\r\n");

    signal_owned_child(&mut child.process)?;
    let deadline = Instant::now() + CLEANUP_WAIT;
    while !child.stderr().contains("shutting down:") {
        if child.process.try_wait()?.is_some() || Instant::now() >= deadline {
            return Err(io::Error::other(format!(
                "drain did not start: {}",
                child.stderr()
            )));
        }
        thread::sleep(POLL);
    }
    signal_owned_child(&mut child.process)?;
    assert!(poll_exit(&mut child.process, Duration::from_millis(200))?.is_none());
    assert!(DataDirLock::try_acquire(&child.data, Marker::DataDir)?.is_none());
    assert_eq!(fs::read(&page)?, original);

    response.get_mut().write_all(updated.as_bytes())?;
    let mut saved = String::new();
    response.take(512).read_line(&mut saved)?;
    assert!(saved.starts_with("HTTP/1.1 200 "), "{saved:?}");
    assert_eq!(fs::read(page)?, updated.as_bytes());
    finish_signal(child, 143)
}

#[test]
fn closed_stderr_keeps_the_exit_code_for_a_construction_failure() -> io::Result<()> {
    for read_stderr in [true, false] {
        let mut child = ServeChild::spawn(&["serve"], read_stderr, None, |data| {
            fs::create_dir(data.join("plainbase.db"))
        })?;
        assert_exit(&mut child, 1)?;
        if read_stderr {
            let stderr = child.stderr();
            assert!(stderr.contains("Construction:"), "{stderr}");
            assert!(stderr.contains("unable to open database file"), "{stderr}");
        }
        child.assert_lock_released()?;
        child.close()?;
    }
    Ok(())
}

#[test]
fn construction_report_does_not_panic_when_stderr_is_closed() -> io::Result<()> {
    let outcome = run_owned_server(|_, _| Err(io::Error::other("construction failed").into()));
    assert!(outcome.report.failed(CleanupDomain::Construction));
    let (reader, mut writer) = io::pipe()?;
    drop(reader);
    assert_eq!(
        writer.write_all(b"probe").unwrap_err().kind(),
        io::ErrorKind::BrokenPipe
    );
    // Call the real reporter outside the process boundary that catches its panics.
    outcome.report.write_to(writer)
}

fn signal_exit(signal: &str, code: i32) -> io::Result<()> {
    let mut child = ServeChild::new()?;
    assert_healthy(child.normal_port()?)?;
    send_signal(&mut child.process, signal)?;
    finish_signal(child, code)
}

fn inherited_ignored(ignored: &str, stop: &str, code: i32) -> io::Result<()> {
    assert_eq!(INHERIT_IGNORED.lines().count(), 3);
    let mut child = ServeChild::spawn(&["serve"], true, Some(ignored), |_| Ok(()))?;
    let port = child.normal_port()?;
    assert_healthy(port)?;
    send_signal(&mut child.process, ignored)?;
    assert!(poll_exit(&mut child.process, Duration::from_millis(200))?.is_none());
    assert_healthy(port)?;
    send_signal(&mut child.process, stop)?;
    finish_signal(child, code)
}

fn assert_healthy(port: u16) -> io::Result<()> {
    let health = raw_http(port, "GET", "/healthz", None)?;
    assert!(health.starts_with("HTTP/1.1 200 "), "{health}");
    Ok(())
}

fn assert_exit(child: &mut ServeChild, expected: i32) -> io::Result<()> {
    let status = child.wait_for_exit(EXIT_WAIT)?;
    child.join_readers()?;
    assert_eq!(status.signal(), None, "{}", child.stderr());
    assert_eq!(status.code(), Some(expected), "{}", child.stderr());
    Ok(())
}

fn finish_signal(mut child: ServeChild, code: i32) -> io::Result<()> {
    assert_exit(&mut child, code)?;
    let stderr = child.stderr();
    assert!(stderr.contains("shutdown complete"), "{stderr}");
    child.assert_lock_released()?;
    child.close()
}
