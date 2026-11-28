//! Port of `server/src/test/kotlin/com/plainbase/acceptance/ForeverApiGoldenSuite.kt`.
//!
//! The named gate re-executes the standalone corpora. Their execution floors only rise as
//! cases are added. The heading-ID, link-resolution, frontmatter-patch, proposal and diff
//! corpora keep their own tests.
//!
//! The forever contracts freeze accepted fixture rows, REST shapes and error envelopes.
//! Patcher refusals may become acceptances by documented revision. The link scheme allowlist
//! and broken-link classes are append-only. Unified diff freezes its format and canonical
//! outputs, with invariants for rare byte inputs. Proposal shapes preserve the wrapper,
//! live drift field, status and operation vocabularies, and present-null status reason.
//! Create proposals mint a page ID and materialize on approval, with stable failure reasons.
//!
//! Recorded REST amendments include the canonical URL on tree folders and successful
//! creates, rooted browse and asset URLs, the rooted tree and its explicit primary flag,
//! and optional discussion availability. Per-root identity also roots permalink and
//! citation values, while the bare permalink and bare REST read keep distinct ambiguity
//! statuses. The tree's primary flag is explicit because root order is operator-defined.
//! Create requests must name their root because it determines the target and write policy.
//! The server and frontend goldens for these amendments moved together under review.
//!
//! Search scores are typed as finite numbers before masking their engine-scaled values.
//! The sentinel's uniqueness is checked by its case. CJK tokenization, snippet and ranking
//! pins, latency and reindex-equivalence measurements belong to their own suites.
//! Search-unavailable is reserved until an out-of-process engine can emit it.
//!
//! Writes preserve the raw Markdown and strong hash tag round trip. Status and body shape
//! distinguish save, drift, unsupported edits and transport refusals. Success keeps a
//! present-null commit when absent, and warnings occur only on their own outcomes. Clean
//! creates carry the published URL, with a rooted permalink for a canonical-path loser.
//! A degraded edit or create shares the separate pending-proposal DTO.
//! Metadata and link validation share the REST and MCP shapes, including the broken-link
//! page field for whole-tree compatibility. The complete raw Markdown read uses the
//! existing page field and content hash.

use std::process::Command;

use crate::support::rest::BoxError;

pub(super) fn cargo_suite(package: &str, target: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO"));
    command
        .args([
            "test",
            "--offline",
            "--manifest-path",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml"),
            "-p",
            package,
        ])
        .args(target)
        .args(["--", "--skip", "support::", "--skip", "rust_only::"])
        .env("CFLAGS", "-ffp-contract=off");
    command
}

// Select inside one libtest target at a time so every reported pass belongs to the suite.
pub(super) fn run_selection(selection: &str, command: &mut Command) -> Result<usize, BoxError> {
    let output = command.args(["--color", "never"]).output()?;
    let stdout = String::from_utf8(output.stdout)?;
    assert!(
        output.status.success(),
        "{selection} failed inside the suite:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    Ok(stdout
        .lines()
        .find_map(|line| {
            line.strip_prefix("test result: ok. ")?
                .split_once(" passed;")
                .map(|(count, _)| count)
        })
        .ok_or_else(|| format!("{selection} had no libtest execution summary:\n{stdout}"))?
        .parse()?)
}

pub(super) fn check_floor(selection: &str, succeeded: usize, floor: usize) {
    assert!(
        succeeded >= floor,
        "{selection} executed {succeeded} test(s), below the floor of {floor}; an empty selection must fail",
    );
}

fn local_selection(selection: &str, filter: &str) -> Result<usize, BoxError> {
    let mut command = Command::new(std::env::current_exe()?);
    run_selection(selection, command.args([filter, "--skip", "rust_only::"]))
}

#[test]
fn pb_rest_1_the_rest_snapshot_corpus_8_frozen_shape_tests() -> Result<(), BoxError> {
    let selection = "RestGoldenTest";
    check_floor(selection, local_selection(selection, "rest_golden::")?, 8);
    Ok(())
}

#[test]
fn pb_search_1_the_search_snapshot_corpus_5_frozen_shape_tests_score_normalized()
-> Result<(), BoxError> {
    let selection = "SearchGoldenTest";
    let mut command = cargo_suite("plainbase-testkit", &["--test", "search_golden"]);
    check_floor(selection, run_selection(selection, &mut command)?, 5);
    Ok(())
}

#[test]
fn pb_write_1_the_write_snapshot_corpus_13_tests_raw_round_trip_409_422_split_present_null_commit_201_create_id_url_url_divergence_unindexed_create_url_null_loser_permalink_fallback_p5_put_degrade_202_dto_c1_create_degrade_202_dto()
-> Result<(), BoxError> {
    let selection = "WriteGoldenTest";
    let mut protocol = cargo_suite("plainbase-protocol", &["--lib"]);
    protocol.args([
        "--exact",
        "rest::write_dtos::tests::a_created_but_unindexed_201_carries_url_null_no_fabricated_docs_from_the_raw_path",
        "rest::write_dtos::tests::degraded_to_proposal_json_a_202_degraded_to_proposal_response_is_degraded_true_proposal_id_status_pending_unified_diff",
        "rest::write_dtos::tests::create_degraded_to_proposal_json_a_202_degraded_to_proposal_response_from_post_pages_the_create_twin_same_dto",
        "write_conflict_reason::tests::the_drift_reason_enum_is_exactly_content_changed_page_moved_page_deleted_id_changed_is_not_a_member",
    ]);
    let routes = local_selection(selection, "write_golden::")?;
    check_floor(
        selection,
        routes + run_selection(selection, &mut protocol)?,
        13,
    );
    Ok(())
}

#[test]
fn pb_read_2_validate_links_broken_clean_get_page_metadata_wire_shapes_are_frozen_3_cases()
-> Result<(), BoxError> {
    let selection = "ReadGoldenTest";
    check_floor(selection, local_selection(selection, "read_golden::")?, 3);
    Ok(())
}
