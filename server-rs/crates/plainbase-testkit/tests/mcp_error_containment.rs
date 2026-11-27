//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpErrorContainmentTest.kt`.

pub mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use http::StatusCode;
use plainbase_domain::content::TreePath;
use plainbase_domain::page::ProposalId;
use plainbase_domain::repository::{
    ProposalRepository, ProposalRow, ProposalSummaryRow, StoreError,
};
use plainbase_http::mcp::mcp_routes;
use serde_json::json;
use time::OffsetDateTime;

use support::mcp::{McpHarnessOptions, mcp_test};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

struct FailureProbe {
    calls: AtomicUsize,
    fail_once: AtomicBool,
}

struct FailingProposalList {
    delegate: Arc<dyn ProposalRepository>,
    probe: Arc<FailureProbe>,
}

macro_rules! delegate_to_store {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $output:ty;)*) => {
        $(fn $name(&self, $($arg: $ty),*) -> Result<$output, StoreError> {
            self.delegate.$name($($arg),*)
        })*
    };
}

impl ProposalRepository for FailingProposalList {
    delegate_to_store! {
        insert(row: ProposalRow) -> ();
        find_by_id(id: ProposalId) -> Option<ProposalRow>;
        reject(id: ProposalId, issuer: &str, external_id: &str, comment: Option<&str>, at: OffsetDateTime) -> bool;
        claim_applying(id: ProposalId) -> bool;
        reconcile_applying_to_pending() -> i32;
        mark_applied(id: ProposalId, commit: Option<&str>, reason: Option<&str>, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
        mark_conflicted(id: ProposalId, reason: Option<&str>, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
        mark_failed(id: ProposalId, reason: &str, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
        fail_conflicted(id: ProposalId, reason: &str, at: OffsetDateTime) -> bool;
        rebase_to_pending(id: ProposalId, base_hash: &str, diff: &str, path: &TreePath) -> bool;
        mark_pending_from_applying(id: ProposalId) -> bool;
        all_applying() -> Vec<ProposalRow>;
    }

    fn all(&self) -> Result<Vec<ProposalSummaryRow>, StoreError> {
        let rows = self.delegate.all()?;
        self.probe.calls.fetch_add(1, Ordering::SeqCst);
        if self.probe.fail_once.swap(false, Ordering::SeqCst) {
            return Err(StoreError::new("stable list failure"));
        }
        Ok(rows)
    }
}

fn failure_options(probe: Arc<FailureProbe>) -> McpHarnessOptions {
    McpHarnessOptions {
        proposal_repository_decorator: Some(Box::new(move |delegate| {
            Arc::new(FailingProposalList { delegate, probe })
        })),
        ..McpHarnessOptions::default()
    }
}

#[test]
fn list_changes_recovers_after_one_repository_failure_and_checks_revocation_before_repository_access()
-> Result<(), BoxError> {
    let probe = Arc::new(FailureProbe {
        calls: AtomicUsize::new(0),
        fail_once: AtomicBool::new(false),
    });
    mcp_test(
        failure_options(probe.clone()),
        |parts, token| Ok(mcp_routes(parts.seal(), token)?),
        async |harness| {
            tokio::time::timeout(Duration::from_secs(15), async {
                probe.fail_once.store(true, Ordering::SeqCst);
                let failed = harness
                    .call(&harness.propose_bearer, "list_changes", json!({}))
                    .await?;
                let calls = probe.calls.load(Ordering::SeqCst);
                assert_eq!(calls, 1);
                let clue = format!("list_changes-containment calls={calls} response={failed}");
                assert_eq!(
                    failed["content"].as_array().map(Vec::len),
                    Some(1),
                    "{clue}"
                );
                assert!(is_err(&failed), "{clue}");
                assert_eq!(failed["content"][0]["type"], "text", "{clue}");
                assert_eq!(
                    text(&failed),
                    r#"{"error":{"code":"internal","message":"Internal error"}}"#,
                    "{clue}"
                );

                let recovered = harness
                    .call(&harness.propose_bearer, "list_changes", json!({}))
                    .await?;
                assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
                assert!(!is_err(&recovered));
                assert_eq!(text(&recovered), r#"{"proposals":[]}"#);

                harness.revoke_propose_token()?;
                probe.fail_once.store(true, Ordering::SeqCst);
                let denied = harness
                    .call_response(&harness.propose_bearer, "list_changes", json!({}))
                    .await?;
                assert_eq!(probe.calls.load(Ordering::SeqCst), 2);
                assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
                assert_eq!(
                    denied.body,
                    r#"{"error":{"code":"unauthorized","message":"Authentication required"}}"#
                );
                Ok(())
            })
            .await?
        },
    )
}

mod rust_only {
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use http::StatusCode;
    use plainbase_http::mcp::mcp_routes;
    use serde_json::json;
    use tower::ServiceExt;

    use super::support::mcp::mcp_router_test;
    use super::support::rest::BoxError;
    use super::{FailureProbe, failure_options};

    #[test]
    fn revoked_bearer_leaves_the_repository_failure_armed() -> Result<(), BoxError> {
        let probe = Arc::new(FailureProbe {
            calls: AtomicUsize::new(0),
            fail_once: AtomicBool::new(true),
        });
        mcp_router_test(
            failure_options(probe.clone()),
            |parts, token| Ok(mcp_routes(parts.seal(), token)?),
            async |router, harness| {
                harness.revoke_propose_token()?;
                let mut request =
                    harness.tool_request(&harness.propose_bearer, "list_changes", json!({}))?;
                request
                    .extensions_mut()
                    .insert(IpAddr::V4(Ipv4Addr::LOCALHOST));
                let denied = router.oneshot(request).await?;
                assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
                assert!(probe.fail_once.load(Ordering::SeqCst));
                Ok(())
            },
        )
    }
}
