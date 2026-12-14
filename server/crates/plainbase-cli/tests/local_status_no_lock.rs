//! Serve refuses while another process holds the DATA_DIR lock, and starts once it is released.

use std::fs;
use std::io;
use std::time::Duration;

use plainbase_fs::{DataDirLock, Marker};

#[path = "support/child.rs"]
mod child;

#[test]
fn held_actual_missing_discovery_decision_permits_ordinary_serve_while_exclusive_probe_control_prevents_it()
-> io::Result<()> {
    let fixture = tempfile::Builder::new()
        .prefix("pb-no-lock-")
        .tempdir_in("/tmp")?;
    let base = fixture.path().canonicalize()?;
    let state = base.join("state");
    fs::create_dir(&state)?;
    fs::create_dir(base.join("content"))?;

    let start = || {
        let mut command = child::plainbase(&base);
        command
            .arg("serve")
            .env("HOME", &base)
            .env("DATA_DIR", &state)
            .env("TMPDIR", &base)
            .env("PLAINBASE_PORT", "0")
            .env("PLAINBASE_GIT_ENABLED", "false");
        child::CliChild::spawn(command, &base)
    };

    // The parent owns the lifetime lock in a different process from both serve attempts.
    let lock = DataDirLock::try_acquire(&state, Marker::DataDir)?.expect("hold the state lock");
    let blocked = start()?.wait(Duration::from_secs(15))?;
    let stderr = String::from_utf8_lossy(&blocked.stderr);
    assert_eq!(blocked.status.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains("another Plainbase process is holding"),
        "{stderr}"
    );
    lock.release()?;

    let mut service = start()?;
    service.await_responding(Duration::from_secs(30))?;
    service.terminate()?;
    service.wait(Duration::from_secs(10))?;
    Ok(())
}
