//! Run the same conformance modules with one blocking worker and an independent process deadline.

pub mod support;

use support::liveness;

// Keep this equal to the number of cases in the included conformance modules.
const MODULE_CASES: usize = 0;
const GATE: &str = "size_one_conformance_liveness";
const CONTROL: &str = "deadlock_control_detects_nested_blocking_wait";

#[test]
fn size_one_conformance_liveness() {
    assert!(
        !liveness::in_liveness_child(),
        "child re-entered its own gate"
    );
    liveness::run_module_child(GATE, CONTROL, MODULE_CASES);
}

#[test]
fn deadlock_control_detects_nested_blocking_wait() {
    if liveness::in_liveness_child() {
        liveness::deadlock_child();
    } else {
        liveness::run_deadlock_control(CONTROL);
    }
}
