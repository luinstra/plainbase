//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AmbiguousIdMap.kt`.

use std::fmt;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::model::IdentityIssue;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    BindOutcome, ClaimantState, IdBinding, IdMapRepository, StoreError, Supersession,
};
use plainbase_domain::root::{RetiredBinding, RootName, RootedPageId, RootedPath};

// Kotlin interface delegation forwards every operation the fixture does not override.
macro_rules! delegate_to_real {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $output:ty;)*) => {
        $(fn $name(&self, $($arg: $ty),*) -> Result<$output, StoreError> {
            self.real.$name($($arg),*)
        })*
    };
}

macro_rules! delegate_unmodified {
    () => {
        delegate_to_real! {
            find(path: &RootedPath) -> Option<IdBinding>;
            retired_unbound_ids() -> IndexSet<RootedPageId>;
            is_retired_unbound(rooted: &RootedPageId) -> bool;
            retired_bindings() -> Vec<RetiredBinding>;
            bind(path: &RootedPath, id: PageId, materialized: bool, supersession: &Supersession) -> BindOutcome;
            confirm_unchanged_bindings(expected: &[IdBinding]) -> bool;
            mark_materialized(path: &RootedPath) -> ();
            bindings() -> Vec<IdBinding>;
            roots() -> IndexSet<RootName>;
            record(issue: &IdentityIssue) -> ();
            issues() -> Vec<IdentityIssue>;
        }
    };
}

fn live_binding(root: &RootName, id: PageId) -> Result<IdBinding, StoreError> {
    let path = TreePath::require(&format!("live/{}.md", id.value()))
        .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
    Ok(IdBinding {
        id,
        path: RootedPath {
            root: root.clone(),
            path,
        },
        materialized: true,
    })
}

fn live_bindings(roots: &[RootName], id: PageId) -> Result<Vec<IdBinding>, StoreError> {
    roots.iter().map(|root| live_binding(root, id)).collect()
}

fn retired_binding(root: &RootName, path: TreePath, id: PageId) -> RetiredBinding {
    RetiredBinding {
        id,
        path: RootedPath {
            root: root.clone(),
            path,
        },
        materialized: false,
        retired_at: 0,
    }
}

// The synthetic claims have no real path on disk.
fn tombstone(root: &RootName, id: PageId) -> Result<RetiredBinding, StoreError> {
    let path = TreePath::require("retired/gone.md")
        .map_err(|error| StoreError::caused_by(error.to_string(), error))?;
    Ok(retired_binding(root, path, id))
}

fn unbind_snapshot(
    holder: &RootName,
    id: PageId,
    first: bool,
) -> Result<ClaimantState, StoreError> {
    if first {
        Ok(ClaimantState {
            live: vec![live_binding(holder, id)?],
            retired: Vec::new(),
        })
    } else {
        Ok(ClaimantState {
            live: Vec::new(),
            retired: vec![tombstone(holder, id)?],
        })
    }
}

/// Share one fake between the resolver and absence classifier so ambiguity and cross-root
/// moves reach both. Otherwise a snapshot/durable mismatch can become a 404 instead of a 503.
pub struct AmbiguousIdMap {
    real: Arc<dyn IdMapRepository>,
    ambiguous_id: PageId,
    live_roots: Vec<RootName>,
    retired_roots: Vec<RootName>,
}

impl AmbiguousIdMap {
    pub fn new(
        real: Arc<dyn IdMapRepository>,
        ambiguous_id: PageId,
        live_roots: Vec<RootName>,
        retired_roots: Vec<RootName>,
    ) -> Self {
        Self {
            real,
            ambiguous_id,
            live_roots,
            retired_roots,
        }
    }
}

impl IdMapRepository for AmbiguousIdMap {
    delegate_unmodified!();
    delegate_to_real! { retired_at(root: &RootName, id: PageId) -> Option<RetiredBinding>; }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id == self.ambiguous_id {
            Ok(self.live_roots.clone())
        } else {
            self.real.roots_holding_id(id)
        }
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id == self.ambiguous_id {
            Ok(self.retired_roots.clone())
        } else {
            self.real.retired_roots_holding_id(id)
        }
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        if id != self.ambiguous_id {
            return self.real.binding_in_root(root, id);
        }
        let count = self.live_roots.iter().filter(|live| *live == root).count();
        (count == 1).then(|| live_binding(root, id)).transpose()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        if id != self.ambiguous_id {
            return self.real.claimant_state(id);
        }
        // The resolver reads both lists as one snapshot. Preserve list order and duplicates.
        Ok(ClaimantState {
            live: live_bindings(&self.live_roots, id)?,
            retired: self
                .retired_roots
                .iter()
                .map(|root| tombstone(root, id))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// A rooted miss with a tombstone at the specified path and configurable live claimants.
pub struct RetiredElsewhereIdMap {
    real: Arc<dyn IdMapRepository>,
    retired_id: PageId,
    retired_root: RootName,
    retired_path: TreePath,
    live_roots: Vec<RootName>,
}

impl RetiredElsewhereIdMap {
    pub fn new(
        real: Arc<dyn IdMapRepository>,
        retired_id: PageId,
        retired_root: RootName,
        retired_path: TreePath,
        live_roots: Vec<RootName>,
    ) -> Self {
        Self {
            real,
            retired_id,
            retired_root,
            retired_path,
            live_roots,
        }
    }
}

impl IdMapRepository for RetiredElsewhereIdMap {
    delegate_unmodified!();

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id == self.retired_id {
            Ok(self.live_roots.clone())
        } else {
            self.real.roots_holding_id(id)
        }
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id == self.retired_id {
            Ok(vec![self.retired_root.clone()])
        } else {
            self.real.retired_roots_holding_id(id)
        }
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        if id == self.retired_id && self.live_roots.contains(root) {
            live_binding(root, id).map(Some)
        } else {
            self.real.binding_in_root(root, id)
        }
    }

    fn retired_at(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<RetiredBinding>, StoreError> {
        if id == self.retired_id && *root == self.retired_root {
            Ok(Some(retired_binding(root, self.retired_path.clone(), id)))
        } else {
            self.real.retired_at(root, id)
        }
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        if id != self.retired_id {
            return self.real.claimant_state(id);
        }
        Ok(ClaimantState {
            live: live_bindings(&self.live_roots, id)?,
            retired: vec![retired_binding(
                &self.retired_root,
                self.retired_path.clone(),
                id,
            )],
        })
    }
}

/// Models a delete occurring between the resolver's first claimant snapshot and the absence
/// recheck within the same request. Both readers share this instance to observe that order.
pub struct RacingUnbindIdMap {
    real: Arc<dyn IdMapRepository>,
    racing_id: PageId,
    holder: RootName,
    raced: AtomicBool,
}

impl RacingUnbindIdMap {
    pub fn new(real: Arc<dyn IdMapRepository>, racing_id: PageId, holder: RootName) -> Self {
        Self {
            real,
            racing_id,
            holder,
            raced: AtomicBool::new(false),
        }
    }
}

impl IdMapRepository for RacingUnbindIdMap {
    delegate_unmodified!();
    delegate_to_real! { retired_at(root: &RootName, id: PageId) -> Option<RetiredBinding>; }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id != self.racing_id {
            return self.real.roots_holding_id(id);
        }
        Ok(if self.raced.load(Ordering::Relaxed) {
            Vec::new()
        } else {
            vec![self.holder.clone()]
        })
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id != self.racing_id {
            return self.real.retired_roots_holding_id(id);
        }
        // The delete leaves a tombstone for the conflict response.
        Ok(if self.raced.load(Ordering::Relaxed) {
            vec![self.holder.clone()]
        } else {
            Vec::new()
        })
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        if id != self.racing_id {
            return self.real.binding_in_root(root, id);
        }
        (root == &self.holder && !self.raced.swap(true, Ordering::Relaxed))
            .then(|| live_binding(root, id))
            .transpose()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        if id != self.racing_id {
            return self.real.claimant_state(id);
        }
        unbind_snapshot(&self.holder, id, !self.raced.swap(true, Ordering::Relaxed))
    }
}

/// Models a delete between the initial live check and the rooted permalink's absence recheck.
/// The later snapshot sees the tombstone and gives 410. Taking a single early snapshot would
/// retain the stale live binding and give 404.
pub struct RootedUnbindRaceIdMap {
    real: Arc<dyn IdMapRepository>,
    racing_id: PageId,
    holder: RootName,
    reads: AtomicI32,
}

impl RootedUnbindRaceIdMap {
    pub fn new(real: Arc<dyn IdMapRepository>, racing_id: PageId, holder: RootName) -> Self {
        Self {
            real,
            racing_id,
            holder,
            reads: AtomicI32::new(0),
        }
    }

    fn first_read(&self) -> bool {
        self.reads.fetch_add(1, Ordering::Relaxed) == 0
    }
}

impl IdMapRepository for RootedUnbindRaceIdMap {
    delegate_unmodified!();
    delegate_to_real! { retired_at(root: &RootName, id: PageId) -> Option<RetiredBinding>; }

    fn roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id != self.racing_id {
            return self.real.roots_holding_id(id);
        }
        Ok(if self.first_read() {
            vec![self.holder.clone()]
        } else {
            Vec::new()
        })
    }

    fn retired_roots_holding_id(&self, id: PageId) -> Result<Vec<RootName>, StoreError> {
        if id == self.racing_id {
            Ok(vec![self.holder.clone()])
        } else {
            self.real.retired_roots_holding_id(id)
        }
    }

    fn binding_in_root(
        &self,
        root: &RootName,
        id: PageId,
    ) -> Result<Option<IdBinding>, StoreError> {
        if id != self.racing_id {
            return self.real.binding_in_root(root, id);
        }
        // Even a binding check for the wrong root consumes the first read.
        (self.first_read() && root == &self.holder)
            .then(|| live_binding(root, id))
            .transpose()
    }

    fn claimant_state(&self, id: PageId) -> Result<ClaimantState, StoreError> {
        if id != self.racing_id {
            return self.real.claimant_state(id);
        }
        unbind_snapshot(&self.holder, id, self.first_read())
    }
}

macro_rules! debug_id_maps {
    ($($name:ident),* $(,)?) => {
        $(impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        })*
    };
}

debug_id_maps!(
    AmbiguousIdMap,
    RetiredElsewhereIdMap,
    RacingUnbindIdMap,
    RootedUnbindRaceIdMap
);
