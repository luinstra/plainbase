//! Disabling discussions preserves files and history so re-enabling can reparse and write them.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

use git_oracle::GitOracle;
use indexmap::{IndexMap, IndexSet};
use plainbase_config::ConfigLoader;
use plainbase_domain::compat::Clock;
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    Actor, Anchor, Author, AuthorKind, BootTombstone, CollectionVisit, Comment, CommentId,
    CommentRecord, DiscussionCodec, DiscussionId, DiscussionRecord, DiscussionRecordFields,
    DiscussionRows, DiscussionStatus, DiscussionStore, EntriesRead, EntryListing, EntryName,
    EntryPath, EntryPut, EntryVersion, FrontmatterExtras, PageRef, Stamp, StoreWrite, Tombstone,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
    HistoryProviders,
};
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{SubjectKey, discussion_grant_for_tests};
use plainbase_domain::root::{RootAvailability, RootName, RootRegistry};
use plainbase_domain::service::{
    AddComment, ContentWriteMonitor, DiscussionAction, DiscussionCommand, DiscussionFullReads,
    DiscussionIdProvider, DiscussionReparser, DiscussionSyncState, DiscussionWriteOutcome,
    DiscussionWriter, DiscussionWriterPorts, ReliedOn, RootStoreError, SyncedDiscussionIndex,
};
use plainbase_fs::{LocalDiscussionStore, close_file};
use plainbase_git::{GitExecutor, NoOpHistoryProvider};
use plainbase_store::discussion::{
    DiscussionBoot, DiscussionBootInputs, DiscussionDb, SqliteDiscussionRows,
};
use time::{Date, Month, OffsetDateTime};

const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion-config-restart/page.md"
));
const CONFIG: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion-config-restart/plainbase.toml"
));
const PHASES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/discussion-config-restart/phases.txt"
));

/// Real files, SQLite and Git across three boots. The composition tests cover production root selection.
#[test]
fn disable_boot_preserves_authoritative_bytes_and_history_and_reenable_reparses_and_writes() {
    let base = tempfile::Builder::new()
        .prefix("pb-discussion-config-restart")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .unwrap();
    let base = base.path();
    let root = RootName::PRIMARY;
    let extra = RootName::require("extra").unwrap();
    let id = DiscussionId::require("01900000-0000-7000-8000-000000000091").unwrap();
    let comment = CommentId::require("01900000-0000-7000-8000-000000000092").unwrap();
    let time = Date::from_calendar_date(2026, Month::September, 28)
        .unwrap()
        .midnight()
        .assume_utc();
    let clock = Arc::new(FixedClock(time));
    let author = Author {
        actor: Actor {
            subject: SubjectKey::new("anonymous", "local").unwrap(),
            label: "Local".into(),
        },
        kind: AuthorKind::Anonymous,
    };
    let page = PageRef {
        page_id: PageId::require("01900000-0000-7000-8000-000000000093").unwrap(),
        path: TreePath::require("page.md").unwrap(),
    };
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page,
        status: DiscussionStatus::Open,
        created: time,
        started_by: author.clone(),
        status_change: None,
        anchor: Anchor::Page {
            content_hash: format!("sha256:{}", "a".repeat(64)),
            commit: None,
        },
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    let reply = CommentRecord {
        id: comment.clone(),
        discussion_id: id.clone(),
        author: author.clone(),
        created: time,
        edited_at: None,
        retraction: None,
        body: "Preserved reply\n".into(),
        extras: FrontmatterExtras::NONE,
    };
    let data = base.join("data");
    fs::create_dir(&data).unwrap();
    let paths = IndexMap::from([
        (root.clone(), base.join(root.value())),
        (extra.clone(), base.join(extra.value())),
    ]);
    for path in paths.values() {
        fs::create_dir(path).unwrap();
        write(&path.join("page.md"), PAGE.as_bytes());
        let discussion = path.join(".plainbase/discussions").join(id.value());
        fs::create_dir_all(&discussion).unwrap();
        write(
            &discussion.join(EntryName::Marker.file_name()),
            &DiscussionCodec::encode_discussion(&marker).unwrap(),
        );
        write(
            &discussion.join(
                EntryName::Comment(Comment {
                    id: comment.clone(),
                })
                .file_name(),
            ),
            &DiscussionCodec::encode_comment(&reply).unwrap(),
        );
    }
    let home = base.join("home");
    fs::create_dir(&home).unwrap();
    let git = GitExecutor::new(&paths[&extra], &home);
    let seed_commit = [
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-m",
        "Seed",
    ];
    for args in [&["init"][..], &["add", "--", "."][..], &seed_commit] {
        let result = git.run(args, &[], None, None);
        assert_eq!(0, result.exit_code, "{}", result.stderr);
    }
    let oracle = GitOracle::open(&paths[&extra]);
    let before_head = oracle.resolve("HEAD").unwrap();
    let before = snapshot(&paths[&extra]);
    let env = IndexMap::from([("DATA_DIR".to_owned(), data.to_str().unwrap().to_owned())]);
    let phases: Vec<_> = PHASES
        .lines()
        .map(|phase| phase.parse::<bool>().unwrap())
        .collect();
    assert_eq!(phases, [true, false, true]);
    for (phase, enabled) in phases.into_iter().enumerate() {
        let config = CONFIG
            .replace("{docs}", &format!("{:?}", paths[&root]))
            .replace("{extra}", &format!("{:?}", paths[&extra]))
            .replace("{enabled}", if enabled { "true" } else { "false" });
        write(&data.join("plainbase.toml"), config.as_bytes());
        let config = ConfigLoader::from_env_and_file(&env, base, base).unwrap();
        let registry = RootRegistry::of(config.roots.list().to_vec()).unwrap();
        let scope: IndexSet<_> = registry
            .roots()
            .iter()
            .filter(|root| root.supports_discussions())
            .map(|root| root.name.clone())
            .collect();
        let sync = Arc::new(DiscussionSyncState::new(scope.iter().cloned()));
        // Keep both roots in the adapter so the tripwire detects even an attempted disabled-root read.
        let store = Arc::new(GuardedStore {
            local: LocalDiscussionStore::new(paths.clone()).unwrap(),
            disabled: (!enabled).then(|| extra.clone()),
            calls: AtomicUsize::new(0),
        });
        let disabled_history = Arc::new(DisabledHistory(AtomicUsize::new(0)));
        let noop: Arc<dyn HistoryProvider> = Arc::new(NoOpHistoryProvider);
        let extra_history: Arc<dyn HistoryProvider> = if enabled {
            Arc::clone(&noop)
        } else {
            disabled_history.clone()
        };
        let histories = HistoryProviders::new(IndexMap::from([
            (root.clone(), Arc::clone(&noop)),
            (extra.clone(), extra_history),
        ]));
        let db = Arc::new(DiscussionDb::new(&data.join("discussions.db")).unwrap());
        let rows = Arc::new(SqliteDiscussionRows::new(Arc::clone(&db)));
        let reads = Arc::new(DiscussionFullReads::new(store.clone()));
        let reparser =
            DiscussionReparser::new(scope, rows.clone(), store.clone(), Arc::clone(&reads));
        let availability = RootAvailability::new(clock.clone());
        DiscussionBoot::new(
            store.clone(),
            Arc::clone(&reads),
            Arc::new(ContentWriteMonitor::default()),
        )
        .run(&DiscussionBootInputs {
            rows: rows.as_ref(),
            reparser: &reparser,
            sync: &sync,
            availability: &availability,
            registry: &registry,
            clock: clock.as_ref(),
            histories: &histories,
        })
        .unwrap();
        assert_eq!(
            rows.row(&root, &id)
                .unwrap()
                .as_ref()
                .map(|row| row.state.as_str()),
            Some("ok")
        );
        let extra_row = rows.row(&extra, &id).unwrap();
        if !enabled {
            assert_eq!(extra_row, None);
            assert_eq!(store.calls.load(Relaxed), 0);
            assert_eq!(disabled_history.0.load(Relaxed), 0);
            assert_eq!(sync.scope_roots(), &IndexSet::from([root.clone()]));
            assert_eq!(snapshot(&paths[&extra]), before);
            assert_eq!(
                oracle.resolve("HEAD").as_deref(),
                Some(before_head.as_str())
            );
        } else {
            let row = extra_row.unwrap();
            assert_eq!(row.state, "ok");
            assert_eq!(row.comment_count, 1);
            if phase == 2 {
                let writer = DiscussionWriter::new(DiscussionWriterPorts {
                    monitor: Arc::new(ContentWriteMonitor::default()),
                    store: store.clone(),
                    pages: Arc::new(|_: &RootName, _: &PageRef| Ok(ContentRead::Bytes(Vec::new()))),
                    histories: Arc::new(move |_| Arc::clone(&noop)),
                    index: Arc::new(SyncedDiscussionIndex::new(
                        rows.clone(),
                        store.clone(),
                        reads,
                        sync,
                    )),
                    ids: Arc::new(RestartIds),
                    clock: clock.clone(),
                });
                let grant = discussion_grant_for_tests(
                    extra.clone(),
                    DiscussionAction::Comment,
                    ReliedOn::default(),
                );
                let command = DiscussionCommand::AddComment(AddComment {
                    root: extra.clone(),
                    actor: author.clone(),
                    id: id.clone(),
                    body: "After re-enable".into(),
                });
                // Compare the concrete success, including the absence of a Git commit in history-off mode.
                assert_eq!(
                    writer.write(&grant, command).unwrap(),
                    DiscussionWriteOutcome::Done {
                        id: id.clone(),
                        comment_id: Some(RestartIds.next_comment()),
                        commit: None,
                    }
                );
                assert_eq!(rows.row(&extra, &id).unwrap().unwrap().comment_count, 2);
            }
        }
        db.close().unwrap();
    }
}

fn write(path: &Path, bytes: &[u8]) {
    let mut file = File::create(path).unwrap();
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.unwrap();
    closed.unwrap();
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, files);
            } else if path.is_file() {
                files.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    fs::read(path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    files
}

struct FixedClock(OffsetDateTime);

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

struct RestartIds;

impl DiscussionIdProvider for RestartIds {
    fn next_discussion(&self) -> DiscussionId {
        panic!("no new discussion")
    }

    fn next_comment(&self) -> CommentId {
        CommentId::require("01900000-0000-7000-8000-000000000094").unwrap()
    }
}

struct GuardedStore {
    local: LocalDiscussionStore,
    disabled: Option<RootName>,
    calls: AtomicUsize,
}

impl GuardedStore {
    fn check(&self, root: &RootName) -> Result<(), RootStoreError> {
        if self.disabled.as_ref() == Some(root) {
            self.calls.fetch_add(1, Relaxed);
            return Err(RootStoreError::Other(
                "disabled root reached filesystem work".into(),
            ));
        }
        Ok(())
    }
}

impl DiscussionStore for GuardedStore {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.check(root)?;
        self.local.visit(root, visitor)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        self.check(root)?;
        self.local.read(root, id, only)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.check(root)?;
        self.local.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.check(root)?;
        self.local.sweep_boot_residue(root, now, age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.tombstone_bytes(root, tombstone)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.local.list_entries(root, id)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.local.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.create_files(root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.discard(root, tombstone)
    }
}

struct DisabledHistory(AtomicUsize);

impl HistoryProvider for DisabledHistory {
    fn enabled(&self) -> bool {
        self.0.fetch_add(1, Relaxed);
        panic!("disabled root reached discussion boot history");
    }

    fn commit(
        &self,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        NoOpHistoryProvider.commit(path, bytes, author, committer)
    }

    fn commit_changes(
        &self,
        changes: &[HistoryChange],
        message: &str,
        author: &CommitIdentity,
        committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        NoOpHistoryProvider.commit_changes(changes, message, author, committer)
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        NoOpHistoryProvider.last_commits(paths)
    }
    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        NoOpHistoryProvider.log(path, limit)
    }
    fn diff(&self, from: &str, to: &str, path: &TreePath) -> Result<FileDiff, HistoryError> {
        NoOpHistoryProvider.diff(from, to, path)
    }
    fn prepare(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.prepare()
    }
    fn gate_check(&self) -> Result<(), HistoryError> {
        NoOpHistoryProvider.gate_check()
    }
    fn current_head(&self) -> Option<String> {
        NoOpHistoryProvider.current_head()
    }
    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> bool {
        NoOpHistoryProvider.is_ancestor(ancestor, descendant)
    }
    fn deleted_in(&self, from: &str, to: &str) -> Option<IndexSet<TreePath>> {
        NoOpHistoryProvider.deleted_in(from, to)
    }
}
