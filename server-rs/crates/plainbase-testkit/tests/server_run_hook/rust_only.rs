use super::*;
use plainbase_domain::discussion::EntryName;
use plainbase_fs::{DataDirLock, Marker};
use rustix::fs::{Mode, OFlags, open};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{PermissionsExt, symlink};

use crate::git_oracle::GitOracle;
use crate::support::hook_child::{dirty_stage, published_discussion};

const GIT_SHIM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/hold-write-git.sh"
));
const BOOT_GIT_SHIM: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/hold-boot-git.sh"
));
const DISCUSSION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/server_run_hook/held-discussion.json"
));
const PAGE_PATH: &str = "docs/held.md";
const IO_LIMIT: Duration = Duration::from_secs(5);

#[test]
fn sigterm_during_boot_exits_143_kills_git_and_skips_the_close_receipts() -> HookResult<()> {
    exercise_boot_git("boot-git")?;
    Ok(())
}

#[test]
fn sigterm_during_the_git_startup_gate_exits_without_a_failure_diagnostic() -> HookResult<()> {
    let stderr = exercise_boot_git("boot-git-gate")?;
    assert!(
        !stderr
            .lines()
            .any(|line| line.starts_with("serve:") || line.contains(" ERROR ")),
        "boot signal emitted a failure diagnostic\n{stderr}"
    );
    Ok(())
}

fn exercise_boot_git(scenario: &str) -> HookResult<String> {
    with_parent_watchdog(|watchdog| {
        let fixture = HookFixture::new("plainbase-boot-git")?;
        let base = fixture.base.path();
        let bin = base.join("bin");
        fs::create_dir(&bin)?;
        let git = bin.join("git");
        assert_eq!(BOOT_GIT_SHIM.lines().count(), 5);
        write_file(&git, BOOT_GIT_SHIM.as_bytes())?;
        fs::set_permissions(&git, fs::Permissions::from_mode(0o700))?;

        let lifetime = base.join("git-lifetime");
        let status = Command::new("/usr/bin/mkfifo").arg(&lifetime).status()?;
        if !status.success() {
            return Err(
                io::Error::other(format!("could not create Git lifetime pipe: {status}")).into(),
            );
        }
        let mut lifetime = File::from(open(
            &lifetime,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);

        let arm = base.join("armed");
        let mut markers = vec![("--hook", arm.as_path())];
        if scenario == "boot-git" {
            markers.push(("--boot-git", base));
        }
        let mut command = fixture.child_command(0, scenario, &markers)?;
        command.env("PATH", bin);
        let mut child = HookRunningChild::launch(command, watchdog, 0)?;
        child.await_marker(&base.join("git-started"), "boot Git start")?;
        let mut byte = [0];
        assert!(
            matches!(lifetime.read(&mut byte), Err(error) if error.kind() == io::ErrorKind::WouldBlock)
        );

        child.send_signal(Signal::TERM)?;
        child.await_exit(IO_LIMIT)?;
        finish_hook_probe(&mut child)?;
        let observation = child.snapshot();
        assert_eq!(
            child.reaped.and_then(|status| status.code()),
            Some(143),
            "{}",
            child.diagnostics()
        );
        let stderr = observation.stderr_text();

        // The writer stays open across exec. EOF witnesses Git's exit even if its PID is still a zombie.
        let deadline = Instant::now() + IO_LIMIT;
        loop {
            match lifetime.read(&mut byte) {
                Ok(0) => break,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        sleep_until(deadline, POLL),
                        "boot Git retained its lifetime pipe\n{stderr}"
                    );
                }
                result => panic!("unexpected bytes or error from Git lifetime pipe: {result:?}"),
            }
        }
        close_file(lifetime)?;
        let receipts = fs::read_to_string(&fixture.report);
        let armed = arm.try_exists()?;
        assert!(
            !stderr.contains("shutting down:")
                && matches!(&receipts, Err(error) if error.kind() == io::ErrorKind::NotFound)
                && !armed,
            "boot signal entered graceful shutdown: armed={armed}, receipts={receipts:?}\n{stderr}"
        );
        Ok(stderr)
    })
}

#[test]
fn loopback_insecure_http_override_logs_at_info_on_stderr() -> HookResult<()> {
    with_parent_watchdog(|watchdog| {
        let fixture = HookFixture::new("plainbase-loopback-log")?;
        // Stop later in boot so the log witness requires neither a watcher nor a listener.
        fs::create_dir(fixture.data.join("plainbase.db"))?;
        let mut command = fixture.child_command(0, "loopback-log", &[])?;
        command.env("PLAINBASE_INSECURE_HTTP", "true");
        let mut child = HookRunningChild::launch(command, watchdog, 0)?;
        child.await_exit(IO_LIMIT)?;
        finish_hook_probe(&mut child)?;
        let stderr = child.snapshot().stderr_text();
        let message = "PLAINBASE_INSECURE_HTTP set but the bind is loopback (127.0.0.1) - the override is redundant here (loopback HTTP is always allowed)";
        assert!(
            stderr
                .lines()
                .any(|line| line.contains(" INFO ") && line.ends_with(message)),
            "{stderr}"
        );
        Ok(())
    })
}

fn finish_hook_probe(child: &mut HookRunningChild) -> HookResult<()> {
    let deadline = Instant::now() + STREAM_DEADLINE;
    while !child.streams_finished() {
        if !sleep_until(deadline, POLL) {
            return Err(timed_out("hook probe output did not reach EOF").into());
        }
    }
    // These probes launch no descendants in the hook's own process group.
    child.close_probe()
}

#[test]
fn shutdown_joins_the_held_page_git_commit_before_app_database_close() -> HookResult<()> {
    with_parent_watchdog(|watchdog| exercise(watchdog, HeldWrite::Page))
}

#[test]
fn shutdown_joins_the_held_discussion_git_commit_before_app_database_close() -> HookResult<()> {
    with_parent_watchdog(|watchdog| exercise(watchdog, HeldWrite::Discussion))
}

#[derive(Clone, Copy, Debug)]
enum HeldWrite {
    Page,
    Discussion,
}

fn exercise(watchdog: ParentWatchdog, operation: HeldWrite) -> HookResult<()> {
    let fixture = HookFixture::new("plainbase-held-git-write")?;
    let base = fixture.base.path();
    let page = fixture.content.join(PAGE_PATH);
    assert_eq!(HELD_PAGE.lines().count(), 8);
    let render = |body| {
        HELD_PAGE
            .replace("{id}", HELD_PAGE_ID)
            .replace("{body}", body)
    };
    fs::create_dir(fixture.content.join("docs"))?;
    write_file(&page, render("Original.").as_bytes())?;

    seed_repository(&fixture)?;
    let oracle = GitOracle::open(&fixture.content);
    let initial = oracle.commit("HEAD");
    let git = resolved_git()?;
    let bin = base.join("bin");
    fs::create_dir(&bin)?;
    fs::create_dir(base.join("real"))?;
    // The Git executor clears its environment. The shim locates the real Git and the hold via its own path.
    symlink(git, base.join("real/git"))?;
    let shim = bin.join("git");
    write_file(&shim, GIT_SHIM.as_bytes())?;
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o700))?;

    let arm = base.join("git-arm");
    let entered = base.join("git-entered");
    let release = base.join("git-release");
    let shutdown = base.join("shutdown-entered");
    let close_facts = base.join("git-close-facts");
    let token = base.join("token");
    let kind = match operation {
        HeldWrite::Page => "save",
        HeldWrite::Discussion => "discussion",
    };
    let mut command = fixture.child_command(
        0,
        "git-write",
        &[
            ("--git-write", Path::new(kind)),
            ("--token", &token),
            ("--shutdown-entered", &shutdown),
            ("--git-close-facts", &close_facts),
        ],
    )?;
    command.env(
        "PATH",
        env::join_paths(
            std::iter::once(bin).chain(env::split_paths(&fixture.environment["PATH"])),
        )?,
    );
    let mut child = HookRunningChild::launch(command, watchdog, 0)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| -> HookResult<()> {
        let port = child.await_bound_port(&fixture.bound_port)?;
        child.await_health(port)?;
        let authorization = format!("Bearer {}", fs::read_to_string(&token)?);
        let route = format!("/api/v1/pages/{HELD_PAGE_ID}");
        let get = HookHttp::new(IO_LIMIT)?.request(
            port,
            IO_LIMIT,
            Request::get(&route)
                .header(header::AUTHORIZATION, &authorization)
                .body(Bytes::new())?,
        )?;
        assert_eq!(get.status, 200);
        let etag = get.headers[header::ETAG].to_str()?;
        let updated = render("Written after the held Git commit.");
        assert_eq!(DISCUSSION.lines().count(), 1);
        let discussion = DISCUSSION.replace("{hash}", etag.trim_matches('"'));
        if matches!(operation, HeldWrite::Discussion) {
            assert_eq!(published_discussion(&fixture.data)?, None);
        }
        write_parent_marker(&arm)?;

        let mut socket = BlockingTcpStream::connect_timeout(
            &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            IO_LIMIT,
        )?;
        socket.set_read_timeout(Some(IO_LIMIT))?;
        socket.set_write_timeout(Some(IO_LIMIT))?;
        let (method, target, media_type, body, expected_status) = match operation {
            HeldWrite::Page => ("PUT", route, "text/markdown", &updated, "HTTP/1.1 200 "),
            HeldWrite::Discussion => (
                "POST",
                format!("{route}/discussions"),
                "application/json",
                &discussion,
                "HTTP/1.1 201 ",
            ),
        };
        write!(
            socket,
            "{method} {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {authorization}\r\nIf-Match: {etag}\r\nContent-Type: {media_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )?;
        child.await_marker(&entered, "held git commit")?;
        assert_eq!(oracle.resolve("HEAD").as_deref(), Some(initial.id.as_str()));
        if matches!(operation, HeldWrite::Page) {
            assert_eq!(dirty_stage(&fixture.data)?.as_deref(), Some("WRITING"));
        }

        child.send_signal(Signal::TERM)?;
        child.await_marker(&shutdown, "HTTP shutdown entry")?;
        write_parent_marker(&release)?;
        child.await_exit(SHUTDOWN_DEADLINE)?;

        let facts = read_key_value(&close_facts)?;
        assert_eq!(
            facts["admitted_count"], "0",
            "app DB close entry: {facts:?}"
        );
        let mut response = String::new();
        BufReader::new(socket).take(512).read_line(&mut response)?;
        assert!(response.starts_with(expected_status), "{response:?}");
        assert_eq!(child.snapshot().exit_code, 143, "{}", child.diagnostics());

        let landed = oracle.commit("HEAD");
        assert_eq!(landed.parents, [initial.id]);
        match operation {
            HeldWrite::Page => {
                assert_eq!(facts["dirty_stage"], "none");
                assert_eq!(dirty_stage(&fixture.data)?, None);
                assert_eq!(
                    oracle.blob_bytes(&landed, PAGE_PATH).as_deref(),
                    Some(updated.as_bytes())
                );
            }
            HeldWrite::Discussion => {
                let id = &facts["published_id"];
                assert_ne!(id, "none", "discussion was unpublished at app DB close");
                assert_eq!(published_discussion(&fixture.data)?.as_ref(), Some(id));
                let marker = format!(
                    ".plainbase/discussions/{id}/{}",
                    EntryName::Marker.file_name()
                );
                let committed = oracle.blob_bytes(&landed, &marker).ok_or_else(|| {
                    io::Error::other("discussion marker missing from the landed commit")
                })?;
                assert_eq!(committed, fs::read(fixture.content.join(marker))?);
            }
        }
        let lock = DataDirLock::try_acquire(&fixture.data, Marker::DataDir)?
            .ok_or_else(|| io::Error::other("shutdown retained the data directory lock"))?;
        lock.release()?;
        Ok(())
    }));
    let mut cleanup = IdentitySafeFailureAccumulator::default();
    if !release.exists() {
        cleanup.add(
            write_parent_marker(&release)
                .err()
                .map(|error| Arc::new(error) as _),
        );
    }
    cleanup.add(child.close().err().map(Into::into));
    cleanup.add(
        fixture
            .cleanup(
                child.is_quiescent(),
                TREE_CLEANUP,
                "held Git fixture retained",
            )
            .err()
            .map(|error| Arc::new(error) as _),
    );
    finish_fixture(outcome, cleanup)
}

fn seed_repository(fixture: &HookFixture) -> HookResult<()> {
    for args in [
        &["init", "--quiet"][..],
        &["add", "--", PAGE_PATH][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "--quiet",
            "-m",
            "Seed content",
        ][..],
    ] {
        let output = Command::new(resolved_git()?)
            .args(args)
            .current_dir(&fixture.content)
            .env_clear()
            .envs(&fixture.environment)
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "could not seed Git repository: {}",
                compat::decode_to_string(&output.stderr)
            ))
            .into());
        }
    }
    Ok(())
}
