mod termination;

#[test]
fn sighup_quits() {
    termination::first_signal_quits(signal_hook::consts::SIGHUP, "SIGHUP");
}
