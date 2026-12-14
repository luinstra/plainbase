//! Real-process provisioning: symlinked state paths, and legacy root commands while another owner holds the lock.

use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::time::Duration;

use plainbase_fs::{DataDirLock, Marker};
use tempfile::TempDir;

#[path = "support/child.rs"]
mod child;

#[test]
fn real_serve_and_provision_name_unsupported_fresh_final_symlinks_without_changing_empty_targets()
-> io::Result<()> {
    let (_fixture, base) = provision_cli_fixture()?;
    let home = base.join("home");
    let target = base.join("target");
    fs::create_dir(&home)?;
    fs::create_dir(base.join("content"))?;
    fs::create_dir(&target)?;
    let state = home.join(".plainbase");
    symlink(&target, &state)?;

    // An implicit ordinary installation follows the link and finds content relative to the launch directory.
    let mut command = child::plainbase(&base);
    command
        .arg("serve")
        .env("HOME", &home)
        .env("PLAINBASE_PORT", "0");
    let mut service = child::CliChild::spawn(command, &base)?;
    service.await_responding(Duration::from_secs(30))?;
    assert!(target.join("plainbase.lock").is_file());
    assert!(target.join("plainbase.db").is_file());

    service.terminate()?;
    let output = service.wait(Duration::from_secs(10))?;
    assert_eq!(
        output.status.code(),
        Some(143),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    DataDirLock::try_acquire(&target, Marker::DataDir)?
        .expect("serve released the state lock")
        .release()?;
    assert_eq!(fs::read_link(state)?, target);
    Ok(())
}

#[test]
fn real_legacy_root_commands_stage_while_another_owner_retains_plainbase_lock() -> io::Result<()> {
    let (_fixture, base) = provision_cli_fixture()?;
    let state = base.join("state");
    let content = base.join("content");
    let extra = base.join("extra");
    fs::create_dir(&state)?;
    fs::create_dir(&content)?;
    fs::create_dir(&extra)?;

    let lock = DataDirLock::try_acquire(&state, Marker::DataDir)?.expect("hold the state lock");
    let add = [
        "root".as_ref(),
        "add".as_ref(),
        "extra".as_ref(),
        extra.as_os_str(),
    ];
    let remove = ["root".as_ref(), "remove".as_ref(), "extra".as_ref()];
    for args in [add.as_slice(), remove.as_slice()] {
        let mut command = child::plainbase(&base);
        command
            .args(args)
            .env("DATA_DIR", &state)
            .env("CONTENT_DIR", &content)
            .env("PLAINBASE_GIT_ENABLED", "false");
        let output = child::CliChild::spawn(command, &base)?.wait(Duration::from_secs(30))?;
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    lock.release()?;
    assert!(!state.join("plainbase.db").try_exists()?);
    Ok(())
}

fn provision_cli_fixture() -> io::Result<(TempDir, PathBuf)> {
    let fixture = tempfile::Builder::new()
        .prefix("pb-provision-cli")
        .tempdir()?;
    let base = fixture.path().canonicalize()?;
    Ok((fixture, base))
}
