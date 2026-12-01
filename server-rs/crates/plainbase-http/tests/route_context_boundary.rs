#[test]
fn no_facade_outside_blocking_run() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/fixtures/route-context/no_facade_outside_blocking_run.rs");
}
