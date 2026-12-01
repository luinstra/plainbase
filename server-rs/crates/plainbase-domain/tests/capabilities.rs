//! Compile-fail probes for absence pass and grant capabilities. Each selected case must be refused, and its
//! `.stderr` pins the error code that refuses it, so a case that starts compiling, or fails for another reason, turns
//! this test red.
//!
//! - `pass_stamps_literal`: a `PassStamps` cannot be built outside the absence pass (E0451, private fields).
//! - `pass_stamps_default`: nor defaulted (E0599, no `default`).
//! - `binding_witness_literal`: nor can the `BindingWitness` binding reads (E0423, private fields).
//! - `resolve_identities_map`: identity binding cannot be handed a plain witness map, only the pass's `BindingWitness`
//!   (E0308).
//! - `git_mint_observation_id`: the GIT mint takes no stamp parameter, so an observation id read late cannot reach a
//!   proof (E0061).
//! - `grant_mint_literal` and `grant_literals`: the mint and all five grants have private fields (E0451).
//! - `grant_constructors`: all five constructors require a mint (E0061), and neither the mint nor any grant
//!   implements `Default` (E0277).
//! - `grant_test_factories`: without `test-mint`, all five grant factories are absent (E0425), as is
//!   `GrantMint::for_tests` (E0599).
//!
//! trybuild compiles each case as a separate crate, so these probes see only `pub` items; a `pub(crate)` widening
//! inside the crate is invisible to them and stays a review item. A rustc upgrade can change the snapshots' wording:
//! after regenerating them, check that each `.stderr` still carries its error code.

#[test]
fn the_capabilities_cannot_be_forged() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/*.rs");
    // The binding witness literal and stamp default cases keep separate snapshots because the feature adds
    // a constructor to their diagnostics. The grant factory probe only runs with the feature off.
    #[cfg(not(feature = "test-mint"))]
    cases.compile_fail("tests/compile_fail/without_test_mint/*.rs");
    #[cfg(feature = "test-mint")]
    cases.compile_fail("tests/compile_fail/with_test_mint/*.rs");
}
