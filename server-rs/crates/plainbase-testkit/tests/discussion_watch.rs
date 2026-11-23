//! Port of `server/src/test/kotlin/com/plainbase/frameworks/discussion/DiscussionWatchFreshnessTest.kt`.

pub mod support;

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use plainbase_domain::discussion::{
    COLLECTION_DIR, DiscussionId, DiscussionRead, DiscussionRows, DiscussionStatus,
    DiscussionWatchSink, MARKER_NAME, RESERVED_COLLECTION_ROOT,
};
use plainbase_domain::kt;
use plainbase_domain::page::{Frontmatter, IndexedPage, PageIndex, RootSection};
use plainbase_domain::service::{
    Alarm, CitationFactory, DetailPage, DiscussionAction, DiscussionCommand, DiscussionFacts,
    DiscussionReads, DiscussionReparseExecutor, DiscussionReparseExecutorPorts,
    DiscussionWriteOutcome, ReliedOn, SetStatus,
};
use plainbase_fs::{DiscussionWatcher, close_file};
use plainbase_lifecycle::scheduling::ExecutorAlarm;
use plainbase_testkit::DiscussionWorld;
use support::discussion_grant_for_tests;

#[cfg(target_os = "linux")]
use plainbase_domain::service::RootStoreError;
#[cfg(target_os = "linux")]
use plainbase_fs::{
    LinuxWatchBackend, WatchBackend, WatchEvent, WatchFlushError, WatchRegistration,
};
#[cfg(target_os = "linux")]
use std::sync::mpsc;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Events = Arc<Mutex<Vec<FreshnessEvent>>>;

#[cfg(target_os = "linux")]
#[test]
fn a_folder_moved_into_the_collection_appears_and_a_deleted_one_disappears_within_5_s() -> TestResult
{
    let world = DiscussionWorld::new()?;
    let (id, staged) = stage_discussion(&world, 1)?;
    let harness = FreshnessHarness::start(&world, FreshnessOptions::default())?;
    await_missing(&world, &id)?;

    let live = discussion_folder(&world, &id);
    move_to_new_path(&staged, &live)?;
    await_state(&world, &id, "ok")?;

    fs::remove_dir_all(live)?;
    await_missing(&world, &id)?;
    harness.close()?;
    world.close()
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_made_with_mkdir_then_written_converges_within_5_s() -> TestResult {
    let world = DiscussionWorld::new()?;
    let (id, staged) = stage_discussion(&world, 1)?;
    let harness = FreshnessHarness::start(&world, FreshnessOptions::default())?;
    await_missing(&world, &id)?;
    let live = discussion_folder(&world, &id);
    fs::create_dir(&live)?;
    await_state(&world, &id, "incomplete")?;

    for entry in fs::read_dir(staged)? {
        let entry = entry?;
        copy_entry(&entry.path(), &live.join(entry.file_name()))?;
    }
    await_state(&world, &id, "ok")?;
    assert_eq!(world.rows.row(&world.root, &id)?.unwrap().comment_count, 1);
    harness.close()?;
    world.close()
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_copied_marker_first_then_comments_later_converges_within_5_s() -> TestResult {
    let world = DiscussionWorld::new()?;
    let (id, staged) = stage_discussion(&world, 3)?;
    let harness = FreshnessHarness::start(&world, FreshnessOptions::default())?;
    await_missing(&world, &id)?;
    let live = discussion_folder(&world, &id);
    fs::create_dir(&live)?;
    copy_entry(&staged.join(MARKER_NAME), &live.join(MARKER_NAME))?;
    // Let the immediate reparse finish before the comments arrive, so only the delayed check can count them.
    thread::sleep(Duration::from_secs(2));
    for source in comment_files(&staged)? {
        copy_entry(&source, &live.join(source.file_name().unwrap()))?;
    }

    await_condition("three comments became visible", || {
        Ok(world
            .rows
            .row(&world.root, &id)?
            .is_some_and(|row| row.comment_count == 3))
    })?;
    assert_eq!(world.rows.row(&world.root, &id)?.unwrap().state, "ok");
    harness.close()?;
    world.close()
}

#[cfg(target_os = "linux")]
#[test]
fn a_recreated_discussions_folder_is_watched_again_before_its_scan() -> TestResult {
    check_recreated_collection(DiscussionWatcher::RESCAN_INTERVAL)
}

#[cfg(target_os = "macos")]
#[test]
fn a_recreated_discussions_folder_converges_on_macos() -> TestResult {
    // The recursive stream has no per-directory registration to observe.
    check_recreated_collection(Duration::from_millis(200))
}

fn check_recreated_collection(rescan_interval: Duration) -> TestResult {
    let world = DiscussionWorld::new()?;
    let (id, staged) = stage_discussion(&world, 1)?;
    let events = Events::default();
    let harness = FreshnessHarness::start(
        &world,
        FreshnessOptions {
            events: Some(Arc::clone(&events)),
            rescan_interval,
            ..FreshnessOptions::default()
        },
    )?;
    await_missing(&world, &id)?;
    let collection = discussion_collection(&world);
    events.lock().unwrap().clear();
    move_to_new_path(
        &collection,
        &collection.with_file_name("discussions-displaced"),
    )?;
    await_condition("collection displacement prompted a scan", || {
        Ok(events.lock().unwrap().contains(&FreshnessEvent::Scan))
    })?;

    events.lock().unwrap().clear();
    fs::create_dir(&collection)?;
    #[cfg(target_os = "linux")]
    {
        let registration = FreshnessEvent::Registered(collection.canonicalize()?);
        await_condition("recreated collection was registered and scanned", || {
            let events = events.lock().unwrap();
            Ok(events.contains(&registration) && events.contains(&FreshnessEvent::Scan))
        })?;
        let events = events.lock().unwrap();
        let register_at = events
            .iter()
            .position(|event| event == &registration)
            .unwrap();
        let scan_at = events
            .iter()
            .rposition(|event| *event == FreshnessEvent::Scan)
            .unwrap();
        assert!(
            register_at < scan_at,
            "registration must precede the scan: {events:?}"
        );
    }
    #[cfg(target_os = "macos")]
    await_condition("recreated collection was scanned", || {
        Ok(events.lock().unwrap().contains(&FreshnessEvent::Scan))
    })?;

    move_to_new_path(&staged, &collection.join(id.value()))?;
    await_state(&world, &id, "ok")?;
    harness.close()?;
    world.close()
}

#[test]
fn an_in_place_edit_inside_a_folder_converges_within_one_rescan_period() -> TestResult {
    let world = DiscussionWorld::new()?;
    let id = start_discussion(&world)?;
    let folder = discussion_folder(&world, &id);
    let old_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    for entry in fs::read_dir(&folder)? {
        set_modified(&entry?.path(), old_time)?;
    }
    set_modified(&folder, old_time)?;
    world.reparser(None).settle(&world.root, &id)?;
    let original_stamp = world.rows.row(&world.root, &id)?.unwrap().stamp.unwrap();
    assert!(!original_stamp.racy);
    let harness = FreshnessHarness::start(
        &world,
        FreshnessOptions {
            rescan_interval: Duration::from_millis(200),
            ignore_discussion_changes: true,
            ..FreshnessOptions::default()
        },
    )?;
    await_state(&world, &id, "ok")?;
    let before_tick = harness.watcher.tick_count_for_test();
    let file = only_comment(&folder)?;
    let mut body = fs::read_to_string(&file)?;
    body.push_str("\nexternal edit\n");
    write_file(&file, body.as_bytes())?;
    set_modified(&file, old_time + Duration::from_secs(1))?;
    let edited_stamp = world.store.stamp(&world.root, &id)?.unwrap();
    assert_ne!(edited_stamp.value, original_stamp.value);
    assert!(!edited_stamp.racy);

    await_condition("the watcher tick advanced", || {
        Ok(harness.watcher.tick_count_for_test() > before_tick)
    })?;
    await_condition("the edited stamp reached SQLite", || {
        Ok(world
            .rows
            .row(&world.root, &id)?
            .and_then(|row| row.stamp)
            .is_some_and(|stamp| stamp.value == edited_stamp.value))
    })?;
    harness.close()?;
    world.close()
}

#[cfg(target_os = "linux")]
#[test]
fn a_rename_out_of_the_collection_removes_the_row() -> TestResult {
    let world = DiscussionWorld::new()?;
    let id = start_discussion(&world)?;
    let harness = FreshnessHarness::start(&world, FreshnessOptions::default())?;
    await_state(&world, &id, "ok")?;
    let live = discussion_folder(&world, &id);
    move_to_new_path(
        &live,
        &live.with_file_name(format!("departed-{}", id.value())),
    )?;
    await_missing(&world, &id)?;
    harness.close()?;
    world.close()
}

#[test]
fn twenty_rounds_of_create_comment_and_resolve_stay_fresh() -> TestResult {
    let world = DiscussionWorld::new()?;
    let id = start_discussion(&world)?;
    let harness = FreshnessHarness::start(
        &world,
        FreshnessOptions {
            alarm: Some(world.alarm.clone()),
            rescan_interval: Duration::from_hours(1),
            ignore_discussion_changes: true,
            ..FreshnessOptions::default()
        },
    )?;
    let sink = harness.executor.sink_for(&world.root)?;
    world.alarm.run_all(Some(0));
    for count in 2..=21 {
        sink.collection_changed();
        assert_eq!(world.alarm.pending_immediate_count(), 1);

        if count > 2 {
            set_status(&world, &id, DiscussionStatus::Open)?;
        }
        add_comment(&world, &id, &format!("fresh comment round {count}\n"))?;
        assert_fresh_reads(&world, &id, count, DiscussionStatus::Open)?;

        set_status(&world, &id, DiscussionStatus::Resolved)?;
        assert_fresh_reads(&world, &id, count, DiscussionStatus::Resolved)?;
        assert_eq!(world.alarm.pending_immediate_count(), 1);

        world.alarm.run_all(Some(0));
        assert_fresh_reads(&world, &id, count, DiscussionStatus::Resolved)?;
    }
    harness.close()?;
    world.close()
}

#[test]
fn a_malformed_file_becomes_unreadable() -> TestResult {
    let world = DiscussionWorld::new()?;
    let id = start_discussion(&world)?;
    let file = only_comment(&discussion_folder(&world, &id))?;
    write_file(&file, b"not a discussion comment")?;
    world.reparser(None).settle(&world.root, &id)?;

    let row = world.rows.row(&world.root, &id)?.unwrap();
    assert_eq!(row.state, "unreadable");
    assert_eq!(
        row.reason,
        Some(format!(
            "bad_value:{}",
            file.file_name().unwrap().to_str().unwrap()
        ))
    );
    assert_eq!(
        world.reads.facts(&world.root, &id, None).unwrap(),
        DiscussionFacts::Known {
            state: "unreadable".to_owned(),
            page_id: Some(world.page.page_id),
            status: None,
            starter_key: None,
            author_key: None,
        }
    );
    let rows = root_discussions(&world)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    world.close()
}

#[test]
fn incomplete_is_listed_on_the_root_and_never_on_the_page() -> TestResult {
    let world = DiscussionWorld::new()?;
    let incomplete = DiscussionWorld::discussion_id(900)?;
    fs::create_dir_all(discussion_folder(&world, &incomplete))?;
    world.reparser(None).settle(&world.root, &incomplete)?;

    let rows = root_discussions(&world)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, incomplete);
    assert_eq!(rows[0].state, "incomplete");
    assert_eq!(
        world.reads.facts(&world.root, &incomplete, None).unwrap(),
        DiscussionFacts::Known {
            state: "incomplete".to_owned(),
            page_id: None,
            status: None,
            starter_key: None,
            author_key: None,
        }
    );
    let page = Arc::new(indexed_page(&world));
    let snapshot = PageIndex::new(vec![RootSection {
        root: world.root.clone(),
        pages: vec![Arc::clone(&page)],
        folders: Vec::new(),
        assets: Default::default(),
    }])?;
    let attached = world.reads.page_discussions(
        &world.root,
        &page,
        &snapshot,
        None,
        DiscussionReads::PAGE_LIMIT,
    )?;
    assert!(attached.discussions.is_empty());
    world.close()
}

struct FreshnessOptions {
    events: Option<Events>,
    alarm: Option<Arc<dyn Alarm>>,
    ignore_discussion_changes: bool,
    rescan_interval: Duration,
}

impl Default for FreshnessOptions {
    fn default() -> Self {
        Self {
            events: None,
            alarm: None,
            ignore_discussion_changes: false,
            rescan_interval: DiscussionWatcher::RESCAN_INTERVAL,
        }
    }
}

struct FreshnessHarness {
    watcher: DiscussionWatcher,
    executor: Arc<DiscussionReparseExecutor>,
}

impl FreshnessHarness {
    fn start(world: &DiscussionWorld, options: FreshnessOptions) -> TestResult<Self> {
        let alarm = match options.alarm {
            Some(alarm) => alarm,
            None => Arc::new(ExecutorAlarm::with_thread_name(
                "plainbase-discussion-freshness",
            )?),
        };
        let mut ports = DiscussionReparseExecutorPorts::new(
            Arc::new(world.reparser(None)),
            world.sync.clone(),
            world.availability.clone(),
            alarm,
        );
        ports.check_delay_millis = 3_000;
        let executor = DiscussionReparseExecutor::new(ports);
        let sink = Arc::new(FreshnessSink {
            reparse: executor.sink_for(&world.root)?,
            events: options.events.clone(),
            ignore_discussion_changes: options.ignore_discussion_changes,
        });
        executor.start();

        let watcher = DiscussionWatcher::start_with_backend_factory(
            std::slice::from_ref(&world.root_path),
            &world.base().join("discussion-watch-sentinels"),
            |_| sink.clone(),
            options.rescan_interval,
            Arc::new(move |app, sentinel, backend_options| {
                #[cfg(target_os = "linux")]
                {
                    let _ = sentinel;
                    let native = LinuxWatchBackend::new(app, backend_options)?;
                    match &options.events {
                        Some(events) => Ok(Arc::new(RegistrationObserver {
                            native,
                            events: Arc::clone(events),
                        })),
                        None => Ok(Arc::new(native)),
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    Ok(Arc::new(plainbase_fs::MacWatchBackend::new(
                        app,
                        sentinel,
                        backend_options,
                    )?))
                }
            }),
        );
        match watcher {
            Ok(watcher) => Ok(Self { watcher, executor }),
            Err(error) => {
                executor.close();
                Err(error.into())
            }
        }
    }

    fn close(self) -> TestResult {
        Ok(self.watcher.close()?)
    }
}

impl Drop for FreshnessHarness {
    fn drop(&mut self) {
        // Stop callbacks before closing the executor and its alarm.
        let _ = self.watcher.close();
        self.executor.close();
    }
}

struct FreshnessSink {
    reparse: Box<dyn DiscussionWatchSink>,
    events: Option<Events>,
    ignore_discussion_changes: bool,
}

impl DiscussionWatchSink for FreshnessSink {
    fn discussion_changed(&self, id: &DiscussionId) {
        if !self.ignore_discussion_changes {
            self.reparse.discussion_changed(id);
        }
    }

    fn collection_changed(&self) {
        if let Some(events) = &self.events {
            events.lock().unwrap().push(FreshnessEvent::Scan);
        }
        self.reparse.collection_changed();
    }
}

#[derive(Debug, PartialEq, Eq)]
enum FreshnessEvent {
    #[cfg(target_os = "linux")]
    Registered(PathBuf),
    Scan,
}

#[cfg(target_os = "linux")]
#[derive(Debug)]
struct RegistrationObserver {
    native: LinuxWatchBackend,
    events: Events,
}

#[cfg(target_os = "linux")]
impl WatchBackend for RegistrationObserver {
    fn poll(&self, timeout: Duration) -> Result<Option<WatchEvent>, RootStoreError> {
        self.native.poll(timeout)
    }
    fn fence(&self, reply: mpsc::Sender<()>) -> Result<(), RootStoreError> {
        self.native.fence(reply)
    }
    fn wake(&self) {
        self.native.wake();
    }
    fn flush(&self, deadline: Instant) -> Result<(), WatchFlushError> {
        self.native.flush(deadline)
    }
    fn sentinel_dir(&self) -> Option<&Path> {
        self.native.sentinel_dir()
    }
    fn directory_count(&self) -> usize {
        self.native.directory_count()
    }
    fn refresh(&self) -> Result<WatchRegistration, RootStoreError> {
        self.native.refresh()
    }
    fn register_subtree(&self, path: &Path) -> Result<WatchRegistration, RootStoreError> {
        let directory_count = self.native.directory_count();
        let registration = self.native.register_subtree(path)?;
        if registration.complete
            && registration.uncovered.is_empty()
            && self.native.directory_count() > directory_count
        {
            self.events
                .lock()
                .unwrap()
                .push(FreshnessEvent::Registered(path.to_owned()));
        }
        Ok(registration)
    }
    fn close(&self) -> Result<(), RootStoreError> {
        self.native.close()
    }
}

fn start_discussion(world: &DiscussionWorld) -> TestResult<DiscussionId> {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    Ok(world.start_discussion(&grant, None, None)?)
}

fn add_comment(world: &DiscussionWorld, id: &DiscussionId, body: &str) -> TestResult {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Comment,
        ReliedOn::default(),
    );
    let outcome = world.add_comment(&grant, id, body, None)?;
    assert!(
        matches!(outcome, DiscussionWriteOutcome::Done { .. }),
        "{outcome:?}"
    );
    Ok(())
}

fn set_status(world: &DiscussionWorld, id: &DiscussionId, status: DiscussionStatus) -> TestResult {
    let command = DiscussionCommand::SetStatus(SetStatus {
        root: world.root.clone(),
        actor: world.actor.clone(),
        id: id.clone(),
        target: status,
    });
    let grant =
        discussion_grant_for_tests(world.root.clone(), command.action(), ReliedOn::default());
    let outcome = world.writer(None).write(&grant, command)?;
    assert!(
        matches!(outcome, DiscussionWriteOutcome::Done { .. }),
        "{outcome:?}"
    );
    Ok(())
}

fn root_discussions(
    world: &DiscussionWorld,
) -> TestResult<Vec<plainbase_domain::service::DiscussionSummary>> {
    Ok(world
        .reads
        .root_discussions(&world.root, None, DiscussionReads::ROOT_LIMIT, &mut |_| {
            Ok(true)
        })?
        .discussions)
}

fn assert_fresh_reads(
    world: &DiscussionWorld,
    id: &DiscussionId,
    count: i32,
    status: DiscussionStatus,
) -> TestResult {
    let rows = root_discussions(world)?;
    let mut matching = rows.iter().filter(|row| &row.id == id);
    let root_row = matching.next().unwrap();
    assert!(matching.next().is_none());
    assert_eq!(root_row.comment_count, count);
    assert_eq!(root_row.status.as_deref(), Some(status.wire()));
    assert_eq!(
        world.reads.facts(&world.root, id, None).unwrap(),
        DiscussionFacts::Known {
            state: "ok".to_owned(),
            page_id: Some(world.page.page_id),
            status: Some(status.wire().to_owned()),
            starter_key: root_row.starter_key.clone(),
            author_key: None,
        }
    );
    let detail = world
        .reads
        .detail(&world.root, id, None, DiscussionReads::DETAIL_LIMIT)?;
    let DetailPage::Content(content) = detail else {
        panic!("expected discussion detail, got {detail:?}");
    };
    let DiscussionRead::Ok { files } = content.read else {
        panic!("expected readable discussion, got {:?}", content.read);
    };
    assert_eq!(files.comments.len(), usize::try_from(count)?);
    assert_eq!(files.marker.value.fields().status, status);
    Ok(())
}

fn stage_discussion(
    world: &DiscussionWorld,
    comment_count: i32,
) -> TestResult<(DiscussionId, PathBuf)> {
    let id = start_discussion(world)?;
    for index in 1..comment_count {
        add_comment(world, &id, &format!("staged comment {index}\n"))?;
    }
    let staged = world.root_path.join(format!("staged-{}", id.value()));
    move_to_new_path(&discussion_folder(world, &id), &staged)?;
    Ok((id, staged))
}

fn discussion_collection(world: &DiscussionWorld) -> PathBuf {
    world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
}

fn discussion_folder(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    discussion_collection(world).join(id.value())
}

fn await_state(world: &DiscussionWorld, id: &DiscussionId, state: &str) -> TestResult {
    await_condition(&format!("row {} to become {state}", id.value()), || {
        Ok(world
            .rows
            .row(&world.root, id)?
            .is_some_and(|row| row.state == state))
    })
}

fn await_missing(world: &DiscussionWorld, id: &DiscussionId) -> TestResult {
    await_condition("the missing discussion's row to disappear", || {
        Ok(world.rows.row(&world.root, id)?.is_none())
    })
}

fn await_condition(
    description: &str,
    mut condition: impl FnMut() -> TestResult<bool>,
) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if condition()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("timed out waiting for {description}"),
            )
            .into());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn move_to_new_path(source: &Path, target: &Path) -> io::Result<()> {
    // The fixture owns both paths and the watcher only reads them. Keep the no-replacement precondition.
    match fs::symlink_metadata(target) {
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("rename destination already exists: {target:?}"),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(source, target),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn copy_entry(source: &Path, target: &Path) -> io::Result<()> {
    fs::copy(source, target)?;
    set_modified(target, fs::metadata(source)?.modified()?)
}

fn set_modified(path: &Path, time: SystemTime) -> io::Result<()> {
    File::open(path)?.set_modified(time)
}

fn comment_files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_name() != MARKER_NAME {
            files.push(entry.path());
        }
    }
    // The generated comment names are ASCII UUIDs, so path order also gives the JVM's filename order.
    files.sort_unstable();
    Ok(files)
}

fn only_comment(directory: &Path) -> TestResult<PathBuf> {
    let mut files = comment_files(directory)?;
    assert_eq!(files.len(), 1);
    Ok(files.pop().unwrap())
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    written.and(close_file(file))
}

fn indexed_page(world: &DiscussionWorld) -> IndexedPage {
    IndexedPage {
        id: world.page.page_id,
        root: world.root.clone(),
        path: world.page.path.clone(),
        slug: "discussion".to_owned(),
        url_path: Some(world.page.path.clone()),
        title: "Discussion page".to_owned(),
        frontmatter: Frontmatter::empty(),
        materialized: true,
        markdown: kt::decode_to_string(&world.page_bytes),
        content_hash: CitationFactory.content_hash(&world.page_bytes),
        commit: None,
        html: String::new(),
        headings: Vec::new(),
        links: Vec::new(),
        sections: Vec::new(),
    }
}
