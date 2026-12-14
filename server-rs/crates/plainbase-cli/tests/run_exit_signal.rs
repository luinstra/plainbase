//! The real SIGTERM registration is process-wide, so Cargo runs this test in a separate binary.

use std::io;
use std::sync::Arc;

use plainbase_cli::{exit_code, run_owned_server};
use plainbase_lifecycle::{Closer, Phase, SignalIntake, StopCause, StopLatch, TerminationSignal};
use signal_hook::consts::SIGTERM;
use signal_hook::low_level::raise;

#[test]
fn non_signal_stop_wins_the_latch_and_sigterm_during_drain_exits_143() -> io::Result<()> {
    let intake = SignalIntake::start(&[TerminationSignal::Terminate], |_| {})?;
    let latch = Arc::new(StopLatch::default());
    intake.arm(Arc::clone(&latch));
    let mut outcome = run_owned_server(|resources, _| {
        resources.own(
            Phase::Http,
            "http drain",
            Closer::new(|| Ok(raise(SIGTERM)?)),
        );
        assert!(latch.request(StopCause::EngineFailed("accept failed".into())));
        Ok(())
    });
    outcome.armed_signal = intake.close();

    assert!(matches!(latch.wait(), Some(StopCause::EngineFailed(_))));
    assert!(outcome.report.is_clean());
    assert_eq!(exit_code(&outcome), 143);
    Ok(())
}
