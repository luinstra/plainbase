mod termination;

#[test]
fn sigint_quits() {
    termination::first_signal_quits(signal_hook::consts::SIGINT, "SIGINT");
}
