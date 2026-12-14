//! The working directory is process-wide, so this file holds a single test and Cargo runs it in its own process.

use std::fs;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use plainbase_cli::cli::{CommandStream, PathWire, PathsCommand, StreamPathsByteOutput};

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

fn capture() -> (Bytes, Bytes, StreamPathsByteOutput) {
    let out = Bytes::default();
    let err = Bytes::default();
    let output = StreamPathsByteOutput::new(
        CommandStream::new(out.clone()),
        CommandStream::new(err.clone()),
    );
    (out, err, output)
}

#[test]
fn unexpected_ordinary_failure_emits_only_a_fixed_diagnostic() {
    let base = tempfile::Builder::new()
        .prefix("pb-paths-command")
        .tempdir()
        .unwrap();
    let removed = base.path().join("removed");
    fs::create_dir(&removed).unwrap();
    std::env::set_current_dir(&removed).unwrap();
    fs::remove_dir(&removed).unwrap();
    // Reading the working directory now fails, so capturing the invocation inputs fails.
    assert!(std::env::current_dir().is_err());

    let (out, err, output) = capture();
    assert_eq!(PathsCommand::run_as_main(&["--json".into()], &output), 1);
    assert!(out.get().is_empty());
    assert_eq!(
        err.get(),
        PathWire::encode("paths: failed to inspect paths").unwrap()
    );

    // Arguments are dispatched before the inputs are captured, so help does not depend on them.
    let (out, err, output) = capture();
    assert_eq!(PathsCommand::run_as_main(&["--help".into()], &output), 0);
    let help = PathWire::decode(&out.get()).unwrap();
    assert!(help.contains("Print the selected state and configuration paths."));
    assert!(help.contains("Usage: plainbase paths <--json|--help>"));
    assert!(err.get().is_empty());
}
