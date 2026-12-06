//! Select this acceptance target by Cargo test binary name. It also runs in the ordinary suite.
//! The move-file case is shared with its standalone target and must report at least one success.
//! The exact ordered broken-link manifest and the fixture-wide renderer check run in
//! `index_frontmatter`. The frozen API corpora have their own suite.

#[path = "browser_support/move_file_case.rs"]
mod move_file_case;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use move_file_case::a_materialized_id_survives_a_file_move_across_a_rescan;
use support::selected_suite::{SelectedSuite, SelectedTest};

#[test]
fn the_acceptance_suite_passes_the_materialized_id_survives_a_file_move_case() {
    SelectedSuite::run(&[SelectedTest {
        name: "a materialized id survives a file move across a rescan",
        run: a_materialized_id_survives_a_file_move_across_a_rescan,
    }])
    .should_have_passed("MoveFileIntegrationTest", 1);
}
