//! Port of `server/src/main/kotlin/com/plainbase/domain/service/RootLossClassifier.kt`.
//!
//! Besides the classifier, the Rust-only [`RootLossCandidate`] trait says which port failures the classifier
//! re-probes; Kotlin decides that by exception type in its catch arms.

use std::sync::Arc;

use crate::content::ContentStore;
use crate::history::HistoryError;
use crate::root::{RootAvailability, RootName, UnavailableCause};
use crate::service::{RootStoreError, RootUnavailable};

/// Whether a failed call against a root's backend may mean the root went away, so the classifier re-probes the root
/// before answering (RootLossClassifier.kt:63-69).
///
/// **Which failures are even candidates** is derived from what a ROOTED call can collaborate with, never from a blanket
/// catch (which is exactly what would launder a bug into "the disk is gone"):
///  - the content store's filesystem surface raises an IO error;
///  - every history call is `git -C <workTree>`, so a work tree that vanished exits non-zero and raises a
///    `HistoryCommandException` (the port's own type, which is WHY it lives in the domain).
///
/// A store call that has ALREADY classified itself (the store's own mark-then-fail) arrives as `RootUnavailable` and
/// is not a candidate: it is marked, and there is nothing left to decide.
pub trait RootLossCandidate {
    fn is_root_loss_candidate(&self) -> bool;
}

impl RootLossCandidate for RootStoreError {
    fn is_root_loss_candidate(&self) -> bool {
        matches!(self, Self::Io(_))
    }
}

impl RootLossCandidate for HistoryError {
    fn is_root_loss_candidate(&self) -> bool {
        matches!(self, Self::Command(_) | Self::Io(_))
    }
}

/// The ONE root-loss exit boundary (ADR-0011 D5, and the root-loss rules made shareable): when a call against a root's
/// BACKEND fails, decide whether the root went away, and if it did, MARK it before anyone answers.
///
/// **Two-sided, and both sides matter.** A failure whose re-probe FAILS is a disappearance: mark it, so every later read
/// serves an honest 503 instead of the carried-forward section's stale bytes, and answer [`RootUnavailable`]. A failure
/// whose re-probe still PASSES is NOT a disappearance (a corrupt repo, an unknown git flag, a parser bug), and it is
/// returned unchanged, because laundering a genuine operational fault into "the disk is gone" is the mirror-image lie,
/// and it would leave the root permanently, wrongly Unavailable.
///
/// Which failures are even candidates is [`RootLossCandidate`]'s rule. A store call that has ALREADY classified itself
/// (the store's own mark-then-fail) arrives as `RootStoreError::Unavailable` and passes straight through: it is marked,
/// and there is nothing left to decide.
///
/// The probe is the store's [`ContentStore::available`], for the history port too: a root's work tree IS its content
/// tree, so one probe answers for both backends and there is exactly one notion of "is it there".
///
/// Constructed off the [`RootAvailability`] holder every user already holds (`IndexBuilder`, `WritePipeline`,
/// `GuardedReadFacade`), so putting the rule in one place costs no new wiring.
#[derive(Debug)]
pub struct RootLossClassifier {
    availability: Arc<RootAvailability>,
}

impl RootLossClassifier {
    pub fn new(availability: Arc<RootAvailability>) -> Self {
        RootLossClassifier { availability }
    }

    /// Probes `store` and MARKS `root` if it is gone, answering whether it was. A live root answers false and marks
    /// nothing, so a mark is true by construction. The callers that must still produce their own outcome (the write
    /// pipeline's post-write catches: bytes ARE on disk, the dirty mark IS retained) use this directly: marking and
    /// answering are separate obligations.
    // hazard 11: Kotlin lets a throwing `available()` out of here (RootLossClassifier.kt:45); see the note on
    // `ContentStore::available` for what it throws. That failure is the `Err`, and nothing is marked. Callers pass it on:
    // `guarding` below; IndexSourceReader.kt:40, :46 and :72, where it fails the rebuild pass; WritePipeline.kt:493,
    // called from inside the post-write catches at :266 and :513 (the throw escapes them and replaces
    // WrittenButUnindexed) and the reconcile loop's catch at :395 (it ends the loop); and AdoptionPass.kt:350, where
    // it aborts the run.
    pub fn mark_if_gone(
        &self,
        root: &RootName,
        store: &dyn ContentStore,
    ) -> Result<bool, RootStoreError> {
        if store.available()? {
            return Ok(false);
        }
        self.availability
            .mark_unavailable(root, UnavailableCause::Vanished);
        tracing::warn!(
            "root '{root}' is no longer available; it will serve 503 until it is restored and the server restarted"
        );
        Ok(true)
    }

    /// Runs `call` against `root`'s backend under the exit-boundary rule: a root-loss carrier that the probe CONFIRMS
    /// becomes a marked [`RootUnavailable`] (the wire's one 503), and anything else propagates as itself.
    ///
    /// This is what a request-serving surface wants. A rebuild instead wants to SKIP and carry the root's last-good
    /// section, so it uses [`RootLossClassifier::mark_if_gone`] behind its own classifier rather than this.
    ///
    /// `O: From<RootStoreError>` carries the probe's own failure: Kotlin lets a throwing `available()` out of the
    /// catch arm, replacing the call's failure.
    pub fn guarding<T, E, O>(
        &self,
        root: &RootName,
        store: &dyn ContentStore,
        call: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, O>
    where
        E: RootLossCandidate,
        O: From<RootUnavailable> + From<E> + From<RootStoreError>,
    {
        let failure = match call() {
            Ok(value) => return Ok(value),
            Err(failure) => failure,
        };
        // hazard 11: Kotlin's arms (RootLossClassifier.kt:63-68) rethrow a `RootUnavailable` as the carrier the store
        // already marked, and re-probe an IOException or a HistoryCommandException. A non-candidate, the
        // already-classified `RootStoreError::Unavailable` included, skips the probe and is returned as itself; the
        // edge funnels answer it (RouteSupport.kt:401 for RootUnavailable, the catch-all 500 for the rest).
        if !failure.is_root_loss_candidate() {
            return Err(failure.into());
        }
        // hazard 11: `rootGone` (RootLossClassifier.kt:72-73): a live root returns the failure unchanged, a gone one
        // answers RootUnavailable. GuardedReadFacade.kt:247 and :253 let both reach the edge (503 or 500), and
        // IndexBuilder.kt:626 lets them out of `reindex` into WritePipeline's containment (:262-269 on create,
        // :509-516 on save).
        if !self.mark_if_gone(root, store)? {
            return Err(failure.into());
        }
        Err(RootUnavailable {
            root: root.clone(),
            reason: UnavailableCause::Vanished,
        }
        .into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::content::{
        CasResult, ContentEntry, ContentStat, CreateResult, ScanResult, StoreRead, TreePath,
        WatchCallbacks, WatchHandle,
    };
    use crate::history::HistoryCommandException;
    use crate::principal::EditGrant;
    use crate::service::ServiceError;
    use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead};

    fn holder() -> Arc<RootAvailability> {
        Arc::new(RootAvailability::new(Arc::new(crate::kt::SystemClock)))
    }

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    /// A live store: nothing scripted down.
    fn live() -> FakeContentStore {
        FakeContentStore::new()
    }

    /// A gone store: `FakeContentStore` reports unavailable once any path reads `RootDown`.
    fn gone() -> FakeContentStore {
        FakeContentStore::new().with("down.md", FakeRead::RootDown)
    }

    /// A store whose probe fails, counting the probes; nothing else is called.
    struct FailingProbe {
        probes: AtomicUsize,
    }

    impl FailingProbe {
        fn new() -> FailingProbe {
            FailingProbe {
                probes: AtomicUsize::new(0),
            }
        }
    }

    impl ContentStore for FailingProbe {
        fn available(&self) -> Result<bool, RootStoreError> {
            self.probes.fetch_add(1, Ordering::SeqCst);
            Err(RootStoreError::Other("epoch revoke failed".into()))
        }
        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            unreachable!()
        }
        fn read(&self, _: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            unreachable!()
        }
        fn read_classified(&self, _: &TreePath) -> Result<StoreRead, RootStoreError> {
            unreachable!()
        }
        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            unreachable!()
        }
        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            unreachable!()
        }
        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            unreachable!()
        }
        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            unreachable!()
        }
        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            unreachable!()
        }
        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            unreachable!()
        }
        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            unreachable!()
        }
    }

    fn io(message: &str) -> RootStoreError {
        RootStoreError::Io(std::io::Error::other(message.to_owned()))
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_root_store_failure_is_a_candidate_only_when_it_is_io() {
        let unavailable = RootStoreError::Unavailable(RootUnavailable {
            root: RootName::PRIMARY,
            reason: UnavailableCause::Vanished,
        });
        assert!(!unavailable.is_root_loss_candidate());
        assert!(RootStoreError::Io(std::io::Error::other("EIO")).is_root_loss_candidate());
        assert!(!RootStoreError::Other("parser bug".into()).is_root_loss_candidate());
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_history_failure_is_a_candidate_when_it_is_a_command_failure_or_io() {
        let command = HistoryError::Command(HistoryCommandException::new("git exited 128"));
        assert!(command.is_root_loss_candidate());
        assert!(HistoryError::Io(std::io::Error::other("EIO")).is_root_loss_candidate());
        assert!(!HistoryError::Other("startup gate refused".into()).is_root_loss_candidate());
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:44-51: a live probe marks nothing; a failed one marks VANISHED once.
    #[test]
    fn mark_if_gone_marks_only_a_root_whose_probe_fails() {
        let availability = holder();
        let classifier = RootLossClassifier::new(availability.clone());
        assert!(!classifier.mark_if_gone(&notes(), &live()).unwrap());
        assert!(availability.current().is_available(&notes()));

        assert!(classifier.mark_if_gone(&notes(), &gone()).unwrap());
        let snapshot = availability.current();
        assert_eq!(
            snapshot.unavailable()[&notes()].cause,
            UnavailableCause::Vanished
        );
        assert!(snapshot.is_available(&RootName::PRIMARY));
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:45: a throwing probe leaves `markIfGone`, and nothing is marked.
    #[test]
    fn mark_if_gone_returns_the_probes_failure_and_marks_nothing() {
        let availability = holder();
        let classifier = RootLossClassifier::new(availability.clone());
        match classifier.mark_if_gone(&notes(), &FailingProbe::new()) {
            Err(RootStoreError::Other(cause)) => {
                assert_eq!(cause.to_string(), "epoch revoke failed")
            }
            other => panic!("expected the probe's Other, got {other:?}"),
        }
        assert!(availability.current().unavailable().is_empty());
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:65-66 and :71-74: a store reporting unavailable turns `Io` into
    // RootUnavailable (marked), and one reporting available returns the `Io` unchanged (unmarked).
    #[test]
    fn guarding_turns_io_into_root_unavailable_only_when_the_store_reports_unavailable() {
        let availability = holder();
        let classifier = RootLossClassifier::new(availability.clone());

        let on_gone: Result<(), RootStoreError> =
            classifier.guarding(&notes(), &gone(), || Err::<(), _>(io("EIO")));
        match on_gone {
            Err(RootStoreError::Unavailable(unavailable)) => {
                assert_eq!(unavailable.root, notes());
                assert_eq!(unavailable.reason, UnavailableCause::Vanished);
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
        assert!(!availability.current().is_available(&notes()));

        let fresh = holder();
        let on_live: Result<(), RootStoreError> =
            RootLossClassifier::new(fresh.clone())
                .guarding(&notes(), &live(), || Err::<(), _>(io("EIO")));
        match on_live {
            Err(RootStoreError::Io(cause)) => assert_eq!(cause.to_string(), "EIO"),
            other => panic!("expected the Io unchanged, got {other:?}"),
        }
        assert!(fresh.current().unavailable().is_empty());
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:67: a HistoryCommandException is re-probed too, and lifts into
    // `ServiceError::RootUnavailable` on a gone root; on a live one it stays the history failure, as `Internal`.
    #[test]
    fn guarding_reprobes_a_history_command_failure_and_lifts_into_service_error() {
        let command = || {
            Err::<(), _>(HistoryError::Command(HistoryCommandException::new(
                "git exited 128",
            )))
        };
        let on_gone: Result<(), ServiceError> =
            RootLossClassifier::new(holder()).guarding(&notes(), &gone(), command);
        assert!(matches!(on_gone, Err(ServiceError::RootUnavailable(_))));

        let on_live: Result<(), ServiceError> =
            RootLossClassifier::new(holder()).guarding(&notes(), &live(), command);
        match on_live {
            Err(ServiceError::Internal(cause)) => assert_eq!(cause.to_string(), "git exited 128"),
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:63-64 and :65-69: an already-classified RootUnavailable and every
    // non-candidate pass through without a probe, so a failing probe is never reached.
    #[test]
    fn guarding_passes_a_non_candidate_through_without_probing() {
        let store = FailingProbe::new();
        let classifier = RootLossClassifier::new(holder());
        let classified: Result<(), RootStoreError> = classifier.guarding(&notes(), &store, || {
            Err::<(), _>(RootStoreError::Unavailable(RootUnavailable {
                root: notes(),
                reason: UnavailableCause::WatcherFailed,
            }))
        });
        match classified {
            Err(RootStoreError::Unavailable(unavailable)) => {
                assert_eq!(unavailable.reason, UnavailableCause::WatcherFailed)
            }
            other => panic!("expected the Unavailable unchanged, got {other:?}"),
        }
        let other: Result<(), RootStoreError> = classifier.guarding(&notes(), &store, || {
            Err::<(), _>(RootStoreError::Other("parser bug".into()))
        });
        assert!(matches!(other, Err(RootStoreError::Other(_))));
        let history: Result<(), ServiceError> = classifier.guarding(&notes(), &store, || {
            Err::<(), _>(HistoryError::Other("gate refused".into()))
        });
        assert!(matches!(history, Err(ServiceError::Internal(_))));
        let value: Result<i32, RootStoreError> =
            classifier.guarding(&notes(), &store, || Ok::<_, RootStoreError>(7));
        assert_eq!(value.unwrap(), 7);
        assert_eq!(store.probes.load(Ordering::SeqCst), 0);
    }

    // Not in the Kotlin suite. RootLossClassifier.kt:72: a throwing probe inside `rootGone` replaces the call's failure.
    #[test]
    fn guarding_returns_the_probes_failure_in_place_of_the_calls() {
        let store = FailingProbe::new();
        let result: Result<(), RootStoreError> =
            RootLossClassifier::new(holder())
                .guarding(&notes(), &store, || Err::<(), _>(io("EIO")));
        match result {
            Err(RootStoreError::Other(cause)) => {
                assert_eq!(cause.to_string(), "epoch revoke failed")
            }
            other => panic!("expected the probe's failure, got {other:?}"),
        }
        assert_eq!(store.probes.load(Ordering::SeqCst), 1);
    }
}
