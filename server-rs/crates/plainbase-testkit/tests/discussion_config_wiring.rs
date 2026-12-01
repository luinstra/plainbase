//! The production discussion facade and restart honor the configured policy for each root.

#[path = "support/discussion_seed.rs"]
mod discussion_seed;

use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::lifecycle::GitMaintenanceTasks;
use plainbase_cli::runtime::{
    IndexRuntimeInputs, ObservedIndexInputs, ServerOpeners, prepare_root_boot_inputs,
};
use plainbase_cli::{
    DiscussionFacades, DiscussionListeners, DiscussionModule, RestModuleInputs,
    ServingDependencies, ServingGraph, checkpoint_module, content_module, create_rest_module,
    discussion_module, history_module, index_module, index_support, proxy_csrf_for_serving,
    repository_module, search_module, security_module, serving_absence,
};
use plainbase_config::ConfigLoader;
use plainbase_domain::discussion::{Comment, CommentId, DiscussionId, EntryName};
use plainbase_domain::page::PageIndex;
use plainbase_domain::principal::Principal;
use plainbase_domain::repository::AuditRepository;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{
    ContentWriteMonitor, DenyReason, DiscussionWriteOutcome, PolicyService, RootedResource,
    ServiceError,
};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_lifecycle::ServerResources;
use plainbase_protocol::DiscussionDetailDto;
use plainbase_testkit::write_page;

use discussion_seed::seed_transport_discussion;

const DOCS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion_config_wiring/docs/page.md"
));
const EXTRA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion_config_wiring/extra/page.md"
));
const CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion_config_wiring/plainbase.toml"
));
const IDS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion_config_wiring/discussion.txt"
));

#[test]
fn production_policy_and_facade_honor_disabled_detail_and_purge_with_an_enabled_sibling() {
    with_discussion_config_tree(|base, id, comment| {
        with_discussion_config_graph(
            base,
            false,
            |snapshot| seed_discussions(base, snapshot, id, comment),
            |discussion, facades, policy, audit| {
                let anonymous = Principal::Anonymous;
                let disabled = RootName::require("extra").unwrap();
                let primary = &RootName::PRIMARY;
                let resource = |root: &RootName| RootedResource {
                    root: Some(root.clone()),
                    resource: "discussion/id".to_owned(),
                };
                assert_eq!(
                    policy
                        .check_discussion_read(&anonymous, &resource(&disabled), false)
                        .unwrap(),
                    Some(DenyReason::DiscussionsDisabled)
                );
                assert_eq!(
                    policy
                        .check_discussion_read(&anonymous, &resource(primary), false)
                        .unwrap(),
                    None
                );

                let detail = facades
                    .transport
                    .detail(&anonymous, id, Some(&disabled), None, 50)
                    .unwrap();
                assert_eq!(detail.reason.as_deref(), Some("disabled_by_config"));
                assert!(!detail.discussions_available);
                assert!(detail.discussion.is_none());
                assert!(detail.comments.is_empty());
                assert!(detail.next.is_none());
                assert!(audit.recent(10).unwrap().is_empty());

                let denied = facades
                    .domain
                    .purge(&anonymous, id, Some(&disabled), comment);
                assert!(
                    matches!(denied, Err(ServiceError::Denied(ref error)) if error.reason == DenyReason::DiscussionsDisabled),
                    "{denied:?}"
                );
                let entries = audit.recent(10).unwrap();
                let [entry] = entries.as_slice() else {
                    panic!("expected one audit entry, got {entries:?}");
                };
                assert_eq!(entry.decision, "denied");

                // The guarded facade's collaborator test counts calls at claim, projection and writer.
                // The production adapters reach page resolution, detail reads and disk through those boundaries.
                let enabled = facades
                    .transport
                    .detail(&anonymous, id, Some(primary), None, 50)
                    .unwrap();
                assert_preserved_comment(&enabled);
                let outcome = facades
                    .domain
                    .purge(&anonymous, id, Some(primary), comment)
                    .unwrap();
                assert!(
                    matches!(outcome, DiscussionWriteOutcome::Done { .. }),
                    "{outcome:?}"
                );
                assert_eq!(
                    audit
                        .recent(10)
                        .unwrap()
                        .into_iter()
                        .map(|entry| entry.decision)
                        .collect::<Vec<_>>(),
                    ["allowed", "denied"]
                );
                assert!(
                    config_comment_path(&base.join("extra"), id, comment)
                        .try_exists()
                        .unwrap()
                );
                assert!(
                    !config_comment_path(&base.join("docs"), id, comment)
                        .try_exists()
                        .unwrap()
                );
                assert_eq!(
                    discussion.sync.scope_roots(),
                    &IndexSet::from([primary.clone()])
                );
            },
        );
    });
}

#[test]
fn production_restart_restores_ids_comments_and_writes_from_preserved_files_after_re_enable() {
    with_discussion_config_tree(|base, id, comment| {
        let extra_root = RootName::require("extra").unwrap();
        let extra_path = base.join("extra");
        let anonymous = Principal::Anonymous;
        with_discussion_config_graph(
            base,
            true,
            |snapshot| seed_discussions(base, snapshot, id, comment),
            |_, facades, _, _| {
                let detail = facades
                    .transport
                    .detail(&anonymous, id, Some(&extra_root), None, 50)
                    .unwrap();
                assert_preserved_comment(&detail);
            },
        );
        let paths = config_file_snapshot(&extra_path);
        with_discussion_config_graph(
            base,
            false,
            |snapshot| assert_eq!(snapshot.pages().len(), 2),
            |_, facades, _, _| {
                let list = facades
                    .transport
                    .root_list(&anonymous, &extra_root, None, 50, None)
                    .unwrap();
                assert_eq!(list.reason.as_deref(), Some("disabled_by_config"));
                assert_eq!(config_file_snapshot(&extra_path), paths);
            },
        );
        with_discussion_config_graph(
            base,
            true,
            |_| {},
            |_, facades, _, _| {
                let detail = || {
                    facades
                        .transport
                        .detail(&anonymous, id, Some(&extra_root), None, 50)
                        .unwrap()
                };
                assert_preserved_comment(&detail());
                let outcome = facades
                    .domain
                    .comment(&anonymous, id, Some(&extra_root), "After re-enable")
                    .unwrap();
                assert!(
                    matches!(outcome, DiscussionWriteOutcome::Done { .. }),
                    "{outcome:?}"
                );
                assert_eq!(detail().comments.len(), 2);
            },
        );
    });
}

fn assert_preserved_comment(detail: &DiscussionDetailDto) {
    let [reply] = detail.comments.as_slice() else {
        panic!("expected one preserved comment, got {:?}", detail.comments);
    };
    assert_eq!(reply.markdown, "Preserved comment\n");
}

fn with_discussion_config_tree(check: impl FnOnce(&Path, &DiscussionId, &CommentId)) {
    let base = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let [id, comment] = IDS.lines().collect::<Vec<_>>()[..] else {
        panic!("expected a discussion ID and a comment ID");
    };
    let id = DiscussionId::require(id).unwrap();
    let comment = CommentId::require(comment).unwrap();
    for (root, page) in [("docs", DOCS), ("extra", EXTRA)] {
        assert_eq!(page.lines().count(), 3);
        write_page(&base.path().join(root), "page.md", page).unwrap();
    }
    check(base.path(), &id, &comment);
}

fn seed_discussions(base: &Path, snapshot: &PageIndex, id: &DiscussionId, comment: &CommentId) {
    for page in snapshot.pages() {
        seed_transport_discussion(
            &base.join(page.root.value()),
            page,
            id.clone(),
            comment.clone(),
        )
        .unwrap();
    }
}

fn with_discussion_config_graph(
    base: &Path,
    enabled: bool,
    prepare: impl FnOnce(&PageIndex),
    check: impl FnOnce(&DiscussionModule, &DiscussionFacades, &PolicyService, &dyn AuditRepository),
) {
    let data = base.join("data");
    let document = CONFIG
        .replace("{docs}", &format!("{:?}", base.join("docs")))
        .replace("{extra}", &format!("{:?}", base.join("extra")))
        .replace("{enabled}", if enabled { "true" } else { "false" });
    write_page(&data, "plainbase.toml", &document).unwrap();
    let env = IndexMap::from([("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned())]);
    let config = ConfigLoader::from_env_and_file(&env, base, base).unwrap();
    let openers = ServerOpeners::new();
    let boot = prepare_root_boot_inputs(
        &config,
        &*openers.open_local,
        Arc::new(GitMaintenanceTasks::inert()),
    )
    .unwrap();
    let mut owner = ServerResources::new();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let repositories = repository_module(&config, &mut owner).unwrap();
        let content_repositories = repositories.content_repositories();
        // The content module arms the local stores' signals against the index's observation epoch.
        let content = content_module(
            &config,
            &boot,
            content_repositories,
            &*openers.open_object,
            &mut owner,
        )
        .unwrap();
        let history = history_module(&boot.history);
        let credentials = security_module(Arc::clone(&repositories.api_tokens));
        let search = search_module(
            &config,
            &mut owner,
            Arc::clone(&content_repositories.id_map),
            boot.policies.clone(),
        )
        .unwrap();
        let support = index_support(content_repositories).unwrap();
        let frontmatter_parser = Arc::clone(&support.frontmatter_parser);
        let citations = support.citations;
        let registry = Arc::new(boot.registry);
        let histories = registry
            .roots()
            .iter()
            .map(|root| {
                (
                    root.name.clone(),
                    Arc::clone(history.providers.get(&root.name).unwrap()),
                )
            })
            .collect();
        let listeners = DiscussionListeners::default();
        let index = index_module(
            IndexRuntimeInputs {
                registry,
                policies: boot.policies,
                stores: content.stores,
                support,
                retirements: Arc::clone(&content_repositories.retirements),
                search_indexer: Some(Arc::clone(&search.indexer)),
            },
            ObservedIndexInputs {
                histories,
                availability: content.availability,
                convergence: content.convergence,
                limbo: content.limbo,
                epochs: content.epoch,
                bindings: content.binding_latch,
                listeners: vec![listeners.publication_listener()],
                page_listeners: vec![listeners.page_reindex_listener()],
            },
            Some(checkpoint_module(Arc::clone(
                &content_repositories.checkpoints,
            ))),
            None,
        )
        .unwrap();
        let dependencies = ServingDependencies::new(
            &config,
            &repositories,
            &index.registry,
            &index.policies,
            &index.id_provider,
        );
        let discussion = discussion_module(
            &config,
            Arc::clone(&index.registry),
            Arc::clone(&index.availability),
            history.providers,
            Arc::new(ContentWriteMonitor::default()),
            dependencies,
            &mut owner,
        )
        .unwrap();
        let absence = serving_absence(&repositories, &index);
        let snapshot = index.builder.rebuild().unwrap();
        prepare(&snapshot);
        discussion.run_boot().unwrap();

        let graph = ServingGraph::from(RestModuleInputs {
            config: &config,
            repositories: &repositories,
            credentials: &credentials,
            index,
            search: &search,
            frontmatter_parser,
            citations,
            write_history: history.write_hook,
            absence,
            discussion: &discussion,
            proxy_csrf: proxy_csrf_for_serving(&repositories).unwrap(),
        });
        let facades = graph.discussion_facades();
        // Observe the policy collected by REST assembly so the direct check uses the served policy.
        let mut policy = None;
        create_rest_module(
            graph,
            EmbeddedFrontend::embedded(),
            |build| build(),
            |_, served| policy = Some(Arc::clone(served)),
            |_| Ok(()),
        )
        .unwrap();
        check(
            &discussion,
            &facades,
            &policy.unwrap(),
            repositories.audit.as_ref(),
        );
    }));
    let shutdown = owner.shutdown();
    if let Err(failure) = result {
        resume_unwind(failure);
    }
    assert!(shutdown.is_clean(), "{:?}", shutdown.failures());
}

fn config_comment_path(root: &Path, id: &DiscussionId, comment: &CommentId) -> PathBuf {
    root.join(".plainbase/discussions").join(id.value()).join(
        EntryName::Comment(Comment {
            id: comment.clone(),
        })
        .file_name(),
    )
}

fn config_file_snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &path, files);
            } else if path.is_file() {
                files.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }

    let mut files = BTreeMap::new();
    visit(root, root, &mut files);
    files
}
