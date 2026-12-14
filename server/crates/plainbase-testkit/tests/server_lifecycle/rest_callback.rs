//! The REST fixture's own tests run here so they do not run in every binary that includes the fixture.

use std::panic::{AssertUnwindSafe, catch_unwind};

use plainbase_lifecycle::{CleanupDomain, ServerResources};

use super::BoxError;
use super::rest::finish_rest_callback;

#[test]
fn rest_callback_failure_retains_both_database_close_failures() {
    let databases = ServerResources::new().shutdown();
    databases.record(CleanupDomain::Resource, "search close failed");
    databases.record(CleanupDomain::Resource, "app close failed");
    let result = finish_rest_callback::<()>(Ok(Err("callback failed".into())), databases);
    let error = result.expect_err("callback failure");
    assert_eq!(error.source().unwrap().to_string(), "callback failed");
    let diagnostic = error.to_string();
    assert!(diagnostic.starts_with("callback failed\n"));
    assert!(diagnostic.contains("search close failed"));
    assert!(diagnostic.contains("app close failed"));
}

#[test]
fn rest_callback_panic_and_close_failure_are_preserved() -> Result<(), BoxError> {
    const CHILD: &str = "PLAINBASE_TEST_REST_CALLBACK_PANIC_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let outcome = catch_unwind(|| panic!("callback panicked"));
        let databases = ServerResources::new().shutdown();
        databases.record(CleanupDomain::Resource, "search close failed");
        let panic = catch_unwind(AssertUnwindSafe(|| {
            finish_rest_callback::<()>(outcome, databases)
        }))
        .expect_err("the callback panic must resume");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"callback panicked"));
        return Ok(());
    }

    // Libtest prints captured test output on stdout, apart from raw process stderr.
    let thread = std::thread::current();
    let name = thread.name().expect("libtest test name");
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name, "--show-output"])
        .env(CHILD, "1")
        .env_remove("RUST_TEST_NOCAPTURE")
        .output()?;
    let captured = String::from_utf8(output.stdout)?;
    assert!(output.status.success(), "{captured}");
    assert!(
        captured.lines().any(
            |line| line.starts_with("closing REST fixture databases failed:")
                && line.contains("search close failed")
        ),
        "{captured}"
    );
    Ok(())
}
