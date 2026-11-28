//! Port of `server/src/test/kotlin/com/plainbase/ChokePointArchitectureTest.kt`.

#[path = "support/command.rs"]
pub mod command;

use std::collections::{BTreeMap, BTreeSet};

use command::references_token;
use command::source_scan::{self, SourceFile};

const EXPECTED_FILES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/choke-point-architecture/expected-files.txt"
));
const FORBIDDEN_REFERENCES: &[&str] = &[
    "WritePipeline",
    "ContentStore",
    "IndexBuilder",
    "ProposalRepository",
    "GuardedReadFacade",
    "GuardedMutatingFacade",
    "GuardedProposalFacade",
    "GuardedDiscussionFacade",
    "RestServices",
    "GrantMint",
    "EditGrant::new(",
    "CreateGrant::new(",
    "ManageGrant::new(",
    "ApproveGrant::new(",
    "DiscussionGrant::new(",
    "grant_for_tests",
    "create_grant_for_tests",
    "manage_grant_for_tests",
    "approve_grant_for_tests",
    "discussion_grant_for_tests",
];

pub fn route_mcp_and_protocol_source_roots() -> [&'static str; 3] {
    [
        "plainbase-http/src/routes",
        "plainbase-http/src/mcp",
        "plainbase-protocol/src",
    ]
}

fn files_by_root(
    roots: impl IntoIterator<Item = &'static str>,
    files: &[SourceFile],
) -> BTreeMap<&'static str, Vec<&SourceFile>> {
    roots
        .into_iter()
        .map(|root| {
            let prefix = format!("{root}/");
            let files = files.iter().filter(|file| file.path.starts_with(&prefix));
            (root, files.collect())
        })
        .collect()
}

#[test]
fn the_scan_sees_every_expected_file_in_every_registered_root() {
    let roots = route_mcp_and_protocol_source_roots();
    let files = source_scan::production_files();
    let scanned = files_by_root(roots, &files);
    let expected: Vec<_> = EXPECTED_FILES
        .lines()
        .map(|path| path.rsplit_once('/').expect("source root and file name"))
        .collect();
    // The discussion read refusal is represented by the shared service error instead of a protocol file.
    assert_eq!(expected.len(), 44);
    assert_eq!(roots.len(), scanned.len());
    assert_eq!(
        scanned.keys().copied().collect::<BTreeSet<_>>(),
        expected.iter().map(|&(root, _)| root).collect()
    );

    let missing: Vec<_> = expected
        .into_iter()
        .filter(|&(root, name)| !scanned[root].iter().any(|file| file.name() == name))
        .map(|(root, name)| format!("{root}/{name}"))
        .collect();
    assert!(missing.is_empty(), "missing files: {missing:#?}");
}

#[test]
fn no_route_facing_source_references_a_raw_mutator_type_facade_impl_or_grant_mint() {
    let files = source_scan::production_files();
    let mut violations = Vec::new();
    for file in files_by_root(route_mcp_and_protocol_source_roots(), &files)
        .into_values()
        .flatten()
    {
        // Protocol is scanned as well so a shared wire adapter cannot introduce raw authority.
        let code = source_scan::raw(&file.text);
        violations.extend(
            FORBIDDEN_REFERENCES
                .iter()
                .filter(|token| references_token(&code, token))
                .map(|token| format!("{}: forbidden reference to '{token}'", file.path)),
        );
    }
    assert!(violations.is_empty(), "{violations:#?}");
}
