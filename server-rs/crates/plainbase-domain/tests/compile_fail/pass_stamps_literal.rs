// The capture's stamps can be read by anyone and built only by the absence pass.
use plainbase_domain::service::PassStamps;

fn main() {
    let _stamps = PassStamps {
        observation: Default::default(),
        binding: Default::default(),
    };
}
