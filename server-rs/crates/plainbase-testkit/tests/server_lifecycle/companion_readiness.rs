//! Port of `server/src/test/kotlin/com/plainbase/frameworks/local/CompanionReadinessTest.kt`.

use plainbase_config::AuthMode;
use plainbase_http::{EngineFailureOwner, HttpServerControl};

use super::rest_auth::{AuthRouteHarness, AuthRouteOptions};
use super::{BoxError, Engine};

#[test]
fn actual_ordinary_server_ready_notifies_once_with_bound_tcp_and_open_admission()
-> Result<(), BoxError> {
    let (harness, parts) = AuthRouteHarness::new(AuthRouteOptions {
        auth_mode: AuthMode::Off,
        ..Default::default()
    })?;
    let outcome = (|| -> Result<(), BoxError> {
        let engine = Engine::new(parts.seal(), None, HttpServerControl::default())?;
        // The listener is published synchronously, so ordinary readiness can observe it directly.
        engine.start(0, EngineFailureOwner::Stop)?;
        let ready = engine
            .server
            .bound_address()
            .expect("ordinary listener is bound");
        assert!(ready.port() > 0);
        assert!(engine.server.admission().is_accepting());
        engine.server.stop(&mut || {})
    })();
    let close = harness.close();
    outcome.and(close)
}
