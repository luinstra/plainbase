//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ThemeWireTest.kt`.

pub mod support;

use support::rest::BoxError;
use support::rest_module::{WireObservation, WireOutcome, observe_wire, wire_server};

pub const NAMESPACE_PATHS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/theme-wire/namespace-paths.txt"
));

pub const ENDPOINT_PATHS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/theme-wire/endpoint-paths.txt"
));

fn next_response(observed: &WireObservation) -> Result<(usize, &str), BoxError> {
    match &observed.outcome {
        WireOutcome::NextResponse {
            leftover,
            status_line,
        } => Ok((*leftover, status_line)),
        WireOutcome::Unparseable { .. } => {
            Err(format!("expected a second HTTP response: {observed:?}").into())
        }
    }
}

#[test]
fn get_detector_observes_the_complete_namespace_body_before_the_next_response()
-> Result<(), BoxError> {
    wire_server(async |port| {
        let observed = observe_wire(port, "GET", "/_plainbase/nope.css").await?;
        let (leftover, next_status) = next_response(&observed)?;
        let length = [leftover.to_string()];
        assert_eq!(
            observed.head.status_line, "HTTP/1.1 404 Not Found",
            "{observed:?}"
        );
        assert_eq!(next_status, "HTTP/1.1 200 OK", "{observed:?}");
        assert!(leftover > 0, "{observed:?}");
        assert_eq!(
            observed.head.header("Content-Length"),
            Some(length.as_slice()),
            "{observed:?}"
        );
        Ok(())
    })
}

#[test]
fn head_path_matches_get_metadata_without_body_bytes_before_the_next_response()
-> Result<(), BoxError> {
    assert_eq!(NAMESPACE_PATHS.lines().count(), 5);
    for path in NAMESPACE_PATHS.lines() {
        wire_server(async |port| {
            let get = observe_wire(port, "GET", path).await?;
            let head = observe_wire(port, "HEAD", path).await?;
            let (get_leftover, get_next) = next_response(&get)?;
            let (head_leftover, head_next) = next_response(&head)?;
            let clue = || format!("{path}: GET={get:?}; HEAD={head:?}");

            assert_eq!(get.head.status_line, "HTTP/1.1 404 Not Found", "{}", clue());
            assert_eq!(head.head.status_line, get.head.status_line, "{}", clue());
            for (name, value) in [
                ("Content-Type", "application/json".to_owned()),
                ("Cache-Control", "no-store".to_owned()),
                ("X-Content-Type-Options", "nosniff".to_owned()),
                ("Content-Length", get_leftover.to_string()),
            ] {
                assert_eq!(
                    get.head.header(name),
                    Some([value].as_slice()),
                    "{name}: {}",
                    clue()
                );
                assert_eq!(
                    head.head.header(name),
                    get.head.header(name),
                    "{name}: {}",
                    clue()
                );
            }
            assert!(get_leftover > 0, "{}", clue());
            assert_eq!(get_next, "HTTP/1.1 200 OK", "{}", clue());
            assert_eq!(head_next, "HTTP/1.1 200 OK", "{}", clue());
            assert_eq!(head_leftover, 0, "HEAD leftover: {}", clue());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn head_path_refuses_the_method_without_body_bytes_before_the_next_response() -> Result<(), BoxError>
{
    assert_eq!(ENDPOINT_PATHS.lines().count(), 3);
    for path in ENDPOINT_PATHS.lines() {
        wire_server(async |port| {
            let observed = observe_wire(port, "HEAD", path).await?;
            let (leftover, next_status) = next_response(&observed)?;
            assert_eq!(
                observed.head.status_line, "HTTP/1.1 405 Method Not Allowed",
                "{path}: {observed:?}"
            );
            for (name, value) in [
                ("Content-Type", "text/plain; charset=UTF-8"),
                ("Allow", "GET"),
                ("Cache-Control", "no-store"),
                ("X-Content-Type-Options", "nosniff"),
                ("Content-Length", "0"),
            ] {
                assert_eq!(
                    observed.head.header(name),
                    Some([value.to_owned()].as_slice()),
                    "{path}: {name}: {observed:?}"
                );
            }
            assert_eq!(next_status, "HTTP/1.1 200 OK", "{path}: {observed:?}");
            assert_eq!(leftover, 0, "{path}: {observed:?}");
            Ok(())
        })?;
    }
    Ok(())
}
