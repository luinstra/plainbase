use argon2::Block;
use zeroize::Zeroize;

#[test]
fn argon2_memory_wiping_feature_is_enabled() {
    let mut block = Block::default();
    block.as_mut().fill(1);
    block.zeroize();
    assert!(block.as_ref().iter().all(|word| *word == 0));
}
