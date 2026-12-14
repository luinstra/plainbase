//! The shared script installer under fork load: no exec of a freshly installed script may fail with ETXTBSY.

#[path = "support/git_repo.rs"]
pub mod git_repo;

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

const SCRIPT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/script_install_stress/exit-zero.sh"
));
const ROUNDS: usize = 2000;
const FORKERS: usize = 4;
/// Linux's errno for an exec of a file some process still holds open for writing.
const ETXTBSY: i32 = 26;

/// Installs and immediately execs a fresh script `ROUNDS` times while `FORKERS` threads spawn `/usr/bin/true`, so any
/// writable descriptor the installer left in this process would be inherited by a sibling child and refuse the exec.
///
/// Ignored because it is slow and only meaningful on Linux: macOS never refuses such an exec, so it passes trivially
/// there. Run it with `cargo test -p plainbase-git --test script_install_stress -- --ignored --test-threads=1`.
#[test]
#[ignore = "slow fork-load stress, meaningful on Linux only: run with --ignored --test-threads=1"]
fn install_script_never_races_etxtbsy_under_fork_load() {
    let stop = Arc::new(AtomicBool::new(false));
    let forkers: Vec<_> = (0..FORKERS)
        .map(|_| {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    // A spawn that fails before forking would leave no load, so it fails the test.
                    Command::new("/usr/bin/true")
                        .status()
                        .expect("the fork load can spawn /usr/bin/true");
                }
            })
        })
        .collect();
    let directory = tempfile::tempdir().unwrap();
    let mut busy = 0;
    for round in 0..ROUNDS {
        let script = directory.path().join(format!("script-{round}"));
        git_repo::install_script(&script, SCRIPT);
        match Command::new(&script).output() {
            Ok(output) => assert!(
                output.status.success(),
                "round {round}: {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) if error.raw_os_error() == Some(ETXTBSY) => busy += 1,
            Err(error) => panic!("round {round}: {error}"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    for forker in forkers {
        forker.join().unwrap();
    }
    assert_eq!(busy, 0, "ETXTBSY in {busy} of {ROUNDS} execs");
}
