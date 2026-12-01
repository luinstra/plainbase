// The capture's stamps have no default: an empty or zeroed stamp set is not a capture.
use plainbase_domain::service::PassStamps;

fn main() {
    let _stamps = PassStamps::default();
}
