//! Application failures and cancellation across HTTP engine startup, drain, and shutdown.

use std::io;
use std::sync::{Arc, OnceLock, Weak, mpsc};

use plainbase_http::{
    EngineFailureOwner, HttpFailure, HttpServer, HttpServerControl, HttpStartError,
};
use plainbase_lifecycle::CleanupDomain;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::{
    BoxError, ENTER, Engine, FINISH, HEALTH_OK, HELD, RELEASE, assert_uncoupled, caller, endpoint,
    health_request, with_ordinary_services,
};

const DISPOSAL: &str = "late application disposal failure at ownership handoff";
const POST_STOP: &str = "distinct post-engine stop failure";

fn join_caller(engine: &Engine) -> Result<mpsc::Receiver<Option<HttpFailure>>, BoxError> {
    let (waiting, waited) = mpsc::channel();
    let joined = caller(engine, move |server| {
        server.join_engine(&mut || {
            let _ = waiting.send(());
        })
    })?;
    // Start the timed observation only after the production join has waited.
    waited.recv_timeout(ENTER)?;
    Ok(joined)
}

fn late_disposal_handoff(
    wait_before_stop: bool,
    distinct_stop_failure: bool,
) -> Result<(), BoxError> {
    with_ordinary_services(|state| {
        let control = HttpServerControl {
            after_engine_stop: distinct_stop_failure.then(|| {
                Arc::new(|| Err(io::Error::other(POST_STOP).into()))
                    as plainbase_http::HttpEngineHook
            }),
            ..Default::default()
        };
        let engine = Engine::new(state, control)?;
        let _client = engine.start_with_test_wire(EngineFailureOwner::Join)?;
        let (started, entered) = mpsc::channel();
        let (disposing, disposal_entered) = mpsc::channel();
        let (release, released) = oneshot::channel();
        engine
            .server
            .launch_application_child(move |shutdown| async move {
                started.send(())?;
                shutdown.cancelled().await;
                disposing.send(())?;
                tokio::time::timeout(RELEASE, released).await??;
                Err(DISPOSAL.into())
            })?;
        entered.recv_timeout(ENTER)?;
        let joined = wait_before_stop.then(|| join_caller(&engine)).transpose()?;
        let stopped = caller(&engine, |server| server.stop(&mut || {}))?;
        disposal_entered.recv_timeout(ENTER)?;
        let joined = match joined {
            Some(joined) => joined,
            None => join_caller(&engine)?,
        };
        let early = joined.recv_timeout(HELD);
        release
            .send(())
            .map_err(|()| "application disposal dropped its release")?;
        assert!(
            matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
            "engine join finished while disposal was held: {early:?}"
        );
        let stop = stopped.recv_timeout(FINISH)?;
        let fatal = joined
            .recv_timeout(FINISH)?
            .expect("waiting caller owns the disposal failure");
        let HttpFailure::Error(fatal) = fatal else {
            panic!("unexpected engine failure: {fatal:?}")
        };
        assert_uncoupled(fatal.as_ref(), DISPOSAL);
        assert_eq!(
            engine.report.failures(),
            [(CleanupDomain::Construction, DISPOSAL.into())]
        );
        let cleanup = engine.server.stop(&mut || {});
        if distinct_stop_failure {
            let first = stop
                .expect_err("first stop must return the post-engine failure")
                .downcast::<io::Error>()
                .expect("first stop must keep the typed post-engine failure");
            assert_eq!(first.kind(), io::ErrorKind::Other);
            assert_eq!(first.to_string(), POST_STOP);
            let replay = cleanup.expect_err("repeated stop must replay an error");
            assert!(
                !replay.is::<io::Error>(),
                "replay must carry only the diagnostic"
            );
            assert_uncoupled(replay.as_ref(), POST_STOP);
            assert!(engine.server.take_stop_secondaries().is_empty());
        } else {
            stop?;
            cleanup?;
        }
        assert_eq!(engine.server.admission().admitted_count(), 0);
        Ok(())
    })
}

#[test]
fn late_disposal_failure_at_the_final_handoff_reaches_waiting_main_after_stop_has_deferred()
-> Result<(), BoxError> {
    late_disposal_handoff(false, false)
}

#[test]
fn waiting_main_retains_fatal_authority_until_application_disposal_completes()
-> Result<(), BoxError> {
    late_disposal_handoff(true, false)
}

#[test]
fn late_fatal_handoff_preserves_a_distinct_stop_failure() -> Result<(), BoxError> {
    late_disposal_handoff(false, true)
}

#[test]
fn a_distinct_startup_failure_does_not_hide_the_retained_application_failure_at_stop()
-> Result<(), BoxError> {
    const STARTUP: &str = "injected independent startup boundary failure";
    const APPLICATION: &str = "injected retained application failure";
    with_ordinary_services(|state| {
        let slot = Arc::new(OnceLock::<(Weak<HttpServer>, Handle)>::new());
        let post_bind = slot.clone();
        let control = HttpServerControl {
            after_engine_start: Some(Arc::new(move || {
                let (server, runtime) = post_bind.get().expect("initialized before start");
                let server = server.upgrade().expect("live server");
                let receipt =
                    server.launch_application_child(|_| async { Err(APPLICATION.into()) })?;
                let (finished, joined) = mpsc::channel();
                runtime.spawn(async move {
                    let _ = finished.send(receipt.await);
                });
                joined.recv_timeout(ENTER)??;
                Err(STARTUP.into())
            })),
            ..Default::default()
        };
        let engine = Engine::new(state, control)?;
        slot.set((
            Arc::downgrade(&engine.server),
            engine.runtime.handle().clone(),
        ))
        .expect("fill test server once");
        let startup = engine.start(0, EngineFailureOwner::Stop).unwrap_err();
        let HttpStartError::AfterStart(startup) = startup else {
            return Err(startup.into());
        };
        assert_uncoupled(startup.as_ref(), STARTUP);
        engine.report.record(CleanupDomain::Construction, startup);
        let application = engine.server.stop(&mut || {}).unwrap_err();
        assert_uncoupled(application.as_ref(), APPLICATION);
        engine.server.stop(&mut || {})?;
        let failures = engine.report.failures();
        assert_eq!(failures.len(), 2);
        assert!(failures.contains(&(CleanupDomain::Construction, STARTUP.into())));
        assert!(failures.contains(&(CleanupDomain::Construction, APPLICATION.into())));
        Ok(())
    })
}

#[test]
fn uncaught_application_child_failure_reaches_the_owner_after_drain() -> Result<(), BoxError> {
    const APPLICATION: &str = "injected uncaught application child failure";
    with_ordinary_services(|state| {
        let engine = Engine::new(state.clone(), HttpServerControl::default())?;
        let mut client = engine.start_with_test_wire(EngineFailureOwner::Stop)?;
        let receipt = engine
            .server
            .launch_application_child(|_| async { Err(APPLICATION.into()) })?;
        engine.wait(receipt)??;
        assert!(!engine.latch.is_requested());
        let status = engine.wait(async {
            client
                .write_all(health_request(endpoint(8080)).as_bytes())
                .await?;
            let mut status = String::new();
            tokio::io::BufReader::new(client)
                .read_line(&mut status)
                .await?;
            Ok::<_, io::Error>(status)
        })??;
        assert_eq!(status, HEALTH_OK);
        let fatal = engine
            .server
            .stop(&mut || {})
            .expect_err("stop owns the application failure");
        assert_uncoupled(fatal.as_ref(), APPLICATION);
        engine.server.stop(&mut || {})?;
        assert!(engine.server.join_engine(&mut || {}).is_none());
        assert_eq!(
            engine.report.failures(),
            [(CleanupDomain::Construction, APPLICATION.into())]
        );

        // A fresh engine in this process must not inherit the previous engine's failure.
        let next = Engine::new(state, HttpServerControl::default())?;
        let _client = next.start_with_test_wire(EngineFailureOwner::Stop)?;
        next.server.stop(&mut || {})?;
        assert!(next.report.is_clean());
        Ok(())
    })
}

#[test]
fn ordinary_application_child_cancellation_does_not_turn_drain_into_failure() -> Result<(), BoxError>
{
    with_ordinary_services(|state| {
        let engine = Engine::new(state, HttpServerControl::default())?;
        let _client = engine.start_with_test_wire(EngineFailureOwner::Stop)?;
        let (started, entered) = mpsc::channel();
        let receipt = engine
            .server
            .launch_application_child(move |shutdown| async move {
                started.send(())?;
                shutdown.cancelled().await;
                Ok(())
            })?;
        entered.recv_timeout(ENTER)?;
        engine.server.stop(&mut || {})?;
        engine.wait(receipt)??;
        assert!(!engine.latch.is_requested());
        assert!(engine.report.is_clean());
        Ok(())
    })
}
