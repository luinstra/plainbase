//! Port of `server/src/test/kotlin/com/plainbase/acceptance/Phase1AcceptanceTest.kt`.
//!
//! Select this acceptance target by Cargo test binary name. It also runs in the ordinary suite.
//! The move-file case is shared with its standalone target and must report at least one success.
//! The exact ordered broken-link manifest and the fixture-wide renderer check run in
//! `index_frontmatter`. The frozen API corpora have their own suite.

#[path = "browser_support/move_file_case.rs"]
mod move_file_case;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use move_file_case::master_criterion_a_materialized_id_survives_a_file_move_across_a_rescan;
use support::selected_suite::{SelectedSuite, SelectedTest};

#[test]
fn chunk_6_move_file_permalink_alias_master_criterion_is_part_of_the_gate() {
    SelectedSuite::run(&[SelectedTest {
        name: "master criterion: a materialized id survives a file move across a rescan",
        run: master_criterion_a_materialized_id_survives_a_file_move_across_a_rescan,
    }])
    .should_have_passed("MoveFileIntegrationTest", 1);
}
