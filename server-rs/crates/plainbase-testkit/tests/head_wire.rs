//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/HeadWireTest.kt`.

pub mod support;

use support::rest::BoxError;
use support::rest_module::{WireOutcome, observe_wire, wire_server};

const CASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/head-wire/cases.tsv"
));

#[test]
fn head_path_matches_get_metadata_without_body_bytes_before_the_next_response()
-> Result<(), BoxError> {
    assert_eq!(CASES.lines().count(), 3);
    for row in CASES.lines() {
        let (path, status_line) = row.split_once('\t').expect("path and status line");
        wire_server(async |port| {
            let get = observe_wire(port, "GET", path).await?;
            let head = observe_wire(port, "HEAD", path).await?;
            let clue = || format!("{path}: GET={get:?}; HEAD={head:?}");

            let WireOutcome::NextResponse {
                leftover: get_leftover,
                status_line: get_next,
            } = &get.outcome
            else {
                panic!("{}", clue())
            };
            let WireOutcome::NextResponse {
                leftover: head_leftover,
                status_line: head_next,
            } = &head.outcome
            else {
                panic!("{}", clue())
            };

            assert_eq!(get.head.status_line, status_line, "{}", clue());
            assert_eq!(head.head.status_line, status_line, "{}", clue());
            let content_type = ["application/json".to_owned()];
            assert_eq!(
                get.head.header("Content-Type"),
                Some(content_type.as_slice()),
                "{}",
                clue()
            );
            let content_length = [get_leftover.to_string()];
            assert_eq!(
                get.head.header("Content-Length"),
                Some(content_length.as_slice()),
                "{}",
                clue()
            );
            assert!(*get_leftover > 0, "{}", clue());
            for name in ["Content-Type", "Content-Length"] {
                assert_eq!(
                    head.head.header(name),
                    get.head.header(name),
                    "{name}: {}",
                    clue()
                );
            }
            assert_eq!(get_next, "HTTP/1.1 200 OK", "{}", clue());
            assert_eq!(head_next, "HTTP/1.1 200 OK", "{}", clue());
            assert_eq!(*head_leftover, 0, "HEAD leftover: {}", clue());
            Ok(())
        })?;
    }
    Ok(())
}
