# Ledger: git/git

One row per Kotlin test that exercises the no-op history provider. Other uses as a fixture for
runtime selection, indexing, writing, routing or warnings test those callers, not this provider.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/NoOpHistoryProviderTest.kt | no .git is created and every op is a no-op | `no_op_history_provider::tests::no_git_is_created_and_every_op_is_a_no_op` | ported with the same path, content and revisions; the disposable directory remains unbound to the provider as in Kotlin |
| frameworks/git/HistoryGateCheckTest.kt | NoOp gate-check is always a clean no-op | `no_op_history_provider::tests::no_op_gate_check_is_always_a_clean_no_op` | ported, successful no-op startup gate |
| frameworks/git/DiscussionCommitTest.kt | the noop provider commits nothing | `no_op_history_provider::tests::the_noop_provider_commits_nothing` | ported, same empty change list, message and default test identity; matches the Committed variant and both null fields |

Rust-only tests:

- `a_disabled_provider_never_supplies_absence_or_blob_evidence` checks disabled status, fail-closed
  absence reads (including identical revisions), and inherited unverifiable blob reads.
- `inputs_do_not_enable_history_and_diff_keeps_its_requested_revisions_and_path` checks explicit
  identities, nonempty put/delete changes, a supplied negative log limit, and the whole diff value.

No Kotlin test of this provider is deferred or not applicable.
