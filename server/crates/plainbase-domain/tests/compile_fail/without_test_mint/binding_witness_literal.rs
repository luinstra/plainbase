// Only the absence pass builds the filtered witness binding reads, after its proofs are applied.
use std::marker::PhantomData;

use indexmap::IndexMap;
use plainbase_domain::service::BindingWitness;

fn main() {
    let _witness = BindingWitness(IndexMap::new(), PhantomData);
}
