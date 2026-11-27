//! Port of `frameworks/koin/DiscussionModuleTest.kt`.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::{DiscussionListeners, DiscussionModule, discussion_module};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::discussion::{DiscussionId, DiscussionIndex};
use plainbase_domain::history::{HistoryProvider, HistoryProviders};
use plainbase_domain::kt::SystemClock;
use plainbase_domain::root::{
    HistoryMode, Root, RootAvailability, RootBackend, RootName, RootRegistry, RootStoreEntry,
    RootStores,
};
use plainbase_domain::service::{
    ContentWriteMonitor, DiscussionFacade, DiscussionReparserError, PolicyService,
    ProposalAuthorLabeler, RootStoreError, ServiceError,
};
use plainbase_fs::UnknownDiscussionRoot;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::ObservedIndexRuntime;
use plainbase_lifecycle::ServerResources;
use plainbase_protocol::DiscussionTransportFacade;
use plainbase_testkit::IndexHarness;

fn config(docs: PathBuf, data: PathBuf) -> PlainbaseConfig {
    PlainbaseConfig::new(docs, data, "127.0.0.1".into(), 8080)
}

fn local_root(name: RootName, path: impl Into<PathBuf>) -> Root {
    Root::new(
        name,
        RootBackend::Local { path: path.into() },
        true,
        HistoryMode::Off,
    )
}

fn with_discussion_module(
    config: &PlainbaseConfig,
    registry: Arc<RootRegistry>,
    availability: Arc<RootAvailability>,
    check: impl FnOnce(&DiscussionModule),
) {
    let histories = HistoryProviders::new(
        registry
            .roots()
            .iter()
            .map(|root| {
                let provider: Arc<dyn HistoryProvider> = Arc::new(NoOpHistoryProvider);
                (root.name.clone(), provider)
            })
            .collect(),
    );
    let mut resources = ServerResources::new();
    let module = discussion_module(
        config,
        registry,
        availability,
        Arc::new(histories),
        Arc::new(ContentWriteMonitor::default()),
        &mut resources,
    );
    // Close the owned database before deleting its directory, even when a check fails.
    let result = catch_unwind(AssertUnwindSafe(|| check(module.as_ref().unwrap())));
    let report = resources.shutdown();
    if let Err(failure) = result {
        resume_unwind(failure);
    }
    assert!(report.is_clean(), "{:?}", report.failures());
}

#[test]
fn transport_and_domain_aliases_resolve_to_the_same_guarded_singleton() {
    let base = tempfile::tempdir().unwrap();
    let docs = base.path().join("docs");
    fs::create_dir(&docs).unwrap();
    let harness = IndexHarness::new(&docs).unwrap();
    let config = config(docs, base.path().join("data"));
    let sources = RootStores::new(IndexMap::from([(
        RootName::PRIMARY,
        RootStoreEntry {
            store: harness.stores(&RootName::PRIMARY).unwrap(),
            manifests: None,
        },
    )]));
    let runtime = ObservedIndexRuntime {
        builder: harness.builder.clone(),
        registry: harness.root_registry.clone(),
        stores: sources,
        histories: HistoryProviders::new(IndexMap::from([(
            RootName::PRIMARY,
            Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
        )])),
        availability: harness.availability.clone(),
        convergence: harness.convergence.clone(),
        limbo: harness.limbo.clone(),
        epochs: harness.epochs.clone(),
        bindings: harness.bindings.clone(),
        identity: harness.identity.clone(),
        id_provider: harness.identity_provider.clone(),
        alias_registry: harness.registry.clone(),
        policies: harness.policies.clone(),
    };
    let policy = Arc::new(PolicyService::new(
        harness.role_repository.clone(),
        harness.api_token_repository.clone(),
        harness.audit_repository.clone(),
        harness.identity_provider.clone(),
        Arc::new(SystemClock),
        false,
        |_| true,
    ));
    let labeler = Arc::new(ProposalAuthorLabeler::new(
        harness.api_token_repository.clone(),
        harness.user_repository.clone(),
    ));

    with_discussion_module(
        &config,
        harness.root_registry.clone(),
        harness.availability.clone(),
        |module| {
            let resolve = || {
                module.facades(
                    &runtime,
                    policy.clone(),
                    harness.resolver.clone(),
                    harness.absence.clone(),
                    labeler.clone(),
                )
            };
            let facades = resolve();
            let guarded_transport: Arc<dyn DiscussionTransportFacade> = facades.guarded.clone();
            let guarded_domain: Arc<dyn DiscussionFacade> = facades.guarded;
            assert!(Arc::ptr_eq(&facades.transport, &guarded_transport));
            assert!(Arc::ptr_eq(&facades.domain, &guarded_domain));

            let domain = resolve().domain;
            assert!(std::ptr::addr_eq(
                Arc::as_ptr(&facades.transport),
                Arc::as_ptr(&domain)
            ));
        },
    );
}

#[test]
fn the_discussion_listeners_are_one_registered_instance() {
    let listeners = DiscussionListeners::default();
    let publication = listeners.publication_listener();
    let reindex = listeners.page_reindex_listener();

    // The two listener traits have different vtables for the same allocation.
    assert!(std::ptr::addr_eq(
        Arc::as_ptr(&publication),
        Arc::as_ptr(&reindex)
    ));
}

#[test]
fn the_discussion_index_single_is_the_synced_index() {
    let base = tempfile::tempdir().unwrap();
    let docs = base.path().join("docs");
    let registry = Arc::new(RootRegistry::of(vec![local_root(RootName::PRIMARY, &docs)]).unwrap());
    let config = config(docs, base.path().join("data"));
    with_discussion_module(
        &config,
        registry,
        Arc::new(RootAvailability::new(Arc::new(SystemClock))),
        |module| {
            let synced: Arc<dyn DiscussionIndex> = module.synced_index.clone();
            assert!(Arc::ptr_eq(&module.index(), &synced));
        },
    );
}

#[test]
fn the_boot_and_index_share_the_full_read_limiter() {
    let base = tempfile::tempdir().unwrap();
    let docs = Path::new("/roots/docs");
    let registry = Arc::new(RootRegistry::of(vec![local_root(RootName::PRIMARY, docs)]).unwrap());
    let config = config(docs.to_owned(), base.path().join("discussion-module"));
    with_discussion_module(
        &config,
        registry,
        Arc::new(RootAvailability::new(Arc::new(SystemClock))),
        |module| {
            let index_reads = module.synced_index.full_reads();
            assert!(Arc::ptr_eq(module.boot.full_reads(), index_reads));
            assert!(Arc::ptr_eq(index_reads, module.full_reads()));
        },
    );
}

#[test]
fn real_discussion_module_scope_excludes_disabled_local_roots_from_store_sync_and_reparser() {
    let base = tempfile::Builder::new()
        .prefix("pb-discussion-module-scope")
        .tempdir()
        .unwrap();
    let docs = base.path().join("docs");
    let extra = base.path().join("extra");
    fs::create_dir(&docs).unwrap();
    fs::create_dir(&extra).unwrap();
    let enabled = RootName::PRIMARY;
    let disabled = RootName::require("extra").unwrap();
    let registry = Arc::new(
        RootRegistry::of(vec![
            local_root(enabled.clone(), &docs),
            Root {
                discussions_enabled: false,
                ..local_root(disabled.clone(), extra)
            },
        ])
        .unwrap(),
    );
    let config = config(docs, base.path().join("data"));
    let [id] = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/discussion-module/scope-discussion-id.txt"
    ))
    .lines()
    .collect::<Vec<_>>()[..] else {
        panic!("expected one discussion ID for the scope check");
    };
    let id = DiscussionId::require(id).unwrap();

    with_discussion_module(
        &config,
        registry,
        Arc::new(RootAvailability::new(Arc::new(SystemClock))),
        |module| {
            assert_eq!(module.sync.scope_roots(), &IndexSet::from([enabled]));

            let reparse = module.reparser.reparse_root(&disabled, true).unwrap_err();
            let ServiceError::Internal(reparse) = reparse else {
                panic!("expected a reparser scope refusal, got {reparse:?}");
            };
            assert!(matches!(
                reparse.downcast_ref::<DiscussionReparserError>(),
                Some(DiscussionReparserError::NotADiscussionRoot(_))
            ));

            let read = module.store.read(&disabled, &id, None).unwrap_err();
            let RootStoreError::Other(read) = read else {
                panic!("expected a store scope refusal, got {read:?}");
            };
            assert!(read.is::<UnknownDiscussionRoot>());
        },
    );
}
