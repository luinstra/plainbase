//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionPublicationSignal.kt`.

use std::error::Error;
use std::sync::{Arc, PoisonError, RwLock};

use indexmap::IndexSet;

use crate::page::{IndexedPage, PageIndex};
use crate::root::{RootName, RootedPageId};
use crate::service::{AnchorPrecompute, PageReindexListener, PublicationListener};

/// One instance can bridge both index listener contracts before its pre-compute is attached.
///
/// Every call only forwards to the attached pre-compute, which only queues work and arms its alarm: nothing here calls
/// back into the `IndexBuilder` whose monitor is held while `published` and `reindexed` run. Kotlin's `null` before
/// `attach` is the derived `Default`.
#[derive(Default, Debug)]
pub struct DiscussionPublicationSignal {
    // hazard 12: Kotlin's `AtomicReference<AnchorPrecompute?>` (DiscussionPublicationSignal.kt:7, :11), read once per
    // call. The lock is held only to clone or replace the `Arc`, never across a forwarded call, so the pre-compute's work
    // never runs under it and an `attach` from inside that work cannot deadlock.
    precompute: RwLock<Option<Arc<AnchorPrecompute>>>,
}

impl DiscussionPublicationSignal {
    pub fn attach(&self, precompute: Arc<AnchorPrecompute>) {
        *self
            .precompute
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(precompute);
    }

    pub fn root_synced(&self, root: &RootName) {
        if let Some(precompute) = self.attached() {
            precompute.root_synced(root);
        }
    }

    fn attached(&self) -> Option<Arc<AnchorPrecompute>> {
        self.precompute
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl PublicationListener for DiscussionPublicationSignal {
    fn published(
        &self,
        snapshot: &Arc<PageIndex>,
        retired: &IndexSet<RootedPageId>,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(precompute) = self.attached() {
            precompute.published(snapshot, retired);
        }
        Ok(())
    }
}

impl PageReindexListener for DiscussionPublicationSignal {
    fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
        if let Some(precompute) = self.attached() {
            precompute.reindexed(root, page);
        }
    }
}

// No Kotlin test has the signal as its subject over ported code: AnchorPrecomputeTest and IndexBuilderReindexTargetedTest
// drive it over IndexHarness and the real discussion adapters, and DiscussionModuleTest checks the composition root
// (`ledger/domain/service.md`). These Rust-only tests pin the forwarding over a real `AnchorPrecompute` whose alarm only
// records.
#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock, Weak};

    use indexmap::IndexMap;

    use super::*;
    use crate::content::{ContentPathPolicy, ContentStore, TreePath};
    use crate::discussion::{DiscussionRows, DiscussionStore};
    use crate::kt::SystemClock;
    use crate::page::{Frontmatter, PageId, RootSection};
    use crate::root::RootAvailability;
    use crate::service::absence_classifier::tests::MemIdMap;
    use crate::service::anchor_matches::tests::FakeRows;
    use crate::service::discussion_full_reads::tests::FakeStore;
    use crate::service::{
        AbsenceClassifier, Alarm, AlarmAction, AnchorPrecomputePorts, DiscussionFullReads,
        DiscussionSyncState, RootContents,
    };

    fn root() -> RootName {
        RootName::PRIMARY
    }

    fn page() -> Arc<IndexedPage> {
        let path = TreePath::require("guide.md").unwrap();
        Arc::new(IndexedPage {
            id: PageId::require("01900000-0000-4000-8000-000000000001").unwrap(),
            root: root(),
            path: path.clone(),
            slug: "guide".to_owned(),
            url_path: Some(path),
            title: "Guide".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: "sha256:guide".to_owned(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }

    fn index() -> Arc<PageIndex> {
        Arc::new(
            PageIndex::new(vec![RootSection {
                root: root(),
                pages: vec![page()],
                folders: Vec::new(),
                assets: IndexSet::new(),
            }])
            .unwrap(),
        )
    }

    /// Records each scheduled delay and drops the action unrun, so a forwarded call can do no more than schedule. It also
    /// records, at each call, whether the signal's lock was free.
    #[derive(Default)]
    struct RecordingAlarm {
        signal: OnceLock<Weak<DiscussionPublicationSignal>>,
        delays: Mutex<Vec<i64>>,
        signal_lock_free: Mutex<Vec<bool>>,
    }

    impl Alarm for RecordingAlarm {
        fn after(
            &self,
            delay_millis: i64,
            _: AlarmAction,
        ) -> Result<(), Box<dyn Error + Send + Sync>> {
            if let Some(signal) = self.signal.get().and_then(Weak::upgrade) {
                let free = signal.precompute.try_write().is_ok();
                self.signal_lock_free.lock().unwrap().push(free);
            }
            self.delays.lock().unwrap().push(delay_millis);
            Ok(())
        }
    }

    /// A pre-compute over one available scope root whose ports fail the test if any page work runs.
    struct Wired {
        precompute: Arc<AnchorPrecompute>,
        alarm: Arc<RecordingAlarm>,
        current_reads: Arc<AtomicUsize>,
    }

    fn wired() -> Wired {
        let alarm = Arc::new(RecordingAlarm::default());
        let current_reads = Arc::new(AtomicUsize::new(0));
        let contents: RootContents = Box::new(
            |_: &RootName| -> Result<Arc<dyn ContentStore>, Box<dyn Error + Send + Sync>> {
                unreachable!("a forwarded call runs no page work")
            },
        );
        let current = {
            let reads = Arc::clone(&current_reads);
            let snapshot = index();
            Box::new(move || {
                reads.fetch_add(1, Ordering::SeqCst);
                Arc::clone(&snapshot)
            })
        };
        let precompute = AnchorPrecompute::new(AnchorPrecomputePorts {
            rows: Arc::new(FakeRows::default()) as Arc<dyn DiscussionRows>,
            discussions: Arc::new(FakeStore::unused()) as Arc<dyn DiscussionStore>,
            contents,
            full_reads: Arc::new(DiscussionFullReads::new(Arc::new(FakeStore::unused()))),
            absence: Arc::new(AbsenceClassifier::new(
                Arc::new(MemIdMap::default()),
                IndexMap::from([(root(), ContentPathPolicy::all())]),
            )),
            sync: Arc::new(DiscussionSyncState::new([root()])),
            availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
            current,
            alarm: Arc::clone(&alarm) as Arc<dyn Alarm>,
        });
        Wired {
            precompute,
            alarm,
            current_reads,
        }
    }

    fn signal_for(wired: &Wired) -> Arc<DiscussionPublicationSignal> {
        let signal = Arc::new(DiscussionPublicationSignal::default());
        wired.alarm.signal.set(Arc::downgrade(&signal)).unwrap();
        signal.attach(Arc::clone(&wired.precompute));
        signal
    }

    #[test]
    fn an_unattached_signal_drops_every_call() {
        let signal = DiscussionPublicationSignal::default();

        assert!(signal.published(&index(), &IndexSet::new()).is_ok());
        signal.reindexed(&root(), &page());
        signal.root_synced(&root());

        assert!(signal.attached().is_none());
    }

    // Each forwarded call only arms the pre-compute's alarm, with the signal's lock already released; only `root_synced`
    // reads the current index.
    #[test]
    fn an_attached_signal_forwards_each_call_and_only_schedules() {
        type Call = fn(&DiscussionPublicationSignal);
        let calls: [(Call, usize); 3] = [
            (
                |signal| signal.published(&index(), &IndexSet::new()).unwrap(),
                0,
            ),
            (|signal| signal.reindexed(&root(), &page()), 0),
            (|signal| signal.root_synced(&root()), 1),
        ];
        for (call, current_reads) in calls {
            let wired = wired();
            let signal = signal_for(&wired);

            call(&signal);

            assert_eq!(*wired.alarm.delays.lock().unwrap(), [0]);
            assert_eq!(*wired.alarm.signal_lock_free.lock().unwrap(), [true]);
            assert_eq!(wired.current_reads.load(Ordering::SeqCst), current_reads);
        }
    }

    #[test]
    fn attach_replaces_the_earlier_precompute() {
        let (first, second) = (wired(), wired());
        let signal = signal_for(&first);
        signal.attach(Arc::clone(&second.precompute));

        signal.reindexed(&root(), &page());

        assert!(first.alarm.delays.lock().unwrap().is_empty());
        assert_eq!(*second.alarm.delays.lock().unwrap(), [0]);
    }
}
