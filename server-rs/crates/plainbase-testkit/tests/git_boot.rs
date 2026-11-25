//! Ports of the discussion boot tests that run over a real Git repository, from
//! `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionBootTest.kt`, and of the Git attribution tests
//! in `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProposalApplyAuthzRouteTest.kt`, which drive the guarded
//! facades over the real index and provider with no HTTP. A Rust-only test boots over a provider whose repo path
//! resolver is not armed yet.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "support/log_capture.rs"]
pub mod log_capture;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock, Weak};

use indexmap::{IndexMap, IndexSet};
use plainbase_cli::runtime::DeferredObjectHistory;
use plainbase_domain::content::TreePath;
use plainbase_domain::discussion::{
    COLLECTION_DIR, Comment, DiscussionId, DiscussionRow, DiscussionRows, EntriesRead, EntryName,
    EntryPath, RESERVED_COLLECTION_ROOT, StoreWrite,
};
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider, HistoryProviders};
use plainbase_domain::kt::{self, Clock, SystemClock};
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{AgentMode, ProposalRepository, Role, RoleRepository};
use plainbase_domain::root::{
    HistoryMode, Root, RootAvailability, RootBackend, RootName, RootRegistry, RootStoreEntry,
    RootStores,
};
use plainbase_domain::service::{
    ApplyOutcome, CitationFactory, CommitGlob, ContentWriteMonitor, Create, CreateIntent,
    CreateOutcome, DiscussionFullReads, DiscussionReparser, DiscussionSyncState, Edit, IdProvider,
    PolicyService, ProposalAuthorLabeler, ProposalFacade, ProposalService, ProposeCommand,
    RootSync, UuidV7IdProvider, UuidV7ProposalIdProvider, WriteHistoryHook, WriteOrigin,
};
use plainbase_fs::LocalDiscussionStore;
use plainbase_git::RepoPathError;
use plainbase_guard::{
    GuardedMutatingFacade, GuardedMutatingFacadePorts, GuardedProposalFacade,
    GuardedProposalFacadePorts, IndexProposalBaseReader,
};
use plainbase_http::routes::compose_document;
use plainbase_store::discussion::{
    DiscussionBoot, DiscussionBootInputs, DiscussionDb, JdbcDiscussionRows,
};
use plainbase_testkit::{DiscussionWorld, IndexHarness, IndexHarnessOptions, write_page};
use time::OffsetDateTime;
use tracing::Level;

use git_oracle::{GitOracle, OracleCommit};
use git_repo::{GitRepo, install_script};
use log_capture::LogCapture;
use provider::{ProviderOver, provider_over};

const CLEAN_FILTER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/git_boot/clean-filter.sh"
));

const DOC_BODY: &str = "---\ntitle: Doc\n---\n\n# Doc\n\nbody.\n";
const EDITED_BODY: &str = "---\ntitle: Doc\n---\n\n# Doc\n\nedited body.\n";

struct BootClock;

impl Clock for BootClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap()
    }
}

/// Boots discussions once over the repository's work tree as the primary root, with the derived database in its
/// git-home, as the JVM fixture's world at a content path does. Returns the root's sync state and its indexed rows.
fn boot(
    repo: &GitRepo,
    store: Arc<LocalDiscussionStore>,
    history: Arc<dyn HistoryProvider>,
) -> (RootSync, Vec<DiscussionRow>) {
    let root = Root::new(
        RootName::PRIMARY,
        RootBackend::Local {
            path: repo.root().to_owned(),
        },
        true,
        HistoryMode::Off,
    );
    let db = Arc::new(DiscussionDb::new(&repo.home().join("discussions.db")).unwrap());
    let rows = Arc::new(JdbcDiscussionRows::new(db.clone()));
    let sync = DiscussionSyncState::new([RootName::PRIMARY]);
    let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
    let reparser = DiscussionReparser::new(
        IndexSet::from([RootName::PRIMARY]),
        rows.clone(),
        store.clone(),
        full_reads.clone(),
    );
    DiscussionBoot::new(store, full_reads, Arc::new(ContentWriteMonitor::default()))
        .run(&DiscussionBootInputs {
            rows: rows.as_ref(),
            reparser: &reparser,
            sync: &sync,
            availability: &RootAvailability::new(Arc::new(BootClock)),
            registry: &RootRegistry::of(vec![root]).unwrap(),
            clock: &BootClock,
            histories: &HistoryProviders::new(IndexMap::from([(RootName::PRIMARY, history)])),
        })
        .unwrap();
    let state = (
        sync.current(&RootName::PRIMARY).unwrap(),
        rows.rows_after(&RootName::PRIMARY, None, 200).unwrap(),
    );
    db.close().unwrap();
    state
}

fn discussion_store(repo: &GitRepo) -> Arc<LocalDiscussionStore> {
    Arc::new(
        LocalDiscussionStore::new(IndexMap::from([(
            RootName::PRIMARY,
            repo.root().to_owned(),
        )]))
        .unwrap(),
    )
}

fn git_provider(repo: &GitRepo) -> Arc<dyn HistoryProvider> {
    Arc::new(provider_over(repo.executor(), repo.root(), repo.home()))
}

fn tree_path(value: &str) -> TreePath {
    TreePath::require(value).unwrap()
}

fn discussion_id(number: u32) -> DiscussionId {
    DiscussionWorld::discussion_id(number).unwrap()
}

fn discussion_directory(root: &Path, id: &DiscussionId) -> PathBuf {
    root.join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value())
}

fn discussion_file(root: &Path, id: &DiscussionId, name: &EntryName) -> PathBuf {
    discussion_directory(root, id).join(name.file_name())
}

fn discussion_path(id: &DiscussionId, name: &EntryName) -> TreePath {
    tree_path(&format!(
        "{RESERVED_COLLECTION_ROOT}/{COLLECTION_DIR}/{}/{}",
        id.value(),
        name.file_name()
    ))
}

fn write_discussion(root: &Path, id: &DiscussionId, bytes: &[u8]) {
    fs::create_dir_all(discussion_directory(root, id)).unwrap();
    fs::write(discussion_file(root, id, &EntryName::Marker), bytes).unwrap();
}

/// Purges the discussion's only entry through the real store and returns the tombstone's file name.
fn purge_only_entry(store: &LocalDiscussionStore, id: &DiscussionId) -> String {
    let EntriesRead::Present { entries, .. } = store.read(&RootName::PRIMARY, id, None).unwrap()
    else {
        panic!("expected the discussion's entries");
    };
    let [entry] = entries.as_slice() else {
        panic!("expected exactly one entry");
    };
    let entry_path = EntryPath {
        id: id.clone(),
        name: entry.name.clone(),
    };
    let StoreWrite::Written(write) = store
        .purge(&RootName::PRIMARY, &entry_path, &entry.version)
        .unwrap()
    else {
        panic!("expected the purge to write a tombstone");
    };
    write.tombstone.unwrap().file_name
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn head(repo: &GitRepo) -> OracleCommit {
    GitOracle::open(repo.root()).commit("HEAD")
}

fn head_blob(repo: &GitRepo, path: &TreePath) -> Option<Vec<u8>> {
    GitOracle::open(repo.root()).blob_bytes(&head(repo), &path.value())
}

/// Hermetic raw Git for the live index, which the oracle does not read.
fn cached_names(root: &Path, pathspec: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--cached", "--name-only", "--"])
        .args(pathspec)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    assert!(output.status.success(), "git diff failed: {output:?}");
    kt::decode_to_string(&output.stdout)
}

#[test]
fn an_uncommitted_discussion_is_committed_at_boot() {
    let repo = GitRepo::new();
    let id = discussion_id(0x49);
    let bytes = b"offline marker edit\n";
    write_discussion(repo.root(), &id, bytes);
    let provider = git_provider(&repo);
    provider.prepare().unwrap();

    boot(&repo, discussion_store(&repo), provider);

    assert_eq!(
        head_blob(&repo, &discussion_path(&id, &EntryName::Marker)).as_deref(),
        Some(&bytes[..])
    );
    let message = head(&repo).message;
    let subject = message.split(|&byte| byte == b'\n').next().unwrap();
    assert_eq!(
        subject,
        format!("discussion: reconcile {}", id.value()).as_bytes()
    );
}

#[test]
fn an_ignored_discussion_file_converges() {
    let repo = GitRepo::new();
    let id = discussion_id(0x50);
    let path = discussion_path(&id, &EntryName::Marker);
    let ignore_bytes = format!("{}\n", path.value()).into_bytes();
    fs::write(repo.root().join(".gitignore"), &ignore_bytes).unwrap();
    let provider = git_provider(&repo);
    provider.prepare().unwrap();
    provider
        .commit(&tree_path(".gitignore"), &ignore_bytes, None, None)
        .unwrap();
    let bytes = b"gitignored offline discussion\n";
    write_discussion(repo.root(), &id, bytes);

    boot(&repo, discussion_store(&repo), provider);

    assert_eq!(head_blob(&repo, &path).as_deref(), Some(&bytes[..]));
}

#[test]
fn a_staged_only_difference_converges() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let provider = git_provider(&repo);
    provider.prepare().unwrap();
    provider
        .commit(&tree_path("baseline.txt"), b"baseline\n", None, None)
        .unwrap();
    fs::write(
        repo.root().join("staged-only.txt"),
        "staged but not in HEAD\n",
    )
    .unwrap();
    assert!(exec.run(&["add", "staged-only.txt"], &[], None, None).ok());
    let id = discussion_id(0x51);
    let bytes = b"discussion put beside staged work\n";
    write_discussion(repo.root(), &id, bytes);
    let path = discussion_path(&id, &EntryName::Marker);
    let entry = path.value();
    assert!(
        exec.run(&["add", "--", entry.as_str()], &[], None, None)
            .ok()
    );

    boot(&repo, discussion_store(&repo), provider);

    assert!(
        !GitOracle::open(repo.root())
            .tree_paths(&head(&repo))
            .contains(&"staged-only.txt".to_owned())
    );
    assert!(cached_names(repo.root(), &[]).contains("staged-only.txt"));
    assert_eq!(kt::trim(&cached_names(repo.root(), &[entry.as_str()])), "");
    assert_eq!(head_blob(&repo, &path).as_deref(), Some(&bytes[..]));
}

#[test]
fn a_planted_clean_filter_never_runs() {
    let repo = GitRepo::new();
    let exec = repo.executor();
    let id = discussion_id(0x52);
    let path = discussion_path(&id, &EntryName::Marker);
    // The fixture writes its sentinel beside itself, which is this path.
    let sentinel = repo.root().join("clean-filter-ran");
    let script = repo.root().join("clean-filter.sh");
    install_script(&script, CLEAN_FILTER);
    let attribute_bytes = format!("{} filter=sentinel\n", path.value()).into_bytes();
    fs::write(repo.root().join(".gitattributes"), &attribute_bytes).unwrap();
    let provider = git_provider(&repo);
    provider.prepare().unwrap();
    provider
        .commit(&tree_path(".gitattributes"), &attribute_bytes, None, None)
        .unwrap();
    let script_value = script.to_str().unwrap();
    assert!(
        exec.run(
            &["config", "--local", "filter.sentinel.clean", script_value],
            &[],
            None,
            None
        )
        .ok()
    );
    // Through the provider's own executor, so the filter is armed for the Git the provider runs.
    let attribute = exec.run(
        &["check-attr", "filter", "--", &path.value()],
        &[],
        None,
        None,
    );
    assert!(attribute.stdout_text().contains("filter: sentinel"));
    let bytes = b"clean filter must not change this\n";
    write_discussion(repo.root(), &id, bytes);

    boot(&repo, discussion_store(&repo), provider);

    assert!(!exists(&sentinel));
    assert_eq!(head_blob(&repo, &path).as_deref(), Some(&bytes[..]));
}

#[test]
fn a_tracked_file_missing_from_the_worktree_is_never_committed_as_a_deletion() {
    let repo = GitRepo::new();
    let id = discussion_id(0x53);
    let path = discussion_path(&id, &EntryName::Marker);
    let bytes = b"tracked before worktree loss\n";
    let sibling = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(0x153).unwrap(),
    });
    let sibling_bytes = b"tracked sibling comment\n";
    write_discussion(repo.root(), &id, bytes);
    fs::write(discussion_file(repo.root(), &id, &sibling), sibling_bytes).unwrap();
    let provider = git_provider(&repo);
    provider.prepare().unwrap();
    provider.commit(&path, bytes, None, None).unwrap();
    provider
        .commit(&discussion_path(&id, &sibling), sibling_bytes, None, None)
        .unwrap();
    fs::remove_file(discussion_file(repo.root(), &id, &EntryName::Marker)).unwrap();

    boot(&repo, discussion_store(&repo), provider);

    assert!(!exists(&discussion_file(
        repo.root(),
        &id,
        &EntryName::Marker
    )));
    assert!(exists(&discussion_file(repo.root(), &id, &sibling)));
    assert_eq!(head_blob(&repo, &path).as_deref(), Some(&bytes[..]));
    let oracle = GitOracle::open(repo.root());
    let touching = oracle
        .head_commits()
        .iter()
        .filter(|commit| oracle.changed_paths(commit).contains(&path.value()))
        .count();
    assert_eq!(touching, 1);
}

#[test]
fn a_tombstone_head_does_not_track_is_kept() {
    let repo = GitRepo::new();
    let id = discussion_id(0x55);
    write_discussion(repo.root(), &id, b"never committed target\n");
    let provider = git_provider(&repo);
    provider.prepare().unwrap();
    provider
        .commit(
            &tree_path("baseline.txt"),
            b"unrelated commit\n",
            None,
            None,
        )
        .unwrap();
    let store = discussion_store(&repo);
    let tombstone = purge_only_entry(&store, &id);

    boot(&repo, store, provider);

    assert!(!exists(&discussion_file(
        repo.root(),
        &id,
        &EntryName::Marker
    )));
    assert!(exists(
        &discussion_directory(repo.root(), &id).join(tombstone)
    ));
}

#[test]
fn a_fresh_repo_crash_converges_at_boot() {
    let repo = GitRepo::new();
    let id = discussion_id(0x34);
    let bytes = b"crash residue marker\n";
    write_discussion(repo.root(), &id, bytes);
    let provider = git_provider(&repo);
    provider.prepare().unwrap();

    boot(&repo, discussion_store(&repo), provider);

    let committed = head_blob(&repo, &discussion_path(&id, &EntryName::Marker)).unwrap();
    assert_eq!(
        kt::decode_to_string(&committed),
        kt::decode_to_string(bytes)
    );
}

#[test]
fn a_tombstone_whose_purge_never_committed_is_restored() {
    let repo = GitRepo::new();
    let id = discussion_id(0x35);
    let bytes = b"tracked marker before interrupted purge\n";
    write_discussion(repo.root(), &id, bytes);
    let provider = git_provider(&repo);
    provider
        .commit(&discussion_path(&id, &EntryName::Marker), bytes, None, None)
        .unwrap();
    let store = discussion_store(&repo);
    purge_only_entry(&store, &id);

    boot(&repo, store, provider);

    assert_eq!(
        fs::read(discussion_file(repo.root(), &id, &EntryName::Marker)).unwrap(),
        bytes
    );
    assert!(
        fs::read_dir(discussion_directory(repo.root(), &id))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".pbpurge."))
    );
}

#[test]
fn an_unarmed_resolver_restores_no_tombstone_and_reconciles_no_batch() {
    let repo = GitRepo::new();
    let tracked = discussion_id(0x60);
    let tracked_bytes = b"tracked marker the boot could restore\n";
    write_discussion(repo.root(), &tracked, tracked_bytes);
    git_provider(&repo)
        .commit(
            &discussion_path(&tracked, &EntryName::Marker),
            tracked_bytes,
            None,
            None,
        )
        .unwrap();
    let store = discussion_store(&repo);
    let tombstone =
        discussion_directory(repo.root(), &tracked).join(purge_only_entry(&store, &tracked));
    let offline = discussion_id(0x61);
    let offline_bytes = b"offline marker the boot could commit\n";
    write_discussion(repo.root(), &offline, offline_bytes);
    let oracle = GitOracle::open(repo.root());
    let before = oracle.resolve("HEAD");

    // The repo path comes from object history whose callbacks are not armed yet, so every lookup fails.
    let deferred = Arc::new(DeferredObjectHistory::new());
    let unarmed: Arc<dyn HistoryProvider> = Arc::new(
        ProviderOver {
            repo_path: Some(Arc::new(move |path| {
                deferred
                    .repo_path(path)
                    .map_err(|failure| RepoPathError::new(failure.to_string()))
            })),
            ..ProviderOver::default()
        }
        .build(repo.executor(), repo.root(), repo.home()),
    );
    let warnings = LogCapture::new(Level::WARN, None);
    let (sync, rows) =
        tracing::subscriber::with_default(warnings.clone(), || boot(&repo, store.clone(), unarmed));

    assert_eq!(sync, RootSync::Synced { generation: 0 });
    assert_eq!(rows.len(), 2);
    assert_eq!(oracle.resolve("HEAD"), before);
    assert_eq!(oracle.head_commits().len(), 1);
    assert!(!exists(&discussion_file(
        repo.root(),
        &tracked,
        &EntryName::Marker
    )));
    assert!(exists(&tombstone));
    let messages: Vec<String> = warnings
        .events()
        .iter()
        .map(|event| event.message.clone())
        .collect();
    assert_eq!(
        messages,
        [
            format!(
                "kept discussion tombstone for {}: HEAD blob does not match",
                tracked.value()
            ),
            "could not verify discussion HEAD for root docs; skipping 2 id(s)".to_owned(),
        ]
    );

    // The same repository with the provider's own resolver restores and commits, so the state was recoverable.
    boot(&repo, store, git_provider(&repo));
    assert_eq!(
        fs::read(discussion_file(repo.root(), &tracked, &EntryName::Marker)).unwrap(),
        tracked_bytes
    );
    assert!(!exists(&tombstone));
    assert_eq!(
        head_blob(&repo, &discussion_path(&offline, &EntryName::Marker)).as_deref(),
        Some(&offline_bytes[..])
    );
}

/// Commits a write pipeline save through the history provider, as the JVM fixtures' write history hook does.
struct ProviderHook(Arc<dyn HistoryProvider>);

impl WriteHistoryHook for ProviderHook {
    fn commit(
        &self,
        _root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(self
            .0
            .commit(path, bytes, author, committer)?
            .map(|commit| commit.sha))
    }
}

struct Facades {
    mutate: Arc<GuardedMutatingFacade>,
    proposals: Arc<GuardedProposalFacade>,
}

impl Facades {
    /// The enforced guarded facades over the harness, whose write pipeline commits through `history`. With
    /// `create_apply`, the mutating facade reaches the proposal facade and labels agent commits, as the create-apply
    /// harness wires it; without, it does neither, as the apply test's own wiring does.
    fn new(
        harness: &IndexHarness,
        history: Arc<dyn HistoryProvider>,
        globs: Vec<CommitGlob>,
        create_apply: bool,
    ) -> Self {
        let stores = Arc::new(RootStores::new(
            harness
                .actual_sources()
                .iter()
                .map(|source| {
                    (
                        source.root.name.clone(),
                        RootStoreEntry {
                            store: Arc::clone(&source.store),
                            manifests: source.manifests.clone(),
                        },
                    )
                })
                .collect(),
        ));
        let policy = Arc::new(PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            harness.audit_repository.clone(),
            harness.identity_provider.clone(),
            Arc::new(SystemClock),
            true,
            |_| true,
        ));
        let labeler = Arc::new(ProposalAuthorLabeler::new(
            harness.api_token_repository.clone(),
            harness.user_repository.clone(),
        ));
        let proposal_index = harness.builder.clone();
        let status_resolver = harness.resolver.clone();
        let eligibility_resolver = harness.resolver.clone();
        let availability = harness.availability.clone();
        let service = Arc::new(ProposalService::new(
            harness.proposal_repository.clone(),
            CitationFactory,
            Arc::new(IndexProposalBaseReader::new(
                Box::new(move || proposal_index.current()),
                stores.clone(),
                harness.absence.clone(),
                harness.policies.clone(),
            )),
            Arc::new(UuidV7ProposalIdProvider),
            Arc::new(SystemClock),
            Box::new(move |root| status_resolver.status_of(root, &availability.current())),
            Box::new(move |row| eligibility_resolver.proposal_eligible(row)),
        ));

        // A weak link breaks the facades' reference cycle, so both release their stores on teardown.
        let proposal_link = Arc::new(OnceLock::<Weak<GuardedProposalFacade>>::new());
        let lookup = Arc::clone(&proposal_link);
        let mutate = Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
            policy: policy.clone(),
            write_pipeline: Arc::new(harness.write_pipeline(
                Some(Arc::new(ProviderHook(history))),
                None,
                None,
            )),
            index_builder: harness.builder.clone(),
            stores,
            availability: harness.availability.clone(),
            resolver: harness.resolver.clone(),
            absence: harness.absence.clone(),
            proposals: Box::new(move || {
                lookup
                    .get()?
                    .upgrade()
                    .map(|facade| facade as Arc<dyn ProposalFacade>)
            }),
            agent_direct_commit_globs: globs,
            proposal_labeler: create_apply.then(|| labeler.clone()),
            policies: harness.policies.clone(),
        }));
        let approval_index = harness.builder.clone();
        let proposals = Arc::new(GuardedProposalFacade::new(GuardedProposalFacadePorts {
            policy,
            proposals: service,
            mutate: mutate.clone(),
            labeler,
            id_provider: harness.identity_provider.clone(),
            current_index: Box::new(move || approval_index.current()),
            resolver: harness.resolver.clone(),
            availability: harness.availability.clone(),
            absence: harness.absence.clone(),
            policies: harness.policies.clone(),
        }));
        if create_apply {
            proposal_link.get_or_init(|| Arc::downgrade(&proposals));
        }
        Self { mutate, proposals }
    }
}

/// A content tree holding `doc.md`, indexed by the real harness whose history is a real provider over it, prepared
/// before the first rebuild.
fn with_git_harness(run: impl FnOnce(&GitRepo, &IndexHarness, Arc<dyn HistoryProvider>)) {
    let repo = GitRepo::new();
    write_page(repo.root(), "doc.md", DOC_BODY).unwrap();
    let history = git_provider(&repo);
    let harness = IndexHarness::with_options(
        repo.root(),
        IndexHarnessOptions {
            history: Some(history.clone()),
            ..IndexHarnessOptions::default()
        },
    )
    .unwrap();
    history.prepare().unwrap();
    harness.builder.rebuild().unwrap();
    run(&repo, &harness, history);
    harness.close().unwrap();
}

fn agent(harness: &IndexHarness, mode: AgentMode) -> (String, Principal) {
    let token_id = harness.api_tokens.mint("ci-bot", mode, None).unwrap().id;
    (token_id.clone(), Principal::Agent(Agent { token_id }))
}

fn admin(harness: &IndexHarness) -> Principal {
    harness
        .role_repository
        .upsert("builtin", "admin", Role::Admin, SystemClock.now())
        .unwrap();
    Principal::Human(Human {
        issuer: "builtin".into(),
        external_id: "admin".into(),
    })
}

/// The HEAD commit's author name and email and its committer email.
fn head_attribution(repo: &GitRepo) -> (String, String, String) {
    let head = head(repo);
    (
        kt::decode_to_string(&head.author.name),
        kt::decode_to_string(&head.author.email),
        kt::decode_to_string(&head.committer.email),
    )
}

#[test]
fn in_glob_commit_agent_create_is_git_attributed_to_the_agent_author_committer_the_agent_identity()
{
    with_git_harness(|repo, harness, history| {
        let globs = vec![CommitGlob::parse("guides/**", RootName::PRIMARY).unwrap()];
        let facades = Facades::new(harness, history, globs, true);
        let (agent_id, agent) = agent(harness, AgentMode::Commit);
        let page_id = UuidV7IdProvider.next();
        let utf16 = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let bytes = compose_document(
            &utf16(&page_id.to_string()),
            &utf16("Direct"),
            None,
            Some(&utf16("# body\n")),
            None,
        )
        .unwrap();
        let outcome = facades
            .mutate
            .create(
                &agent,
                CreateIntent {
                    page_id,
                    root: RootName::PRIMARY,
                    path: tree_path("guides/direct.md"),
                    bytes,
                    author: None,
                    committer: None,
                },
                WriteOrigin::DirectPut,
            )
            .unwrap();
        assert!(
            matches!(outcome, CreateOutcome::DirectCreated(_)),
            "{outcome:?}"
        );
        let agent_email = format!("{agent_id}@agent.plainbase.local");
        assert_eq!(
            head_attribution(repo),
            ("ci-bot".to_owned(), agent_email.clone(), agent_email)
        );
    });
}

#[test]
fn create_apply_git_attribution_the_commit_author_the_snapshotted_proposer_committer_the_approving_admin()
 {
    with_git_harness(|repo, harness, history| {
        let facades = Facades::new(harness, history, Vec::new(), true);
        let (agent_id, agent) = agent(harness, AgentMode::Propose);
        let admin = admin(harness);
        facades
            .proposals
            .propose(
                &agent,
                ProposeCommand::Create(Create {
                    root: RootName::PRIMARY,
                    target_path: tree_path("guides/attr.md"),
                    proposed_content: b"# body\n".to_vec(),
                    rationale: "r".into(),
                    page_id: None,
                }),
            )
            .unwrap();
        let [proposal] = harness
            .proposal_repository
            .all()
            .unwrap()
            .try_into()
            .unwrap();
        let outcome = facades.proposals.approve(&admin, proposal.id).unwrap();
        assert!(
            matches!(outcome, ApplyOutcome::Applied { .. }),
            "{outcome:?}"
        );
        assert_eq!(
            head_attribution(repo),
            (
                "ci-bot".to_owned(),
                format!("{agent_id}@agent.plainbase.local"),
                "admin@builtin.plainbase.local".to_owned()
            )
        );
    });
}

#[test]
fn git_attribution_the_apply_commit_author_the_snapshotted_proposer_committer_the_approving_admin()
{
    with_git_harness(|repo, harness, history| {
        let admin = admin(harness);
        let (agent_id, agent) = agent(harness, AgentMode::Propose);
        let facades = Facades::new(harness, history, Vec::new(), false);
        let snapshot = harness.builder.current();
        let [page] = snapshot.pages() else {
            panic!("expected only the fixture page");
        };
        facades
            .proposals
            .propose(
                &agent,
                ProposeCommand::Edit(Edit {
                    page_id: page.id,
                    base_hash: page.content_hash.clone(),
                    client_target_path: None,
                    proposed_content: EDITED_BODY.as_bytes().to_vec(),
                    rationale: "r".into(),
                    root: None,
                }),
            )
            .unwrap();
        let [proposal] = harness
            .proposal_repository
            .all()
            .unwrap()
            .try_into()
            .unwrap();
        let outcome = facades.proposals.approve(&admin, proposal.id).unwrap();
        assert!(
            matches!(outcome, ApplyOutcome::Applied { .. }),
            "{outcome:?}"
        );
        assert_eq!(
            head_attribution(repo),
            (
                "ci-bot".to_owned(),
                format!("{agent_id}@agent.plainbase.local"),
                "admin@builtin.plainbase.local".to_owned()
            )
        );
    });
}
