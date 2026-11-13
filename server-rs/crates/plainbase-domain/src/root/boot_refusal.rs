//! Port of `server/src/main/kotlin/com/plainbase/domain/root/BootRefusal.kt`.

use indexmap::IndexSet;

use crate::root::RootName;

/// ONE boot refusal, as a VALUE. `key` is its identity for the CLI's baseline
/// diff; `message` is what the operator reads. They are deliberately DIFFERENT things, and both halves of
/// that are load-bearing:
///
///  - the message names PATHS, so an unrelated `root add` can change its text without the fault changing;
///  - the legacy and explicit arms of the topology matrix word the SAME fault differently (a legacy
///    `DATA_DIR == CONTENT_DIR` says "DATA_DIR and CONTENT_DIR must be different directories"; the same
///    install after one `root add` is EXPLICIT and says "roots.docs and DATA_DIR must be different
///    directories"), so a diff over prose calls a PRE-EXISTING fault NEW and traps the operator inside a
///    config only this command can repair.
///
/// **Diff the KEY. Print the MESSAGE.** `plainbase root` refuses if and only if the candidate introduces a
/// key the current config does not already have; a key present in both is the operator's own, and warns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootRefusal {
    pub kind: Kind,
    /// Kotlin `Set<RootName>` in declaration order. An `IndexSet` keeps that order, and its equality ignores it, as Kotlin's does.
    pub roots: IndexSet<RootName>,
    pub message: String,
}

impl BootRefusal {
    /// The refusal's identity. The roots are what stop a coarse kind from masking a real fault: a pre-existing
    /// `Kind::RootVsDataDir` on `x` cannot hide a new one on `y`, because the keys differ. Within one root
    /// and one kind the fault was already there, which is the definition of pre-existing.
    ///
    /// Kotlin keys a `Pair<Kind, Set<RootName>>`, and set equality is order-free. Rust uses `Eq` on the
    /// `IndexSet` for the same reason, and the key does not implement `Hash`: `RootName` has no `Ord`, so a
    /// `BTreeSet` would add an ordering Kotlin never had, and an `IndexSet`'s `Hash` depends on insertion
    /// order, which would break `Eq` for equal sets.
    pub fn key(&self) -> (Kind, &IndexSet<RootName>) {
        (self.kind, &self.roots)
    }
}

/// The kind of a boot refusal. The variant names are the Kotlin `Kind` constants.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// The primary root is missing, not a directory, unreadable/unsearchable, or will not canonicalize.
    PrimaryUnusable,

    /// Two roots resolve to the same directory, or one nests inside the other. Keyed by the PAIR, as a
    /// SET rather than an ordered couple. An ordered key would also work TODAY: the matrix walks
    /// `(i, j)` with `j > i`, `add` appends and `remove` filters, so a surviving pair's orientation
    /// cannot flip (Invariant R). The set is chosen precisely so the diff does not DEPEND on that: a key
    /// that is correct only because of an invariant declared three decisions away is a key that breaks
    /// the day someone weakens the invariant, silently, in the direction of writing an unbootable config.
    RootPair,

    /// A root collides with DATA_DIR (equal, inside it, or a declared-vs-real nesting mismatch).
    RootVsDataDir,

    /// The object-mode required-key matrix. Unreachable from the CLI; present so `serve` shares one type.
    ObjectKeys,

    /// The ADR-0008 fail-closed bind guard. Root-independent, so `roots` is empty.
    BindGuard,

    /// `gateCheck()` failed for this root: missing binary, version floor, access probe, or the native-history guard.
    GitGate,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_the_kind_and_the_root_set_and_ignores_the_message() {
        let notes = RootName::require("notes").unwrap();
        let first = BootRefusal {
            kind: Kind::RootVsDataDir,
            roots: IndexSet::from([notes.clone()]),
            message: "one wording".to_owned(),
        };
        let second = BootRefusal {
            message: "another wording".to_owned(),
            ..first.clone()
        };
        assert_eq!(first.key(), second.key());
        let other_root = BootRefusal {
            roots: IndexSet::from([RootName::PRIMARY]),
            ..first.clone()
        };
        assert_ne!(first.key(), other_root.key());
    }

    #[test]
    fn a_root_pair_key_does_not_depend_on_the_order_of_the_pair() {
        let a = RootName::require("alpha").unwrap();
        let b = RootName::require("beta").unwrap();
        let forward = BootRefusal {
            kind: Kind::RootPair,
            roots: IndexSet::from([a.clone(), b.clone()]),
            message: String::new(),
        };
        let reversed = BootRefusal {
            roots: IndexSet::from([b, a]),
            ..forward.clone()
        };
        assert_eq!(forward.key(), reversed.key());
    }
}
