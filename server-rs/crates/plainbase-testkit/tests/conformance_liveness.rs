//! Run the same conformance modules with one blocking worker and an independent process deadline.

pub mod support;

#[path = "conformance/auth_matrix.rs"]
mod auth_matrix;
#[path = "conformance/bare_arm_fail_closed.rs"]
mod bare_arm_fail_closed;
#[path = "conformance/object_hybrid_route_parity.rs"]
pub mod object_hybrid_route_parity;
#[path = "conformance/proxy_auth_route.rs"]
mod proxy_auth_route;
#[path = "conformance/proxy_role_deny_by_default.rs"]
mod proxy_role_deny_by_default;
#[path = "conformance/read_golden.rs"]
pub mod read_golden;
#[path = "conformance/rest_api_native.rs"]
mod rest_api_native;
#[path = "conformance/rest_golden.rs"]
pub mod rest_golden;
#[path = "conformance/root_pin_rest.rs"]
pub mod root_pin_rest;
#[path = "conformance/root_policy_authz_matrix.rs"]
pub mod root_policy_authz_matrix;
#[path = "conformance/rooted_miss_hint.rs"]
mod rooted_miss_hint;
#[path = "conformance/snapshot_coherence.rs"]
mod snapshot_coherence;
#[path = "conformance/verbatim_markdown.rs"]
mod verbatim_markdown;
#[path = "conformance/write_golden.rs"]
pub mod write_golden;

use support::liveness;

// Keep this equal to the number of cases in the included conformance modules.
const MODULE_CASES: usize = 84;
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
