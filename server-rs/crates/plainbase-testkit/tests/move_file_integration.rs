//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/MoveFileIntegrationTest.kt`.

#[path = "browser_support/move_file_case.rs"]
mod move_file_case;
#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;

use support::rest::BoxError;

#[test]
fn master_criterion_a_materialized_id_survives_a_file_move_across_a_rescan() -> Result<(), BoxError>
{
    move_file_case::master_criterion_a_materialized_id_survives_a_file_move_across_a_rescan()
}
