mod termination;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::low_level::raise;

#[test]
fn sigterm_quits_and_later_signals_are_absorbed() {
    termination::first_signal_quits(SIGTERM, "SIGTERM");
    raise(SIGINT).expect("raise SIGINT");
    raise(SIGHUP).expect("raise SIGHUP");
}
