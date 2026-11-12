//! Compile-fail probes for the absence pass's capabilities. Each case under `compile_fail/` must be refused, and its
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
//!
//! trybuild compiles each case as a separate crate, so these probes see only `pub` items; a `pub(crate)` widening
//! inside the crate is invisible to them and stays a review item. A rustc upgrade can change the snapshots' wording:
//! after regenerating them, check that each `.stderr` still carries its error code.

#[test]
fn the_absence_pass_capabilities_cannot_be_forged() {
    let cases = trybuild::TestCases::new();
    cases.compile_fail("tests/compile_fail/*.rs");
    // With `test-mint` on, rustc's diagnostic for these two cases also names the `for_tests` constructor the feature
    // compiles in, so each keeps one snapshot per feature set; the cases themselves are the same file.
    #[cfg(not(feature = "test-mint"))]
    cases.compile_fail("tests/compile_fail/without_test_mint/*.rs");
    #[cfg(feature = "test-mint")]
    cases.compile_fail("tests/compile_fail/with_test_mint/*.rs");
}
