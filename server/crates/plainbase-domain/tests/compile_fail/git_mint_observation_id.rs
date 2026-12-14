// The GIT mint stamps a proof from the pass's capture only; there is no parameter for a token read later.
use plainbase_domain::root::{AbsenceProof, ObservationId, RootName};
use plainbase_domain::service::PassStamps;

fn probe(stamps: &PassStamps) {
    let _ = AbsenceProof::git(
        stamps,
        RootName::PRIMARY,
        ObservationId::new(1),
        Default::default(),
    );
}

fn main() {}
