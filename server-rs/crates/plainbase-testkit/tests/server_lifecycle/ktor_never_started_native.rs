//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/KtorNeverStartedNativeTest.kt`.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use plainbase_http::{EngineFailureOwner, HttpServer, HttpServerControl, HttpStartError};

use super::{
    BoxError, ENTER, Engine, FINISH, HEALTH_OK, HELD, HOST, RELEASE, assert_uncoupled, caller,
    endpoint, health_request, with_ordinary_services,
};

fn assert_drained(server: &HttpServer) {
    assert!(!server.admission().is_accepting());
    assert_eq!(server.admission().admitted_count(), 0);
}

fn assert_start_refused(engine: &Engine, port: u16) {
    for owner in [EngineFailureOwner::Stop, EngineFailureOwner::Join] {
        let refusal = engine.start(port, owner).unwrap_err();
        assert!(matches!(refusal, HttpStartError::Stopping));
        assert_uncoupled(&refusal, "HTTP server is stopping or stopped");
    }
}

#[test]
fn stop_before_start_completes_and_drains_admission() -> Result<(), BoxError> {
    with_ordinary_services(|state| {
        let engine = Engine::new(state, None, HttpServerControl::default())?;
        let stopped = caller(&engine, |server| server.stop(&mut || {}))?;
        let stop = stopped.recv_timeout(FINISH)?;
        assert_drained(&engine.server);
        assert!(stop.is_ok(), "never-started cleanup must succeed: {stop:?}");
        Ok(())
    })
}

#[test]
fn explicit_start_still_detects_the_owned_occupied_endpoint() -> Result<(), BoxError> {
    with_ordinary_services(|state| {
        let occupied = TcpListener::bind(endpoint(0))?;
        let engine = Engine::new(state, None, HttpServerControl::default())?;
        let failure = engine
            .start(occupied.local_addr()?.port(), EngineFailureOwner::Stop)
            .unwrap_err();
        assert!(
            matches!(&failure, HttpStartError::Bind(error) if error.kind() == io::ErrorKind::AddrInUse),
            "{failure}"
        );
        engine.server.stop(&mut || {})?;
        assert_drained(&engine.server);
        Ok(())
    })
}

#[test]
fn stop_winner_refuses_both_later_start_modes_and_repeated_stops_join_its_worker()
-> Result<(), BoxError> {
    with_ordinary_services(|state| {
        let occupied = TcpListener::bind(endpoint(0))?;
        let port = occupied.local_addr()?.port();
        let (stopping, entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let engine_starts = Arc::new(AtomicUsize::new(0));
        let after_starts = engine_starts.clone();
        let control = HttpServerControl {
            before_engine_stop: Some(Arc::new(move || {
                stopping.send(())?;
                released.lock().unwrap().recv_timeout(RELEASE)?;
                Ok(())
            })),
            after_engine_start: Some(Arc::new(move || {
                after_starts.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })),
            ..Default::default()
        };
        let engine = Engine::new(state, None, control)?;
        let first = caller(&engine, |server| server.stop(&mut || {}))?;
        entered.recv_timeout(ENTER)?;
        assert_start_refused(&engine, port);
        let (repeating, repeated_entered) = mpsc::channel();
        let repeated = caller(&engine, move |server| {
            repeating.send(())?;
            server.stop(&mut || {})
        })?;
        repeated_entered.recv_timeout(ENTER)?;
        let early = repeated.recv_timeout(HELD);
        release.send(())?;
        assert!(
            matches!(early, Err(mpsc::RecvTimeoutError::Timeout)),
            "{early:?}"
        );
        first.recv_timeout(FINISH)??;
        repeated.recv_timeout(FINISH)??;
        assert_start_refused(&engine, port);
        engine.server.stop(&mut || {})?;
        assert_eq!(engine_starts.load(Ordering::Relaxed), 0);
        assert_drained(&engine.server);
        Ok(())
    })
}

#[test]
fn admitted_start_serves_real_http_while_its_caller_is_held_then_stop_drains()
-> Result<(), BoxError> {
    with_ordinary_services(|state| {
        let (started, entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let released = Mutex::new(released);
        let start_returned = started.clone();
        let control = HttpServerControl {
            after_engine_start: Some(Arc::new(move || {
                started.send(true)?;
                released.lock().unwrap().recv_timeout(RELEASE)?;
                Ok(())
            })),
            ..Default::default()
        };
        let engine = Engine::new(state, None, control)?;
        let runtime = engine.runtime.handle().clone();
        let starter = caller(&engine, move |server| {
            let result = server.start(&runtime, endpoint(0), HOST, EngineFailureOwner::Stop);
            let _ = start_returned.send(false);
            result
        })?;
        if !entered.recv_timeout(ENTER)? {
            starter.recv_timeout(FINISH)??;
            return Err("start returned without entering its post-bind barrier".into());
        }
        let address = engine
            .server
            .bound_address()
            .expect("start has bound the listener");
        {
            let mut socket = TcpStream::connect_timeout(&address, ENTER)?;
            socket.set_read_timeout(Some(ENTER))?;
            socket.write_all(health_request(address).as_bytes())?;
            socket.flush()?;
            let mut status = String::new();
            BufReader::new(socket).read_line(&mut status)?;
            assert_eq!(status, HEALTH_OK);
        }
        engine.server.stop(&mut || {})?;
        assert_drained(&engine.server);
        release.send(())?;
        starter.recv_timeout(FINISH)??;
        Ok(())
    })
}
