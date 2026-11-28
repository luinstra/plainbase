//! Port of `server/src/test/kotlin/com/plainbase/acceptance/Phase2AcceptanceTest.kt`.
//!
//! The acceptance gate selects existing cases with an executed-test floor and keeps its
//! new watcher scenario inline. Embedded indexing, snapshot coherence, latency,
//! reindex equivalence, rebuild atomicity and scheduler behavior have standalone cases.
//! Meilisearch typo tolerance and engine switching are deferred until there is a second
//! engine. The index is disposable and engine-specific state lives inside it.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use http::{Method, StatusCode};
use plainbase_fs::close_file;

use crate::forever_api_golden_suite::{cargo_suite, check_floor, run_selection};
use crate::rest_golden::{array, field, request, response_json};
use crate::support::{rest::BoxError, rest_watching::watching_rest_test};

#[test]
fn the_reindex_endpoint_produces_a_freshly_generation_swapped_index_409s_a_concurrent_call_and_releases_the_flag_on_failure()
-> Result<(), BoxError> {
    let selection = "AdminRouteTest";
    let mut command = cargo_suite("plainbase-testkit", &["--test", "admin_route"]);
    check_floor(selection, run_selection(selection, &mut command)?, 3);
    Ok(())
}

#[test]
fn the_plainbase_reindex_cli_exits_0_2_prints_the_exact_summary_and_refuses_to_run_under_a_server_s_data_dir_lock_criterion_14()
-> Result<(), BoxError> {
    let selection = "ReindexCommandTest";
    let mut command = cargo_suite("plainbase-testkit", &["--test", "reindex_command"]);
    // The additional Rust argument and failure controls run independently of this selection.
    command.args([
        "--skip",
        "data_dir_lock_probe_child",
        "--skip",
        "reindex_propagates_a_failed_usage_write",
        "--skip",
        "reindex_argument_acceptance_matches_kotlin",
        "--skip",
        "reindex_contains_a_search_open_error",
        "--skip",
        "reindex_contains_a_store_decorator_panic",
        "--skip",
        "reindex_reports_each_search_connection_close_failure_in_order",
    ]);
    check_floor(selection, run_selection(selection, &mut command)?, 3);
    Ok(())
}

#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "requires the Linux filesystem watcher"
)]
fn criterion_7_a_file_edited_on_disk_outside_plainbase_is_searchable_within_5_s_watcher_linux_only()
-> Result<(), BoxError> {
    let demo_docs = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ));
    watching_rest_test(demo_docs, async |client, harness| {
        // Only the disposable copy gets the sentinel, so a hit witnesses the watcher rebuild.
        let sentinel = "xyzzy-watcher-sentinel";
        let target = harness.root().join("guides/getting-started.md");
        let original = match fs::read_to_string(&target) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                "# Getting Started\n".into()
            }
            Err(error) => return Err(error.into()),
        };
        let mut file = File::create(target)?;
        let write = write!(file, "{original}\n\n## Probe\n\n{sentinel}\n");
        write.and(close_file(file))?;

        let path = format!("/api/v1/search?q={sentinel}");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = false;
        while Instant::now() < deadline {
            let response = request(&client, Method::GET, &path).await?;
            if response.status() == StatusCode::OK {
                let body = response_json(response).await?;
                found = !array(field(&body, "hits")?)?.is_empty();
                if found {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(found, "the watcher edit did not become searchable");
        Ok(())
    })
}
