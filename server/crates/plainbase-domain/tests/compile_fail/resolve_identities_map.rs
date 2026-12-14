// Identity binding takes the absence pass's filtered `BindingWitness`, never the full witness map it filters.
use std::collections::HashSet;

use indexmap::IndexMap;
use plainbase_domain::root::{RootedPath, Witness};
use plainbase_domain::service::IndexIdentityAssignments;

fn probe(assignments: &IndexIdentityAssignments, witnessed: &IndexMap<RootedPath, Witness>) {
    let _ = assignments.resolve_identities(
        &[],
        witnessed,
        &HashSet::new(),
        &HashSet::new(),
        &mut Vec::new(),
        false,
    );
}

fn main() {}
