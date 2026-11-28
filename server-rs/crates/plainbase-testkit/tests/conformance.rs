//! The conformance modules use the production-size blocking pool by default.

pub mod support;

#[path = "conformance/auth_matrix.rs"]
mod auth_matrix;
#[path = "conformance/bare_arm_fail_closed.rs"]
mod bare_arm_fail_closed;
#[path = "conformance/forever_api_golden_suite.rs"]
mod forever_api_golden_suite;
#[path = "conformance/object_hybrid_route_parity.rs"]
pub mod object_hybrid_route_parity;
#[path = "conformance/phase2_acceptance.rs"]
mod phase2_acceptance;
#[path = "conformance/proposal_content_policy_wire.rs"]
mod proposal_content_policy_wire;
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

#[test]
fn conformance_scaffold_smoke() {
    use plainbase_domain::service::IdProvider;
    use rusqlite::{Connection, Error, types::Type};
    use support::{db::query_long, ids::TestIdProvider};
    use yaml_rust2::{
        parser::{Event, Parser},
        scanner::TScalarStyle,
    };

    let default_id = TestIdProvider::default().next();
    assert_eq!(default_id.value(), "01900000-0000-7000-8000-000000000001");
    let ids = TestIdProvider::new(9);
    assert_eq!(ids.next().value(), "01900000-0000-7000-8000-000000000009");
    assert_eq!(ids.next().value(), "01900000-0000-7000-8000-000000000010");

    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute("CREATE TABLE pages (id BLOB)", [])
        .unwrap();
    connection
        .execute(
            "INSERT INTO pages (id) VALUES (?1)",
            [default_id.to_byte_array()],
        )
        .unwrap();
    assert_eq!(
        query_long(&connection, "SELECT length(id) FROM pages").unwrap(),
        16
    );
    let jdbc_columns = include_str!("../../plainbase-store/tests/fixtures/retirement/columns.tsv");
    for expression in [
        "1.5",
        "CAST('  +12tail' AS TEXT)",
        "CAST('not-a-number' AS TEXT)",
    ] {
        let expected = jdbc_columns
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .find(|&(sql, _)| sql == expression)
            .and_then(|(_, columns)| columns.split('\t').nth(2))
            .unwrap()
            .parse::<i64>()
            .unwrap();
        assert_eq!(
            query_long(&connection, &format!("SELECT {expression}")).unwrap(),
            expected,
            "{expression}"
        );
    }
    assert!(matches!(
        query_long(&connection, "SELECT NULL"),
        Err(Error::InvalidColumnType(0, _, Type::Null))
    ));
    assert!(matches!(
        query_long(&connection, "SELECT length(id) FROM pages WHERE 0"),
        Err(Error::QueryReturnedNoRows)
    ));

    let mut parser = Parser::new_from_str("label: \"Good \\U0001F600\"\n");
    let events: Vec<_> = std::iter::from_fn(|| {
        let (event, _) = parser.next_token().unwrap();
        (event != Event::StreamEnd).then_some(event)
    })
    .collect();
    assert_eq!(
        events,
        [
            Event::StreamStart,
            Event::DocumentStart,
            Event::MappingStart(0, None),
            Event::Scalar("label".into(), TScalarStyle::Plain, 0, None),
            Event::Scalar("Good 😀".into(), TScalarStyle::DoubleQuoted, 0, None),
            Event::MappingEnd,
            Event::DocumentEnd,
        ]
    );
}
