//! Guarded application composition retains supplied dependencies and enforces the selected auth context.

pub mod support;

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::body::{Body, to_bytes};
use axum::response::IntoResponse;
use axum::{Extension, routing::get};
use http::{HeaderMap, Request, StatusCode, header};
use plainbase_config::AuthMode;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::page::{PageId, ProposalId};
use plainbase_domain::principal::{Human, Principal};
use plainbase_domain::repository::{
    DirtyPage, DirtyPageRepository, ProposalRepository, ProposalRow, ProposalSummaryRow, Stage,
    StoreError,
};
use plainbase_domain::root::{RootName, RootedPageId, RootedPath, UnavailableCause};
use plainbase_domain::service::{
    CitationFactory, MissingRootStore, ServiceError, WriteHistoryHook, WritePipeline,
    WritePipelinePorts,
};
use plainbase_domain::theming::{ThemeMode, ThemeStylesheets};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{
    Admitted, HttpAdmission, PrincipalExtraction, READ_TIMEOUT, Resolved, RouteState,
    SESSION_COOKIE_NAME, Source, plainbase_module,
};
use plainbase_markdown::FrontmatterReader;
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use support::rest::{BoxError, TestRouteOptions, test_route_context};
use support::rest_multiroot::finish_rest_fixture;

const DOCUMENT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/guarded-application-factory/doc.md"
));

fn with_graph(block: impl FnOnce(&IndexHarness) -> Result<(), BoxError>) -> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOCUMENT)?),
        |root| {
            let harness = IndexHarness::new(root)?;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                harness.builder.rebuild()?;
                block(&harness)
            }));
            finish_rest_fixture(outcome, [harness.close()])
        },
    )
}

fn page_id(harness: &IndexHarness) -> Result<PageId, BoxError> {
    match harness.builder.current().pages() {
        [page] => Ok(page.id),
        _ => Err("expected one indexed fixture page".into()),
    }
}

fn context(
    harness: &IndexHarness,
    auth_mode: AuthMode,
    options: TestRouteOptions,
) -> Result<RouteState, BoxError> {
    Ok(test_route_context(
        harness,
        harness.search_provider.clone(),
        TestRouteOptions {
            auth_mode,
            policies: Some(harness.policies.clone()),
            resolver: Some(harness.resolver.clone()),
            absence: Some(harness.absence.clone()),
            ..options
        },
    )?
    .seal())
}

fn opened_admission() -> Result<Arc<HttpAdmission>, BoxError> {
    let admission = Arc::new(HttpAdmission::new());
    if !admission.arm()? {
        return Err("fixture admission did not open".into());
    }
    Ok(admission)
}

fn ticket() -> Result<Admitted, BoxError> {
    opened_admission()?
        .try_admit()
        .map_err(|error| error.message().into())
}

async fn page_present(
    state: &RouteState,
    admitted: &Admitted,
    id: PageId,
) -> Result<Result<bool, ServiceError>, BoxError> {
    Ok(request_watchdog(
        state.blocking().run(admitted, move |services| {
            services
                .read()
                .page_by_id(&Principal::Anonymous, id, None)
                .map(|read| read.is_some())
        }),
        REQUEST_DEADLINE,
    )
    .await??)
}

#[test]
fn the_returned_graph_keeps_the_supplied_holders() -> Result<(), BoxError> {
    with_graph(|harness| {
        let themes: Arc<dyn ThemeStylesheets> = Arc::new(UnusedThemes);
        let state = context(
            harness,
            AuthMode::Builtin,
            TestRouteOptions {
                themes: Some(themes.clone()),
                ..TestRouteOptions::default()
            },
        )?;
        let id = page_id(harness)?;
        assert!(Arc::ptr_eq(
            &state.inputs().availability,
            &harness.availability
        ));
        assert!(Arc::ptr_eq(
            &state.inputs().convergence,
            &harness.convergence
        ));
        assert!(Arc::ptr_eq(&state.inputs().limbo, &harness.limbo));
        runtime().block_on(async {
            let admitted = ticket()?;
            // Services lend the trait object, so compare its data address while both owners live.
            assert!(
                request_watchdog(
                    state.blocking().run(&admitted, move |services| {
                        std::ptr::addr_eq(services.themes(), themes.as_ref())
                    }),
                    REQUEST_DEADLINE
                )
                .await??
            );
            assert!(page_present(&state, &admitted, id).await??);
            Ok(())
        })
    })
}

#[test]
fn a_known_page_refuses_after_the_supplied_root_becomes_unavailable() -> Result<(), BoxError> {
    with_graph(|harness| {
        let state = context(harness, AuthMode::Builtin, TestRouteOptions::default())?;
        let root = RootName::PRIMARY;
        let id = page_id(harness)?;
        runtime().block_on(async {
            let admitted = ticket()?;
            assert!(page_present(&state, &admitted, id).await??);
            harness
                .availability
                .mark_unavailable(&root, UnavailableCause::Vanished);
            let refusal = page_present(&state, &admitted, id).await?;
            let Err(ServiceError::RootUnavailable(unavailable)) = refusal else {
                panic!("expected RootUnavailable, got {refusal:?}");
            };
            assert_eq!(unavailable.root, root);
            Ok(())
        })
    })
}

#[test]
fn convergence_and_limbo_changes_remain_visible_through_the_returned_context()
-> Result<(), BoxError> {
    with_graph(|harness| {
        let state = context(harness, AuthMode::Builtin, TestRouteOptions::default())?;
        let root = RootName::PRIMARY;
        let id = page_id(harness)?;
        let directory = harness
            .root_registry
            .primary()
            .local_path()
            .ok_or("missing local fixture root")?;

        state.inputs().convergence.record(&root, false);
        assert!(!state.inputs().convergence.is_whole(&root));
        state.inputs().convergence.record(&root, true);
        assert!(state.inputs().convergence.is_whole(&root));

        fs::remove_file(directory.join("doc.md"))?;
        harness.builder.rebuild()?;
        assert!(state.inputs().limbo.holds(&root, id));

        let restored = DOCUMENT.replacen("---\n", &format!("---\nid: {}\n", id.value()), 1);
        write_page(directory, "doc.md", &restored)?;
        harness.builder.rebuild()?;
        assert!(!state.inputs().limbo.holds(&root, id));
        Ok(())
    })
}

#[test]
fn construction_does_not_invoke_the_deferred_proposal_cycle_or_external_writer()
-> Result<(), BoxError> {
    with_graph(|harness| {
        let writer = Arc::new(CallCounter::default());
        let proposals = Arc::new(CallCounter::default());
        let store = harness.stores(&RootName::PRIMARY)?;
        let write_pipeline = WritePipeline::new(WritePipelinePorts {
            stores: Arc::new(move |root| {
                if *root == RootName::PRIMARY {
                    Ok(store.clone())
                } else {
                    Err(MissingRootStore(root.clone()))
                }
            }),
            index_builder: harness.builder.clone(),
            citations: CitationFactory,
            frontmatter_parser: Arc::new(FrontmatterReader),
            dirty_pages: writer.clone(),
            id_map: harness.id_map.clone(),
            alias_registry: harness.registry.clone(),
            availability: harness.availability.clone(),
            history_hook: writer.clone(),
            policies: harness.policies.clone(),
            monitor: Arc::default(),
        });
        context(
            harness,
            AuthMode::Builtin,
            TestRouteOptions {
                write_pipeline: Some(write_pipeline),
                proposal_repository: Some(proposals.clone()),
                ..TestRouteOptions::default()
            },
        )?;
        assert_eq!(writer.0.load(Ordering::Relaxed), 0);
        assert_eq!(proposals.0.load(Ordering::Relaxed), 0);
        Ok(())
    })
}

#[test]
fn the_real_session_cookie_is_honored_only_by_the_builtin_derived_context() -> Result<(), BoxError>
{
    with_graph(|harness| {
        let user_id = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
        let session = harness.session_service.create(user_id)?;
        let builtin = context(harness, AuthMode::Builtin, TestRouteOptions::default())?;
        let off = context(harness, AuthMode::Off, TestRouteOptions::default())?;
        runtime().block_on(async {
            assert!(builtin.inputs().builtin_auth_enabled());
            assert!(!builtin.inputs().proxy_auth_enabled());
            let extraction = capture_extraction(builtin, &session.plaintext).await?;
            let PrincipalExtraction::Resolved(resolved) = extraction else {
                panic!("expected a resolved cookie principal, got {extraction:?}");
            };
            assert_eq!(
                resolved.principal,
                Principal::Human(Human {
                    issuer: "builtin".into(),
                    external_id: user_id.into(),
                })
            );
            assert_eq!(resolved.source, Some(Source::Cookie));
            assert!(resolved.csrf_token.as_deref() == Some(session.csrf_token.as_slice()));

            assert!(!off.inputs().builtin_auth_enabled());
            assert!(!off.inputs().proxy_auth_enabled());
            assert_eq!(
                capture_extraction(off, &session.plaintext).await?,
                PrincipalExtraction::Resolved(Resolved::without_source(Principal::Anonymous),)
            );
            Ok(())
        })
    })
}

async fn capture_extraction(
    state: RouteState,
    cookie: &str,
) -> Result<PrincipalExtraction, BoxError> {
    let admission = opened_admission()?;
    let router = plainbase_module(
        state.clone(),
        EmbeddedFrontend::embedded(),
        None,
        CancellationToken::new(),
    )?
    .into_router(admission.clone(), READ_TIMEOUT);
    // Add the fixture route to the composed module and use its installed extractor on the blocking pool.
    let router = router.route(
        "/capture",
        get(move |headers: HeaderMap| async move {
            let Ok(admitted) = admission.try_admit() else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            match state
                .blocking()
                .run(&admitted, move |services| {
                    services.extract(&headers, "127.0.0.1")
                })
                .await
            {
                Ok(Ok(extraction)) => (Extension(extraction), "ok").into_response(),
                Ok(Err(error)) => {
                    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()).into_response()
                }
                Err(error) => error.into_response(),
            }
        }),
    );
    let request = Request::get("/capture")
        .header(header::COOKIE, format!("{SESSION_COOKIE_NAME}={cookie}"))
        .body(Body::empty())?;
    let mut response = request_watchdog(router.oneshot(request), REQUEST_DEADLINE).await??;
    assert_eq!(response.status(), StatusCode::OK);
    let extraction = response.extensions_mut().remove::<PrincipalExtraction>();
    let bytes =
        request_watchdog(to_bytes(response.into_body(), usize::MAX), REQUEST_DEADLINE).await??;
    assert_eq!(plainbase_domain::compat::decode_to_string(&bytes), "ok");
    extraction.ok_or_else(|| "the capture route did not record an extraction".into())
}

mod rust_only {
    use super::*;

    #[test]
    fn enforced_builtin_factory_refuses_an_anonymous_page_read() -> Result<(), BoxError> {
        with_graph(|harness| {
            let id = page_id(harness)?;
            let state = context(
                harness,
                AuthMode::Builtin,
                TestRouteOptions {
                    enforced: true,
                    ..TestRouteOptions::default()
                },
            )?;
            let router = plainbase_module(
                state,
                EmbeddedFrontend::embedded(),
                None,
                CancellationToken::new(),
            )?
            .into_router(opened_admission()?, READ_TIMEOUT);
            let request =
                Request::get(format!("/api/v1/pages/{}", id.value())).body(Body::empty())?;
            let response = runtime()
                .block_on(request_watchdog(router.oneshot(request), REQUEST_DEADLINE))??;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            Ok(())
        })
    }
}

struct UnusedThemes;

impl ThemeStylesheets for UnusedThemes {
    fn definition(&self, _: ThemeMode) -> Vec<u8> {
        panic!("reading an unscripted theme")
    }

    fn r#override(&self) -> Vec<u8> {
        panic!("reading an unscripted theme override")
    }
}

// The concrete writer and proposal service reach these ports for external work.
// Unscripted calls return inert values while still recording the interaction.
#[derive(Default)]
struct CallCounter(AtomicUsize);

macro_rules! count_calls {
    ($($method:ident($($arg:ident: $ty:ty),*) -> $output:ty;)*) => {
        $(fn $method(&self, $($arg: $ty),*) -> $output {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Default::default())
        })*
    };
}

impl DirtyPageRepository for CallCounter {
    count_calls! {
        mark(_id: PageId, _path: &RootedPath, _hash: &str, _stage: Stage) -> Result<(), StoreError>;
        all() -> Result<Vec<DirtyPage>, StoreError>;
        is_dirty(_path: &RootedPath) -> Result<bool, StoreError>;
        get(_id: &RootedPageId) -> Result<Option<DirtyPage>, StoreError>;
        clear(_id: &RootedPageId) -> Result<(), StoreError>;
    }
}

impl WriteHistoryHook for CallCounter {
    count_calls! {
        commit(_root: &RootName, _path: &TreePath, _bytes: &[u8], _author: Option<&CommitIdentity>, _committer: Option<&CommitIdentity>) -> Result<Option<String>, HistoryError>;
    }
}

impl ProposalRepository for CallCounter {
    count_calls! {
        insert(_row: ProposalRow) -> Result<(), StoreError>;
        find_by_id(_id: ProposalId) -> Result<Option<ProposalRow>, StoreError>;
        all() -> Result<Vec<ProposalSummaryRow>, StoreError>;
        reject(_id: ProposalId, _issuer: &str, _external: &str, _comment: Option<&str>, _at: OffsetDateTime) -> Result<bool, StoreError>;
        claim_applying(_id: ProposalId) -> Result<bool, StoreError>;
        reconcile_applying_to_pending() -> Result<i32, StoreError>;
        mark_applied(_id: ProposalId, _commit: Option<&str>, _reason: Option<&str>, _issuer: Option<&str>, _external: Option<&str>, _at: OffsetDateTime) -> Result<bool, StoreError>;
        mark_conflicted(_id: ProposalId, _reason: Option<&str>, _issuer: Option<&str>, _external: Option<&str>, _at: OffsetDateTime) -> Result<bool, StoreError>;
        mark_failed(_id: ProposalId, _reason: &str, _issuer: Option<&str>, _external: Option<&str>, _at: OffsetDateTime) -> Result<bool, StoreError>;
        fail_conflicted(_id: ProposalId, _reason: &str, _at: OffsetDateTime) -> Result<bool, StoreError>;
        rebase_to_pending(_id: ProposalId, _hash: &str, _diff: &str, _path: &TreePath) -> Result<bool, StoreError>;
        mark_pending_from_applying(_id: ProposalId) -> Result<bool, StoreError>;
        all_applying() -> Result<Vec<ProposalRow>, StoreError>;
    }
}
