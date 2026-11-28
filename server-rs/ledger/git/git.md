# Ledger: git/git

One row per Kotlin test that exercises the no-op history provider. Other uses as a fixture for
runtime selection, indexing, writing, routing or warnings test those callers, not this provider.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/NoOpHistoryProviderTest.kt | no .git is created and every op is a no-op | `no_op_history_provider::tests::no_git_is_created_and_every_op_is_a_no_op` | ported with the same path, content and revisions; a tempfile-owned disposable directory remains unbound to the provider as in Kotlin; no content line-count assertion exists |
| frameworks/git/HistoryGateCheckTest.kt | NoOp gate-check is always a clean no-op | `no_op_history_provider::tests::no_op_gate_check_is_always_a_clean_no_op` | ported, successful no-op startup gate |
| frameworks/git/DiscussionCommitTest.kt | the noop provider commits nothing | `no_op_history_provider::tests::the_noop_provider_commits_nothing` | ported, same empty change list, message and default test identity; matches the Committed variant and both null fields |

Rust-only tests:

- `a_disabled_provider_never_supplies_absence_or_blob_evidence` checks disabled status, fail-closed
  absence reads (including identical revisions), and inherited unverifiable blob reads.
- `inputs_do_not_enable_history_and_diff_keeps_its_requested_revisions_and_path` checks explicit
  identities, nonempty put/delete changes, a supplied negative log limit, and the whole diff value.

No Kotlin test of this provider is deferred or not applicable.

## Git executor

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitExecutorTest.kt | the assembled argv pins the -c config + the args | `git_executor::tests::the_assembled_argv_pins_the_c_config_the_args` | ported, full ordered argv golden also pins foreground maintenance and fsmonitor |
| frameworks/git/GitExecutorTest.kt | operation diagnostics use only safe Git categories | `git_executor::tests::operation_diagnostics_use_only_safe_git_categories` | ported, same five argument lists plus an empty-list control |
| frameworks/git/GitExecutorTest.kt | the environment is hermetic: pinned HOME + nulled config + no-prompt (ambient HOME cannot leak) | `git_executor::tests::the_environment_is_hermetic_pinned_home_nulled_config_no_prompt_ambient_home_cannot_leak` | ported, also pins literal pathspecs and absence of ambient PATH |
| frameworks/git/GitExecutorTest.kt | parseSha accepts a 64-hex SHA-256 object id and a 40-hex SHA-1, rejects partial/garbage (r6e) | `git_executor::tests::parse_sha_accepts_a_64_hex_sha_256_object_id_and_a_40_hex_sha_1_rejects_partial_garbage_r6e` | ported, same seven cases plus uppercase, bare CR, Java control whitespace, NBSP, NEL, supplementary text and first-valid-line cases; 14-row fixture |
| frameworks/git/GitExecutorTest.kt | stderr output does not corrupt a parsed SHA (F1) | `git_executor::tests::stderr_output_does_not_corrupt_a_parsed_sha_f1` | ported, same ownership warning and 40-character SHA |
| frameworks/git/GitExecutorTest.kt | a git that floods stdout AND stderr does not deadlock | `git_executor::tests::a_git_that_floods_stdout_and_stderr_does_not_deadlock` | ported, both 50,000-line emissions and original greater-than-40,000 assertions |
| frameworks/git/GitExecutorTest.kt | a missing git binary yields a clean GitResult error, not a thrown stack trace | `git_executor::tests::a_missing_git_binary_yields_a_clean_git_result_error_not_a_thrown_stack_trace` | ported, same nonexistent binary; Git initialization omitted because spawn fails before any repository access |
| frameworks/git/GitExecutorTest.kt | a hung git is force-killed at the timeout and returns a GitResult failure (P1-1) | `git_executor::tests::a_hung_git_is_force_killed_at_the_timeout_and_returns_a_git_result_failure_p1_1` | ported, same sleep 60, two-second budget and fifteen-second bound; exact timeout text also checked |
| frameworks/git/GitExecutorTest.kt | a large stdin payload to a git that never reads it still force-kills at the timeout (P2) | `git_executor::tests::a_large_stdin_payload_to_a_git_that_never_reads_it_still_force_kills_at_the_timeout_p2` | ported, same exec sleep 60, 256 KiB x payload, two-second budget and fifteen-second bound |
| frameworks/git/GitExecutorTest.kt | stdout exceeding the byte cap force-kills git and returns an actionable failure, never an OOM (W5) | `git_executor::tests::stdout_exceeding_the_byte_cap_force_kills_git_and_returns_an_actionable_failure_never_an_oom_w5` | ported, same infinite producer, 64 KiB cap and fifteen-second bound |
| frameworks/git/GitExecutorTest.kt | stderr exceeding its byte cap also force-kills git and fails loud (W5) | `git_executor::tests::stderr_exceeding_its_byte_cap_also_force_kills_git_and_fails_loud_w5` | ported, same infinite producer, 64 KiB stderr cap and fifteen-second bound |
| frameworks/git/GitExecutorTest.kt | output under the cap is unaffected: a normal-size read returns its full stdout (W5) | `git_executor::tests::output_under_the_cap_is_unaffected_a_normal_size_read_returns_its_full_stdout_w5` | ported, same 1,000 payload lines and 64 KiB cap |
| frameworks/git/GitExecutorTest.kt | a git that spawns a pipe-holding child and hangs still returns within the bounded timeout (P2-1) | `git_executor::tests::a_git_that_spawns_a_pipe_holding_child_and_hangs_still_returns_within_the_bounded_timeout_p2_1` | ported, same background sleep 60 and wait, two-second budget and ten-second bound; an eight-second receive bound kills only the fixture group on failure so the mutant cannot strand the runner |
| frameworks/git/GitExecutorTest.kt | interrupting the caller kills the entire git process tree and restores its interrupt flag | `git_bundle_dr::tests::interrupting_the_caller_kills_the_entire_git_process_tree_and_restores_its_interrupt_flag` | ported through the bundle ship's stop, the Rust input for this interruption: the same fake git (the parent publishes its pid, starts `sleep 60 &`, publishes the child's pid and waits; `tests/fixtures/git_bundle_dr/stoppable-git.sh`) runs `gc` through `run_stoppable` with a 30-second budget, then `ShipStop::request`; within the same ten-second bound the result is exit -1 with exactly `git gc interrupted while completing the invocation`, and the parent, the child and the whole group are gone. Beyond Kotlin, a concurrent plain `run` on the same executor is still held after the stop and exits 0 once released. The interrupt flag's restoration is not applicable: "CompletionWait's interrupt half disappears" (D5:190), and nothing in the Rust server interrupts threads |
| frameworks/git/GitExecutorProcessNativeTest.kt | real Git normal result and stdin helper complete under the owner | `git_executor::tests::real_git_normal_result_and_stdin_helper_complete_under_the_owner` | ported, installed Git version probe, init and the same native process owner newline content through hash-object stdin; retains empty-stderr assertion |
| frameworks/git/GitExecutorProcessNativeTest.kt | synthetic bare Z never waives a multi-thread process | `git_executor::tests::proc_stat_records_and_zombie_only_groups` | adapted: a Z leader with two threads remains live; only a single-thread Z record proves completion, and adopted children must still be reaped |
| frameworks/git/GitExecutorCompletionTest.kt | fake Git PID observation waits for a complete line after '' | not applicable | tests only the JVM fixture awaitPid helper; Rust fixture publication is independently checked before parsing a complete newline-terminated PID |
| frameworks/git/GitExecutorCompletionTest.kt | fake Git PID observation waits for a complete line after '12' | not applicable | tests only the JVM fixture awaitPid helper; no production PID-file observer exists in Rust |
| frameworks/git/GitExecutorCompletionTest.kt | modeled OS identity retains same-PID handles and blocks completion on a later live identity | not applicable | ProcessHandle identity retention is replaced by kernel process-group ownership; no retained-handle API exists |
| frameworks/git/GitExecutorCompletionTest.kt | the Linux stat parser uses the final command close and validates identity fields | `git_executor::tests::proc_stat_records_and_zombie_only_groups` | adapted: 15 stat fixtures check PID, state, group and thread count, final command close, missing and malformed fields, plus live versus zombie-only group decisions and IO errors; cached start-tick identity belongs to ProcessHandle retention and has no counterpart |
| frameworks/git/GitExecutorCompletionTest.kt | synthetic Linux completion decisions remain pending for live states and sibling zombies | `git_executor::tests::proc_stat_records_and_zombie_only_groups` | adapted to group ownership: a live member retains the group with a zombie sibling; removing the live member completes the zombie-only group; no ProcessHandle identity model exists |
| frameworks/git/GitExecutorCompletionTest.kt | modeled Linux observation requires known original liveness around stat reads | not applicable | modeled ProcessHandle liveness around stat reads has no production counterpart |
| frameworks/git/GitExecutorCompletionTest.kt | the first abnormal cause wins in barrier-ordered races | `git_executor::tests::the_first_abnormal_cause_wins_in_barrier_ordered_races` | ported: Kotlin's barrier-ordered pair, `Interruption` (the bundle ship's stop) latched before `OutputOverflow`, keeps `Interruption`; beyond Kotlin, barrier-ordered timeout, output overflow and helper failure each keep the first cause and its error against a later helper failure |
| frameworks/git/GitExecutorCompletionTest.kt | an interrupted invocation wins before a later helper setup failure | not applicable | the interruption is re-expressed by the bundle ship's stop (`run_stoppable`), but the later cause is a helper-thread setup failure: Rust has no helper threads, so no setup failure can be injected; the interrupt flag has no counterpart ("CompletionWait's interrupt half disappears", D5:190) |
| frameworks/git/GitExecutorCompletionTest.kt | stdout overflow wins before a later interruption | `git_bundle_dr::tests::stdout_overflow_wins_before_a_later_interruption` | ported through `run_stoppable` (in the bundle DR module, the only place a `ShipStop` can be made): the fake git (`tests/fixtures/git_bundle_dr/first-cause-before-stop.sh`) starts a pipe holder outside its group, then overflows stdout past a 64 KiB cap; with its group killed and the invocation still pending on the holder, the stop is requested, and once released the result is exit -1 with the read-cap text and no interruption. Where Kotlin held its overflow helper thread, the holder keeps the invocation pending; the interrupt flag has no counterpart (D5:190) |
| frameworks/git/GitExecutorCompletionTest.kt | stderr overflow wins before a later interruption | `git_bundle_dr::tests::stderr_overflow_wins_before_a_later_interruption` | ported as the stdout row, with stderr overflowing while the holder keeps stdout open: exit -1 with the read-cap text and no interruption; the interrupt flag has no counterpart (D5:190) |
| frameworks/git/GitExecutorCompletionTest.kt | helper setup failure wins before a later interruption | not applicable | the later interruption is re-expressible by the bundle ship's stop, but the first cause is a helper-thread setup failure, which cannot be injected: Rust has no helper threads |
| frameworks/git/GitExecutorCompletionTest.kt | timeout wins before a later interruption | `git_bundle_dr::tests::timeout_wins_before_a_later_interruption` | ported through `run_stoppable` over the same pipe-holder fixture in its waiting mode: the deadline kills the group while the holder keeps the invocation pending, then the stop is requested, and once released the result is exit -1 with exactly `git status timed out while completing the invocation`, and the calling thread logged one `git status completion pending` event, at level WARN as Kotlin's appender required, ending `cause=TIMEOUT`. The deadline is 10 s where Kotlin used 1 s, so the re-executed holder starts before it; the helper-thread counts have no counterpart (the executor drains its pipes on the calling thread), nor has the interrupt flag (D5:190) |
| frameworks/git/GitExecutorCompletionTest.kt | controlled fake Git parent exits before its child and returns zero | `git_executor::tests::controlled_fake_git_parent_exits_before_its_child_and_returns_zero` | ported: same zero parent exit and independently released pipe-holding child; asserts child and group disappearance; 30-second safety budget replaces two-second budget |
| frameworks/git/GitExecutorCompletionTest.kt | controlled fake Git parent exits before its child and returns nonzero | `git_executor::tests::controlled_fake_git_parent_exits_before_its_child_and_returns_nonzero` | ported: same exit 23 and independently released pipe-holding child; observer callbacks replaced by OS completion checks; 30-second safety budget replaces two-second budget |
| frameworks/git/GitExecutorCompletionTest.kt | controlled fake Git parent exit keeps the original deadline for a held child | `git_executor::tests::controlled_fake_git_parent_exit_keeps_the_original_deadline_for_a_held_child` | adapted: Rust uses a two-second budget in place of Kotlin's one second. The test clock starts at fixture readiness. Production starts its clock after spawn. The parent stays alive for the first second. A missed held-child observation window fails with a diagnostic. Completion must occur before 2.75 seconds from readiness, ahead of any reset deadline, with the exact timeout text and both process and group cleanup. Interruption and helper-thread seams have no counterpart. |
| frameworks/git/GitExecutorCompletionTest.kt | controlled fake Git retains a child that forks after parent exit | `git_executor::tests::controlled_fake_git_retains_a_child_that_forks_after_parent_exit` | ported: release parent, fork grandchild, release intermediate child, then release grandchild; all descendant pipes closed so group membership alone retains the caller; 30-second safety budget replaces two-second budget |
| frameworks/git/GitExecutorCompletionTest.kt | a child surviving the original deadline produces sticky timeout after confirmation | `git_executor::tests::a_child_surviving_the_original_deadline_produces_sticky_timeout_after_confirmation` | ported: background sleep 60 and wait, one-second deadline; failure remains timeout after group and pipes complete |
| frameworks/git/GitExecutorCompletionTest.kt | repeated interruption keeps one sticky cause while confirmation continues | `git_bundle_dr::tests::repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues` | ported through `run_stoppable` over the pipe-holder fixture in its waiting mode with a 30 s deadline, where Kotlin held a descendant through its completion observer: the stop is requested, the group is killed while the holder keeps the invocation pending, the stop is requested again, and 100 ms later the invocation is still pending; once released the result is exit -1 with exactly `git status interrupted while completing the invocation`, and, beyond Kotlin, which captured no log here, one `git status completion pending` event, at level WARN, ending `cause=INTERRUPTION`. The interrupt flag has no counterpart (D5:190) |
| frameworks/git/GitExecutorCompletionTest.kt | partial helper setup failure stays inside the acquired process obligation | not applicable | injects failure on creation of the second helper thread; Rust has no helper threads, and its post-spawn pipe setup failure (`prepare_pipe` latches a helper failure, then the group is killed and awaited) has no injection seam |
| frameworks/git/GitExecutorCompletionTest.kt | a helper body failure after normal parent exit is not suppressed | `git_executor::tests::a_helper_body_failure_after_normal_parent_exit_is_not_suppressed` | ported: controlled zero-exit parent and four MiB of `x` on stdin cause a genuine broken pipe. Rust uses Kotlin's two-second budget and starts it when the test observes the complete parent PID. The test requires caller completion and group disappearance in under two seconds from that start, plus parent disappearance. Helper-thread counts have no counterpart. |
| frameworks/git/GitExecutorCompletionTest.kt | a nonzero git helper failure retains drained stderr and completed work | `git_executor::tests::a_nonzero_git_helper_failure_retains_drained_stderr_and_completed_work` | adapted: `hash-object --stdin`, four MiB of stdin and controlled exit 23. Asserts exit -1, exact hash-object diagnostic and drained stderr, empty stdout, caller completion and group disappearance in under two seconds from parent PID readiness, and parent disappearance. Helper-thread counts have no counterpart. |
| frameworks/git/GitExecutorCompletionTest.kt | a genuine helper observation failure keeps the acquired process obligation | not applicable | injects an exception into the JVM completion-observer callback; Rust has no such callback |
| frameworks/git/GitExecutorCompletionTest.kt | modeled confirmation keeps the actual caller lock and path until released | not applicable | forces a dead ProcessHandle to remain pending through a modeled observer; no such observer exists in Rust |
| frameworks/git/GitExecutorCompletionTest.kt | modeled helper-only pending work retains the caller after the parent is gone | not applicable | forces a completed helper thread to remain pending through a modeled observer; Rust has no helper threads or observer |
| frameworks/git/GitExecutorCompletionTest.kt | a final helper completion after the original deadline remains a timeout | `git_executor::tests::a_final_helper_completion_after_the_original_deadline_remains_a_timeout` | adapted: an independently grouped child holds both pipes beyond a one-second deadline after the original group exits; release after 1.2 seconds still yields exact timeout text. Two fixture cases cover immediate and 1.2-second delayed re-exec; the test clock starts only after helper readiness, while production clocks start immediately after spawn. Rust process_group works on both operating systems |
| frameworks/git/GitExecutorCompletionTest.kt | a pending caller interruption at final completion becomes the invocation cause | not applicable | re-expressed in `run_stoppable`, which checks the ship's stop again just before the deadline re-check on the turn that observes completion, so a stop landing as git exits is still `INTERRUPTION`; the window has no deterministic input without the final helper observer callback, which has no counterpart, and a ship fails either way |
| frameworks/git/GitExecutorCompletionTest.kt | an overflow helper signals while the invocation caller owns process observation | `git_executor::tests::an_overflow_helper_signals_while_the_invocation_caller_owns_process_observation` | adapted: both stdout and stderr run `yes overflow` in separate cases with 64 KiB caps, extending Kotlin's stdout-only producer and cap. Each case checks exit -1, the log cap diagnostic, and producer and held-child disappearance. The caller must return and the group must be gone in under two seconds from held-child PID readiness, before the invocation deadline. Kotlin's observer-thread identity assertion has no counterpart. |
| frameworks/git/GitExecutorZombieNativeTest.kt | reparentedZombieCompletesInvocation | `git_executor::tests::reparented_zombie_completes_invocation`, `git_executor::tests::an_orphan_zombie_under_a_non_reaping_parent_completes_invocation` | adapted: ignored PID-1 test checks stdin, direct-parent reaping, two adopted children, first reaped while sibling remains live, exact output and group disappearance. The ordinary Linux test runs a server below a non-reaping subreaper, proves a live orphan blocks completion, then completes while its zombie remains unreaped. Both root and non-root Linux runs are coordinator gates; historical PID-1 mutation evidence is below |
| frameworks/git/GitForegroundSettingsTest.kt | installed Git honors both detach pins over local true values and performs real primary work | `provider_commit_settings::installed_git_honors_both_detach_pins_over_local_true_values_and_performs_real_primary_work` | ported with the same steps and values: a version probe, `init`, local `maintenance.autoDetach` and `gc.autoDetach` `true`, four provider saves, local `maintenance.loose-objects.auto -1`, `maintenance.loose-objects.enabled true` and `maintenance.gc.enabled false`; the effective config holds both local `true` and both command-line `false` values; `maintenance run --auto --quiet` succeeds and its trace2 event log holds `"name":"pack-objects"` and `"child_exit"`; `count-objects -v` shows positive `packs` and `in-pack`. Config, maintenance and counts go through the executor, whose `-c` pins are what the test observes. The JVM fixture is not ported (section "Git history provider: live-index sync, nested, detached and SHA-256 commits") |
| frameworks/git/GitForegroundSettingsTest.kt | forced primary failure delegates fallback to real Git and records automatic pack work | `provider_commit_settings::forced_primary_failure_delegates_fallback_to_real_git_and_records_automatic_pack_work` | ported with the same steps and values: one local `true` line and one command-line `false` line for each detach key, `config --get` answering `false` for both, four packed saves, `repack -ad`, four loose saves, two `pack-objects --revs --no-reuse-object` packs of every 40-hex object id, three unreachable blobs, `gc.auto 1` and `gc.autoPackLimit 1`, then more than one pack and some loose objects. Kotlin spies `GitExecutor.run`; the Rust executor is a concrete process runner, so, as `cli/lifecycle.md` does for the maintenance fallback (`fallback-git.sh`), `run_auto_maintenance` runs over an executor whose git is a stand-in (`tests/fixtures/provider_commit_settings/forced-primary-failure-git.sh` through `GitExecutor::with_options`, the installed git's absolute path written in because the executor clears `PATH`, and installed by the shared child-shell `install_script`, so a parallel fork cannot hold it open for writing and fail its exec with ETXTBSY; on Linux a temporary probe execing freshly installed scripts beside four threads spawning `/bin/true` saw ETXTBSY in 116 of 2000 execs after `fs::write` plus `set_permissions` and in 0 of 2000 after `install_script`, `red-in-process-script-writer-etxtbsy.log`). It records a call only when its arguments directly follow the executor's last pin (`-c core.fsmonitor=`), as Kotlin's matcher compared the whole argument list: it fails `maintenance run --auto --quiet` with exit 17 and `forced primary failure`, and runs `gc --auto` through the installed git with the executor's pins and `GIT_TRACE2_EVENT` at `fallback-trace.json`; each `verify(exactly = 1)` is exactly one recorded call. The stand-in sees only the argument list, so it cannot observe the timeout override, which Kotlin's verify held at its default. The same 30 s wait (25 ms polls, 100 ms stability) then needs fewer packs or loose objects and zero loose objects, and must have settled before the timeout (the JVM fixture's completion observation, "fallback stable pack/object counts"). The JVM fixture is not ported (section "Git history provider: live-index sync, nested, detached and SHA-256 commits"). Seen red: running the fallback only after a successful primary fails it at the `gc --auto` count, 0 (`red-skip-gc-fallback.log`); so does a fallback that adds its own `-c gc.autoDetach=true` before `gc --auto` (`red-gc-fallback-undoes-detach-pin.log`) |
| frameworks/git/GitForegroundSettingsTest.kt | provider save and live-index sync preserve adopted bytes while hook and built-in fsmonitor stay disabled | `provider_commit_settings::provider_save_and_live_index_sync_preserve_adopted_bytes_while_hook_and_built_in_fsmonitor_stay_disabled` | ported with the same steps and values: an adopted seed (porcelain `add` and `commit` with the same identity variables), the same recording hook (`tests/fixtures/provider_commit_settings/recording-fsmonitor-hook.sh`, mode 755, written by the shared child-shell `install_script`: an ETXTBSY exec failure would also leave no receipt) as local `core.fsmonitor` with hook version 2, then a provider save of the new bytes: no receipt, empty `status --porcelain`, the file keeps the new bytes, two commits with HEAD the returned SHA and its blob the new bytes, `write-tree` succeeds. Then local `core.fsmonitor true`: exactly two effective `core.fsmonitor` lines, one local `true` and one command-line whose setting is `core.fsmonitor`, empty status, no receipt and no `.git/fsmonitor--daemon.ipc`. Commits and blobs are read through the oracle; config and `status` go through the executor, since raw git would run the hook or start the built-in daemon. The JVM fixture is not ported (section "Git history provider: live-index sync, nested, detached and SHA-256 commits"). Seen red under the skipped live-index sync (`MM docs/adopted.md`). Rust-only control, which Kotlin lacks: after the save, raw git outside the executor (`HOME` the git-home, where the hook writes) runs `status` over the same local config and requires a receipt beginning `fsmonitor 2 `, so the absent receipt cannot come from a hook that could not run. With the hook written by `fs::write` and no exec bit (a temporary edit, restored byte-exactly), the test without the control stayed green (`green-fsmonitor-hook-not-executable-without-control.log`) and with it failed at the control alone, the other 10 settings tests passing (`red-fsmonitor-hook-not-executable-control.log`) |
| frameworks/git/GitForegroundSettingsNativeTest.kt | real Git provider save preserves bytes and a clean live index with foreground pins | `provider_commit_settings::real_git_provider_save_preserves_bytes_and_a_clean_live_index_with_foreground_pins` | ported as an ordinary test with the same steps and values: a version probe, `init`, local `core.fsmonitor true`, the effective config holding both detach `false` pins and the same two `core.fsmonitor` lines, then `native foreground save\n` written to `docs/native-foreground.md` and saved through the provider built with the constructor (the default identity, the 1780272000 clock, no maintenance). HEAD is the returned SHA and its blob the bytes (oracle), `status --porcelain` through the executor is empty, and the file keeps its bytes. The JVM fixture is not ported (section "Git history provider: live-index sync, nested, detached and SHA-256 commits"). Seen red under the skipped live-index sync |
| frameworks/git/GitObjectBootGateNativeTest.kt | gateCheck() passes over a missing object-mode mirror directory | `provider_reads_hardening::gate_check_passes_over_a_missing_object_mode_mirror_directory` | ported as an ordinary test: a provider built with the constructor (the default identity, the 1780272000 clock, a no-op maintenance hook) in object mode over `<temp>/mirror`, which does not exist, and the executor over that path; `gate_check` passes. Seen red with the version probe given `-C <work tree>`: the gate refused as a missing binary (`fatal: cannot change to '<mirror>'`, `red-version-probe-with-work-tree.log`). The executor half is also pinned by `version_probe_omits_the_work_tree_and_keeps_all_config_pins`; the suite's other test is in the section "Git history provider: read hardening, the object-mode gate and the old-git refusal" |

The executor returns `GitResult` for spawn, timeout, output-cap and pipe IO failures; no new thrown-error channel crosses
the capability boundary. The future history adapter still classifies nonzero results in its command-error helpers.
ProcessHandle retention, observer/listener interfaces, and helper-thread factories are omitted by the
process-group design. Linux stat parsing remains necessary: kill(-pgid, 0) also succeeds for unreaped zombies under
a non-reaping parent outside our ancestry. The Linux scan excludes single-thread state Z (a Z leader with live threads
still retains the group), tolerates disappearing stat files, and returns
typed IO or InvalidData errors for other read failures or malformed entries, subject to the released-record rule and [permission handling](#process-group-scan-permissions).
A Linux stat record with process group `-1` and zero threads is reread once immediately. Gone or empty records are
skipped, valid records use the normal group and liveness checks, and a second released record keeps the scan pending.
Either marker alone is invalid. Malformed records and read failures outside the disappearance and [permission](#process-group-scan-permissions) cases remain errors on
both reads. Kotlin's `parseLinuxProcessStat` returns null for zero threads, and `decideLinuxProcessObservation` keeps a
retained live handle pending when its stat is null. Rust-only tests cover this handling in
`git_executor::tests::proc_scan_keeps_released_x_pending`,
`git_executor::tests::proc_scan_keeps_released_z_pending`,
`git_executor::tests::proc_scan_keeps_released_r_pending`,
`git_executor::tests::proc_scan_rejects_either_release_marker_alone`,
`git_executor::tests::proc_scan_released_reread_gone_completes`,
`git_executor::tests::proc_scan_released_reread_live_member_keeps_scan_live`,
`git_executor::tests::proc_scan_released_reread_zombie_leader_completes`,
`git_executor::tests::proc_scan_released_reread_still_released_keeps_scan_pending`,
`git_executor::tests::proc_scan_released_reread_malformed_is_an_error`, and
`git_executor::tests::proc_scan_later_valid_reread_preserves_pending`.
Group-scoped waitpgid still reaps adopted children;
a child not yet reapable keeps completion pending even if a later stat scan finds only zombies. macOS has no procfs;
its EPERM probe remains pending until launchd or the adopting parent reaps the zombies and the probe becomes ESRCH.
Nonblocking pipe reads/writes and poll replace helper threads while preserving separate output caps
and completion obligations. The first abnormal cause remains sticky throughout cleanup. The process-wide registry owns
live groups for early-exit kills; completed groups are removed before their IDs can be signalled by that registry again.
Emergency kills repeat every 25 ms until no live groups remain or the existing 30-second default budget expires,
releasing the registry lock between retries so invocation owners can reap and retire groups. The registry test re-executes
in isolation and checks 32 fork-loop invocations rather than avoiding the fork window before publishing readiness.
Completion-pending diagnostics use `processes=group#N` instead of Kotlin's `parent#N,descendant#M`
because the port kills a process group (plan section 3.7). Pending helper names retain Kotlin's comma-separated
rendering, with `none` only for an empty list. Non-EINTR child-wait failures become helper failures and proceed
through group termination and reaping rather than retrying an unrecoverable wait.

Rust-only controls additionally cover probe-without-work-tree, saturating maximum and nonpositive timeouts, explicit
environment overrides, nonzero exit/output retention, sticky first causes, a failed stdin write with captured stderr,
inclusive and nonpositive output caps, and an isolated re-execution that exercises emergency group kills and registry retirement.
Linux test setup makes the harness a child subreaper because Cargo itself can be container PID 1 without reaping
orphaned fixture children. Production still uses group-scoped waitpgid; the separately assigned PID-1 test is not replaced.
SHA fixtures include a JVM-server regeneration program. This worktree has no compiled JVM server artifact, so that
program has not been run here; the seven original cases retain their Kotlin assertions and the additional cases follow
the already-ported JVM text helpers. Validation replayed parseSha's body (UTF-8 decode, `lineSequence`, `trim`,
`SHA_LINE.matches`) on kotlin-stdlib 2.4.20 over the fixture: all 14 rows matched. The compiled server class itself was
not run. Bare executable names resolve once per invocation against the server's PATH before clearing the child
environment; names containing a slash bypass lookup. Spawn errors retain ProcessBuilder's `Cannot run program`
prefix and quoted program, followed by Rust's OS error text. Linux and PID-1 execution remain coordinator gates.

Rust-only regression controls cover a fake Git first on a supplied PATH, slash-name bypass, skipped
non-executable files and directories, missing names, pending helper rendering, structured log error fields,
and terminal non-EINTR versus retryable EINTR child-wait decisions. The real hung-Git test also checks the
completion-pending helper list, and the missing-binary test checks the quoted program and OS error text.

Validation mutation: changed group SIGKILL to direct-child SIGKILL. The pipe-holding-child test failed with
`pipe-holding child survived the invocation timeout: Timeout` after 8.04 seconds, then its cleanup killed the fixture's
group. Restored group SIGKILL by editing. Earlier macOS validation emitted a DARWIN_USER_TEMP_DIR lookup warning inside
the sandbox and required an outside-sandbox run for the unchanged empty-stderr assertion. The current cleanup gate passed
inside the sandbox; Xcode SDK discovery warnings were nonfatal.

Recorded deviation: with no PATH variable at all, the JDK's default search path is `:/bin:/usr/bin` (the current
directory first); the port searches `/bin:/usr/bin` only. A server started without any PATH is the only input that
reaches it, and the port does not search the working directory for an executable.

Completion-test triage covers all 27 instances (26 declarations, with PID-publication tested twice): twelve behavior or stat
rows ported or adapted, fifteen observer, ProcessHandle, helper-factory or interruption rows not applicable. No assigned
completion test remains deferred. The native zombie row is implemented and deliberately ignored outside the Linux PID-1
gate. The Rust topology checks real adoption and reaping instead of reproducing JVM/native runtime-property checks or
ProcessHandle observer recording. Its exact test path is `git_executor::tests::reparented_zombie_completes_invocation`.

Shell fixtures are loaded from data files, and the fake-Git directory/permission helper uses tempfile ownership.
Both test directory helpers use the system temporary directory, independent of Cargo's target location and source-directory
write permission, and clean up on unwind. Local verification points TMPDIR inside the worktree to contain temporary writes.
The old target-relative paths and the no-op CONTENT.lines().count() assertion were already absent at task start.
PID publication requires a complete newline-terminated positive integer. Cleanup releases fixture barriers and kills only the recorded
owned group, uses bounded waits, and never panics in Drop. Earlier production corrections, with no public API changes: `reap_group`
treats EPERM from the group probe as still pending instead of a helper failure (macOS reports EPERM while a group's only
members are zombies awaiting reaping by launchd; a probe gave EPERM for a zombie-only group and ESRCH once reaped; the
caller keeps waiting until the group is empty, as the JVM server waited on each retained handle), and the run loop warns
"process termination was unavailable" once per invocation rather than on every poll. Barrier-ordered first causes cover
all three Rust abnormal causes; the two-stream overflow test checks group death and sticky diagnostics.

Validation red step (Docker gate image, test binary as PID 1): removing the `waitpgid` loop from `reap_group` made
`reparented_zombie_completes_invocation` fail with `timed out waiting for adopted zombie reaping`; restored by editing,
rebuilt, and the PID-1 run passed again. macOS mutation: dropping `group_empty` from the loop's completion condition made
`controlled_fake_git_retains_a_child_that_forks_after_parent_exit` fail with `invocation completed while owned work was
still pending`; restored by editing.

Cleanup regression evidence on macOS: retaining Z members in the new portable proc scan failed
`proc_stat_records_and_zombie_only_groups` with `a zombie-only group is complete`; excluding Z passed all 12 stat cases
and group/IO checks. Adding a Z-leader/two-thread fixture then failed with
`a zombie leader can still have live threads`; preserving the single-thread guard passed the expanded 15-case fixture.
With one-shot boot kills, the 32-case fork-loop registry test failed with
`owned invocation did not complete within eight seconds: Timeout`; repeated boot kills passed the same test.
Historical validation: a temporary 600 ms fixture startup delay made the deadline readiness assertion fail. After the correction, that version printed
`skipped: fixture readiness missed the 500 ms deadline control window under load` and returned. The delay was removed. The current test fails with a diagnostic if it misses the held-child observation window.
A 1.2-second delayed re-exec made the old escaped-helper test fail with `timed out waiting for escaped.pid`;
both permanent startup-delay cases passed when the test clock waited for helper readiness.
The real Linux orphan topology and its disabled-rule red run remain coordinator checks, not local execution evidence.
That test also asserts that the old signal-only group probe still succeeds for the unreaped zombie while the proc-based
probe reports no live members, directly recording why the old completion predicate stays pending.

## Native root guard

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitNativeRootGuardTest.kt | a plain repo rooted exactly at the declared path PASSES all four checks | `native_root_guard::tests::a_plain_repo_rooted_exactly_at_the_declared_path_passes_all_four_checks` | ported against a real Git repository seeded with one commit |
| frameworks/git/GitNativeRootGuardTest.kt | a LINKED WORKTREE is refused, and the message names the failed check | `native_root_guard::tests::a_linked_worktree_is_refused_and_the_message_names_the_failed_check` | ported with real `git worktree add` and a check 1 refusal |
| frameworks/git/GitNativeRootGuardTest.kt | a root NESTED inside somebody else's checkout is refused - git would walk up and find the ancestor | `native_root_guard::tests::a_root_nested_inside_somebody_elses_checkout_is_refused_git_would_walk_up_and_find_the_ancestor` | ported with a nested directory in a real checkout and a check 1 refusal |
| frameworks/git/GitNativeRootGuardTest.kt | a SYMLINKED root path PASSES - toRealPath on both sides, or every macOS deployment false-fails | `native_root_guard::tests::a_symlinked_root_path_passes_to_real_path_on_both_sides_or_every_macos_deployment_false_fails` | ported with a symbolic link to a real repository, accepted through canonical path equality |
| frameworks/git/GitNativeRootGuardTest.kt | the executor's cleared environment means a poisoned parent GIT_DIR cannot steer the guard | `native_root_guard::tests::the_executors_cleared_environment_means_a_poisoned_parent_git_dir_cannot_steer_the_guard` | adapted, stronger: the parent re-executes this exact test with `GIT_DIR` and `GIT_WORK_TREE` pointing at a real decoy repository and requires successful exit and `1 passed`. The child requires exact canonical top-level equality with the declared root and guard acceptance. Kotlin leaves the environment unmodified and also accepts a top-level answer ending in `plain`. |

Rust-only controls exercise a symlinked `.git` that real Git can open, ordered refusal and verbatim stderr or exit
fallback through the executor, foreign and unresolvable top-level paths, a submodule result, and canonical common
directory paths including bare CR separation, a short response and unresolved paths on either side of the comparison.
Real Git exercises the early linked-worktree refusal. Scripted `rev-parse` output through the executor exercises the
later refusals for a submodule or a shared common directory.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/cli/RootCommandNativeHistoryTest.kt | (a) a plain readable directory that is not a repo at all is refused | `root_command_native_history::a_a_plain_readable_directory_that_is_not_a_repo_at_all_is_refused` | `root add --history native` exits 1 for a real plain directory, leaving no managed roots file or `.tmp` sibling. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | (b) a LINKED WORKTREE is refused - Plainbase must never commit into somebody else's checkout | `root_command_native_history::b_a_linked_worktree_is_refused_plainbase_must_never_commit_into_somebody_elses_checkout` | `root add --history native` exits 1 for a real linked worktree, leaving no managed roots file or `.tmp` sibling. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | (c) a SUBMODULE is refused | `root_command_native_history::c_a_submodule_is_refused` | `root add --history native` exits 1 for a real submodule, leaving no managed roots file or `.tmp` sibling. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | (d) a directory NESTED inside a surrounding checkout is refused - the case that would commit into the operator's real repo | `root_command_native_history::d_a_directory_nested_inside_a_surrounding_checkout_is_refused_the_case_that_would_commit_into_the_operators_real_repo` | `root add --history native` exits 1 for `docs` inside a real checkout, leaving no managed roots file or `.tmp` sibling. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | the CONTROL - a real standalone repo is ACCEPTED | `root_command_native_history::the_control_a_real_standalone_repo_is_accepted` | `root add --history native` exits 0 for the standalone repository, writes the managed roots file, and reloads with exactly one extra in native history mode. |

## Process-group scan permissions

The executor's stat read-error rule above has a permission exception on both reads. If procfs denies access to a
stat record, the Linux scan uses `getpgid` because `hidepid` can obscure process state while leaving group membership
visible. The scan skips other groups, including group 0, which Linux can report for kernel threads or when the group leader is outside the caller's PID namespace. It also skips PIDs whose lookup returns `ESRCH`.
A PID in the owned group keeps the scan pending because its state is unknown. Other lookup failures propagate. The six cases are
`git_executor::tests::proc_scan_permission_denied_for_other_group_completes`,
`git_executor::tests::proc_scan_permission_denied_for_own_group_stays_pending`,
`git_executor::tests::proc_scan_permission_denied_for_exited_pid_completes`,
`git_executor::tests::proc_scan_permission_denied_propagates_group_lookup_error`,
`git_executor::tests::proc_scan_permission_denied_for_group_zero_completes`, and
`git_executor::tests::proc_scan_permission_denied_for_later_other_group_preserves_pending`.

## Git plumbing, repo locks and adapter errors

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/NameStatusParserTest.kt | a well-formed -z stream parses to (status, path) records - a rename is D old + A new under --no-renames | `git_cli_history_provider::tests::a_well_formed_z_stream_parses_to_status_path_records_a_rename_is_d_old_a_new_under_no_renames` | ported, same six tokens and the same three (status, path value) pairs in order |
| frameworks/git/NameStatusParserTest.kt | an empty stream is zero records, never null - a clean no-change diff | `git_cli_history_provider::tests::an_empty_stream_is_zero_records_never_null_a_clean_no_change_diff` | ported, empty input answers an empty list, not `None` |
| frameworks/git/NameStatusParserTest.kt | a truncated final record (no trailing NUL) fails CLOSED to null | `git_cli_history_provider::tests::a_truncated_final_record_no_trailing_nul_fails_closed_to_null` | ported, same `D`, NUL, `notes/rollback.md` bytes with no trailing NUL |
| frameworks/git/NameStatusParserTest.kt | an odd-arity stream (a status with no path) fails CLOSED to null | `git_cli_history_provider::tests::an_odd_arity_stream_a_status_with_no_path_fails_closed_to_null` | ported, same three NUL-terminated tokens |
| frameworks/git/NameStatusParserTest.kt | an empty status token fails CLOSED to null | `git_cli_history_provider::tests::an_empty_status_token_fails_closed_to_null` | ported, same empty status before `notes/rollback.md` |
| frameworks/git/NameStatusParserTest.kt | an unconvertible path (empty / absolute / traversal) fails CLOSED to null | `git_cli_history_provider::tests::an_unconvertible_path_empty_absolute_traversal_fails_closed_to_null` | ported, same three paths: empty, `/etc/passwd`, `../escape.md` |
| frameworks/git/NameStatusParserTest.kt | a path whose bytes are not UTF-8 fails CLOSED to null - never the lossy U+FFFD substitute | `git_cli_history_provider::tests::a_path_whose_bytes_are_not_utf_8_fails_closed_to_null_never_the_lossy_u_fffd_substitute` | ported, same `D`, NUL, `notes/`, 0xFF, `.md`, NUL bytes |
| frameworks/git/NameStatusParserTest.kt | an NFD-encoded path normalizes to its NFC TreePath - the same form the walk's per-segment construction makes | `git_cli_history_provider::tests::an_nfd_encoded_path_normalizes_to_its_nfc_tree_path_the_same_form_the_walks_per_segment_construction_makes` | ported, `café/résumé.md` in NFD written with combining U+0301 escapes where Kotlin calls `Normalizer`; also asserts the NFD and NFC inputs differ, then the single record's path equals `TreePath::require` of the NFC form |

Rust-only tests:

- `git_plumbing::tests::identity_env_pins_author_and_committer_at_one_floored_epoch_second_in_utc` pins the six
  identity variables in order and one `@<epoch seconds> +0000` date for author and committer, from a fractional
  second at a +05:30 offset and from one nanosecond before 1970 (`@-1 +0000`, floored as Kotlin's `epochSeconds`).
- `git_cli_history_provider::tests::adapter_errors_keep_their_messages_and_reach_the_port_as_command_or_other` pins
  `git <step> failed (exit N): <stderr>`, the `<no stderr>` placeholder under Kotlin's `isBlank` (U+001C included),
  and the port mapping: command and unknown-revision failures become `HistoryError::Command` with the adapter error
  as the downcastable source; unavailable and output-not-understood become `HistoryError::Other`.
- `git_repo_locks::tests::clones_share_both_locks_and_a_panicking_holder_does_not_poison_them` checks that clones
  share both locks and that the lock methods recover a lock poisoned by a panicking holder.

Validation mutation: keeping a non-empty final token as a field instead of failing the parse made
`a_truncated_final_record_no_trailing_nul_fails_closed_to_null` fail with one parsed record; the other seven
parser tests and the adapter-error test passed. Deleting only the final-token check leaves that test green, because
the odd-arity check still refuses `D`.

Kotlin throws where the Rust plumbing returns `GitError`; the callers that port these paths handle it where Kotlin
catches it:

- A failed plumbing step is `GitError::Command`; a step that printed no SHA (Kotlin's `error(...)`) is
  `GitError::OutputNotUnderstood`. Through `From<GitError> for HistoryError` they reach the port as
  `HistoryError::Command` and `HistoryError::Other`.
- The per-save commit (GitCliHistoryProvider.kt:113-198) propagates them out of `commit`; WritePipeline's commit hook
  contains them as `WrittenButUnindexed` with the message (WritePipeline.kt:234-269 create, :497-516 save), and boot
  reconciliation logs per page and leaves the page dirty (:391-397).
- Discussion commit preparation (`prepareDiscussionCommit`, GitCliHistoryProvider.kt:273-309) is caught at :214-218
  and answers `NotCommitted`; `update_ref` returns its `GitResult`, which the caller reconciles (:232-243).
- The bundle DR's boot reconcile (`reconcileCommit`, GitBundleDr.kt:251-295) propagates them through
  `reconcileBootCommit` to Application.kt:694-698, which logs `serve object hydrate or bundle restore failed` and
  refuses `serve: <message>`; `GitBundleDr::reconcile_boot_commit` returns them as `GitBundleDrError::Git`.
- `GitError::UnknownRevision` is the diff route's 404 (HistoryRoutes.kt:83), found on the source chain;
  `GitError::Unavailable` is the startup gate refusal, which Application turns into a refused root gate verdict.

## Git test oracle

`tests/support/git_oracle.rs` replaces the JGit oracle reads of `GitTestHarness.kt` and the `changedPaths` helper of
`DiscussionWriterGitTest.kt` with raw `git` plumbing, run outside the executor with no ambient config, locale or
replace refs. `tests/support/git_repo.rs` ports the harness's temp repository, git-home, fixed clock, test identity and
DATA_DIR trio. No Kotlin test exercises them directly. Rust-only tests in `tests/git_oracle.rs` validate both against
a raw-git fast-import fixture whose expected ids come from fast-import's own exported marks, plus a gitlink commit
built with raw plumbing and an annotated tag made with raw `git tag`:
`head_commits_read_ids_parents_trees_identities_times_and_messages`,
`head_commits_follow_the_chain_when_timestamps_tie_or_go_backwards`,
`an_unborn_head_has_no_commits_and_resolves_to_nothing`,
`refs_list_every_branch_and_tag_and_a_detached_head_names_no_ref`,
`tree_paths_list_every_blob_in_git_tree_order`,
`changed_paths_compare_against_the_only_parent_and_sort_by_utf16`,
`blob_bytes_read_the_exact_committed_bytes`,
`blob_bytes_skip_a_gitlink_that_tree_paths_lists`,
`commit_peels_an_annotated_tag_to_its_commit`,
`blob_bytes_come_from_the_commit_in_a_dirty_worktree`,
`replace_refs_do_not_change_what_the_oracle_reads`,
`a_sha256_repository_reads_64_hex_ids`,
`a_root_without_git_never_reads_an_ancestor_repository`,
`git_repo_gives_an_empty_tree_and_a_separate_home_both_removed_on_drop`,
`data_dir_harness_names_the_trio_under_one_temp_directory`, and
`fixed_clock_and_test_identity_carry_the_harness_defaults`.

## Git history provider: per-save commit

`GitCliHistoryProvider::new` with `with_repo_path`, `with_maintenance`, `with_repo_write_lock` and `with_claimed_repo`,
and the inherent `commit` and `prepare`. `tests/support/provider.rs` ports `providerOver` as `ProviderOver` (Kotlin's
named defaults as fields, `maintenance: None` keeping the real `run_auto_maintenance`) and `provider_over`. The tests
are in `tests/provider_commit.rs`; commits, trees and blobs are read through the raw-git oracle.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitByteFidelityTest.kt | CRLF survives to the committed blob | `provider_commit::crlf_survives_to_the_committed_blob` | ported, same `*.md text eol=lf working-tree-encoding=UTF-16` attributes and CRLF bytes; the HEAD blob of `page.md` equals them |
| frameworks/git/GitByteFidelityTest.kt | a hostile clean filter does not alter the committed blob | `provider_commit::a_hostile_clean_filter_does_not_alter_the_committed_blob` | ported faithfully, same `config filter.evil.clean "tr a-z A-Z"` call, `*.md filter=evil` attribute, bytes and blob assertion, but like the Kotlin test it cannot fail for its title: the config call runs before the provider creates the repository, so git refuses it, the attribute names a filter with no driver, and gitattributes(5) makes a missing driver "a no-op passthru". It stayed green when staging was made to honour filters (mutation below). The live witness is the Rust-only `a_clean_filter_defined_in_the_repository_does_not_alter_the_committed_blob` (row at the end of this section). Rust also asserts the refusal and passes `GIT_CEILING_DIRECTORIES` (the temp root's parent) on that call, so a `TMPDIR` inside a repository cannot let git climb to it and write to its config: a run with `TMPDIR` inside a throwaway repository and no ceiling failed the refusal assertion, so git found that repository (`red-hostile-filter-no-ceiling.log`), and with the ceiling all 13 tests then present passed (`green-hostile-filter-ceiling-tmpdir-in-repo.log`); the log headers do not record `TMPDIR` |
| frameworks/git/GitByteFidelityTest.kt | an LFS pattern does not alter the committed blob | `provider_commit::an_lfs_pattern_does_not_alter_the_committed_blob` | ported, same LFS attribute line and bytes |
| frameworks/git/GitByteFidelityTest.kt | working-tree-encoding=UTF-16 does not alter the committed blob | `provider_commit::working_tree_encoding_utf_16_does_not_alter_the_committed_blob` | ported, same attribute and UTF-8 bytes |
| frameworks/git/GitByteFidelityTest.kt | the committed blob is the hook bytes when disk bytes differ (poison) | `provider_commit::the_committed_blob_is_the_hook_bytes_when_disk_bytes_differ_poison` | ported, same poison bytes on disk and different hook bytes; the committed blob is the hook bytes |
| frameworks/git/GitCliHistoryProviderTest.kt | commit records configured author and committer (JGit oracle) | `provider_commit::commit_records_configured_author_and_committer_jgit_oracle` | ported, same identities and bytes; one HEAD commit whose id is the returned SHA, author and committer names and emails compared as stored bytes |
| frameworks/git/GitCliHistoryProviderTest.kt | first commit in a fresh unborn repo commits exactly one file (no 'index file smaller than expected') | `provider_commit::first_commit_in_a_fresh_unborn_repo_commits_exactly_one_file_no_index_file_smaller_than_expected` | ported, one commit whose tree is exactly `docs/page.md` and which has no parent |
| frameworks/git/GitCliHistoryProviderTest.kt | N consecutive saves produce N commits | `provider_commit::n_consecutive_saves_produce_n_commits` | ported, five saves `version 0` to `version 4`; five commits and the newest tree is exactly `docs/page.md` |
| frameworks/git/GitCliHistoryProviderTest.kt | a re-commit of unchanged bytes is a no-op (idempotent recovery) | `provider_commit::a_re_commit_of_unchanged_bytes_is_a_no_op_idempotent_recovery` | ported, same bytes twice; the same SHA and one commit |
| frameworks/git/GitCliHistoryProviderTest.kt | commit succeeds despite a failing pre-commit hook | `provider_commit::commit_succeeds_despite_a_failing_pre_commit_hook` | ported, the same `exit 1` hook (fixture `tests/fixtures/provider_commit/pre-commit.sh`) installed executable by the shared child-shell `install_script` after the seed commit; two commits |
| frameworks/git/GitCliHistoryProviderTest.kt | the returned Commit.sha is commit-tree's own SHA, never a post-update-ref rev-parse HEAD (F7) | `provider_commit::the_returned_commit_sha_is_commit_trees_own_sha_never_a_post_update_ref_rev_parse_head_f7` | ported, built with the constructor as Kotlin does, with the same per-dispatch external `add` and `commit` and identity variables. Kotlin's in-hook `shouldBe true` escapes as a JVM `Error`; the provider logs and drops a failing hook, so the hook counts its successful external commits and the test requires 2. HEAD differs from the returned SHA, which is reachable from HEAD |
| frameworks/git/GitCliHistoryProviderTest.kt | commit stages the raw on-disk path from the resolver, not the NFC TreePath.value (r6b) | `provider_commit::commit_stages_the_raw_on_disk_path_from_the_resolver_not_the_nfc_tree_path_value_r6b` | ported, same NFC path, raw resolver string, bytes and four assertions (tree entry, `log -- <raw>`, live index, message). The log and `ls-files` reads use raw git outside the executor where Kotlin used the executor, since the oracle reads neither |

Rust-only test: `provider_commit::a_failing_resolver_makes_commit_return_other_with_nothing_staged_and_the_temp_index_deleted`
commits one page through a resolver, then saves a page the resolver refuses with "object history callbacks are not
armed": `HistoryError::Other` with exactly that text, HEAD still the first commit with only `docs/page.md`, the live
index listing only `docs/page.md`, and no `idx-*` entry left in git-home. The resolver runs after the repository is
ensured and before HEAD is read or a temp index is named, as in Kotlin.

Kotlin throws where `commit` and `prepare` return `HistoryError`; the callers that port these paths handle it where
Kotlin catches it:

- `commit`: a resolver failure is `Other`; failed git steps are `Command` (`git <step> failed (exit N): ...`), among them
  the no-op race (`git no-op race failed (exit -1): HEAD advanced from <old> to <new, or null> during the save; not a
  clean no-op`), the claimed-repo refusal (`git history = native failed (exit 1): no git repository at <root>. ...`)
  and `git init failed`; creating git-home is `Io`; a `show -s` record it cannot read is `Other`. WritePipeline's
  commit hook contains them as `WrittenButUnindexed` (WritePipeline.kt:234-269 create, :497-516 save) and boot
  reconciliation logs per page and leaves the page dirty (:391-397).
- `prepare`: Application startup refuses to serve with the message.
- The maintenance hook's `Err` or panic is contained in `commit`: WARN `auto-maintenance failed; the save still
  committed (non-fatal)` with the error chain or panic text as its `error` field, and the commit is returned. Kotlin's
  rethrow of a JVM `Error` from the hook is not ported: a panic takes the `Exception` path.

Differences: a commit time outside years -9999 to 9999 is clamped to -9999-01-01T00:00:00Z or 9999-12-31T23:59:59Z
(owner ruling R4-B5, 2026-11-25) where Kotlin's `Instant` held it; only an external commit can carry one, reached here
through the no-op path's read of the existing HEAD. An unreadable `show -s` record says so in plain
words instead of the JVM's `NumberFormatException` or index-out-of-bounds text. A git-home path that is not UTF-8
cannot name a temp index in the executor's text environment and is `Other`, not `Io`, so no root-loss re-probe runs
(Kotlin cannot reach it; production git-home comes from the text DATA_DIR). A failed `git init` reads
`git init failed (exit N): ...`; Kotlin printed `git git init failed`, because its step already said `git` before the
`git <step> failed` template added another, a JVM output defect the port does not emulate. The constants and fields of the same Kotlin ranges whose first reader is a read
path (the object-mode flag, the object-format cache, the log format and first-parent flags, the blob modes and object
formats, the version floor and banner pattern, the field count, the batch budget, the SHA token and the unborn and
unknown-revision patterns) and the trait's `enabled` land with the read path and the trait implementation.

Mutation: staging `path.value()` instead of the resolver's path made
`commit_stages_the_raw_on_disk_path_from_the_resolver_not_the_nfc_tree_path_value_r6b` fail (tree `["notes/page.md"]`
instead of `["notes/raw-on-disk-name.md"]`); the other 12 provider tests then present, the 16 oracle tests and the 83
crate tests passed. Restored by editing to the exact bytes.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | | `provider_commit::a_clean_filter_defined_in_the_repository_does_not_alter_the_committed_blob` | the live witness for the hostile-filter row: `prepare` creates the repository, `config filter.evil.clean "tr a-z A-Z"` then succeeds inside it (asserted), `*.md filter=evil` binds it, and the committed blob of the lowercase bytes is byte-identical to them, with Kotlin's bytes and blob assertion |

Mutation for this test (a temporary edit of `git_plumbing.rs`, restored byte-exactly): staging with `hash-object --path
<repo path> -w --stdin` instead of `--no-filters` (dropping `--no-filters` alone changes nothing, because `--stdin`
without `--path` implies it) made three tests fail (`red-stage-honours-filters.log`):
`a_clean_filter_defined_in_the_repository_does_not_alter_the_committed_blob` (the blob was `LOWERCASE CONTENT\n`), and
`crlf_survives_to_the_committed_blob` and `working_tree_encoding_utf_16_does_not_alter_the_committed_blob` (hash-object
refused `BOM is required in 'page.md' if encoded as UTF-16`). `a_hostile_clean_filter_does_not_alter_the_committed_blob`,
the LFS case (no `lfs` driver either) and the poison case stayed green, as did the other provider, oracle and crate
tests.

## Git history provider: auto-maintenance

The provider's maintenance dispatch after a landed commit and `run_auto_maintenance`, in `tests/provider_maintenance.rs`
over `ProviderOver`; commits are read through the raw-git oracle. Its two shell stand-ins are under
`tests/fixtures/provider_maintenance/` and are written by a child shell (`install_script` in `tests/support/git_repo.rs`),
so a sibling test forking git cannot hold a writable descriptor on a script about to run (ETXTBSY).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitMaintenanceTest.kt | the maintenance dispatcher fires once per successful commit | `provider_maintenance::the_maintenance_dispatcher_fires_once_per_successful_commit` | ported, four commits `v0` to `v3` of `page.md` through a counting hook; exactly 4 dispatches |
| frameworks/git/GitMaintenanceTest.kt | a no-op idempotent commit still returns and does not over-fire maintenance | `provider_maintenance::a_no_op_idempotent_commit_still_returns_and_does_not_over_fire_maintenance` | ported, the same `same` bytes committed twice, both calls return; exactly 1 dispatch. Seen red (below) |
| frameworks/git/GitMaintenanceTest.kt | a maintenance dispatcher that throws does not fail the save (non-fatal) | `provider_maintenance::a_maintenance_dispatcher_that_throws_does_not_fail_the_save_non_fatal` | ported, the hook returns `Err("maintenance boom")` where Kotlin's `error(...)` throws an `Exception`, the arm the provider logs and drops; the commit returns and the single HEAD commit is the returned SHA. The WARN is not asserted, as in Kotlin |
| frameworks/git/GitMaintenanceTest.kt | the default dispatcher runs git maintenance after every commit without disturbing history | `provider_maintenance::the_default_dispatcher_runs_git_maintenance_after_every_commit_without_disturbing_history` | ported, `maintenance: None` keeps the real `run_auto_maintenance`; six commits `version 0` to `version 5`, six HEAD commits, and `fsck` through the executor succeeds |
| frameworks/git/GitMaintenanceTest.kt | an explicit gc through the off-monitor dispatcher bounds loose-object growth (F3 outcome) | `provider_maintenance::an_explicit_gc_through_the_off_monitor_dispatcher_bounds_loose_object_growth_f3_outcome` | ported, the hook runs `gc --quiet` through the executor and ignores its result, as Kotlin does; eight commits, at least one `*.pack` file in `.git/objects/pack` and eight HEAD commits |
| frameworks/git/GitMaintenanceTest.kt | auto-maintenance falls back to gc --auto when git maintenance is unavailable (P2-C) | `provider_maintenance::auto_maintenance_falls_back_to_gc_auto_when_git_maintenance_is_unavailable_p2_c` | adapted: Kotlin spies `GitExecutor.run` to answer `maintenance` with exit 1 and `git: 'maintenance' is not a git command`, then verifies a `gc --auto` call. The Rust executor runs a real process, so `GitExecutor::with_options` names a stand-in (`no-maintenance-git.sh`) that records each subcommand with its arguments, answers `maintenance` with that exit and stderr, and hands every other call to the real git, whose absolute path the test resolves because the executor clears PATH. `init` runs through it, as Kotlin's real init did, then `run_auto_maintenance`. The recorded calls are exactly `init`, `maintenance run --auto --quiet`, `gc --auto`, stronger than Kotlin's at-least-once verify. The executor's home is the harness git-home rather than Kotlin's `<root>/.home`, which the test never reads |
| frameworks/git/GitCliHistoryProviderTest.kt | auto-maintenance never runs an ext:: remote even with a hostile prefetch config (-c protocol.ext.allow=never) | `provider_maintenance::auto_maintenance_never_runs_an_ext_remote_even_with_a_hostile_prefetch_config_c_protocol_ext_allow_never` | ported faithfully: `docs/page.md` committed through the default dispatcher, the same three config calls (`maintenance.prefetch true`, `remote add evil "ext::<helper> %S"`, `remote.evil.fetch`), `run_auto_maintenance`, no sentinel, `fsck` succeeds. Like the Kotlin test it cannot fail for its title. `maintenance.prefetch` is not a key git reads (`git help -c` on 2.54.0 lists `maintenance.<task>.enabled`), and on git 2.54.0, with `maintenance.prefetch.enabled=true` and ext allowed, raw `maintenance run --auto` skipped the prefetch task and left no sentinel (`probe-prefetch-auto.log`, `probe-prefetch-auto-ls.log`) while `maintenance run --task=prefetch` ran the helper and wrote it (`probe-prefetch-task.log`, `probe-prefetch-task-ls.log`). With `protocol.ext.allow=never` removed from the executor's pinned config, all 7 tests in the file stayed green (`red-probe-ext-pin-dropped.log`). The pin's argv is checked by `git_executor::tests::the_assembled_argv_pins_the_c_config_the_args`, and its effect by the live witness `provider_maintenance::the_pinned_config_refuses_an_ext_remote_that_the_repository_config_allows` (row at the end of this section). The helper writes its sentinel with a shell builtin, and a Rust-only control after Kotlin's assertions runs raw git with `-c protocol.ext.allow=always ls-remote evil` and requires the sentinel, so its absence means the helper never ran rather than that it could not write |

Mutation (a temporary edit of `git_cli_history_provider.rs`, restored byte-exactly): dispatching maintenance on the
no-op path, after the live-index repair and before the early return, made
`a_no_op_idempotent_commit_still_returns_and_does_not_over_fire_maintenance` alone fail (2 dispatches, expected 1;
`red-noop-dispatch.log`). The other 6 tests then in this file, the 14 provider commit tests, the 16 oracle tests and the 83
crate tests (1 ignored) passed: the provider commit tests run the no-op through the harness's no-op hook.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | | `provider_maintenance::a_maintenance_dispatcher_that_panics_does_not_fail_the_save` | the panic arm of the maintenance containment: a hook that panics with "maintenance panicked"; the commit returns and the single HEAD commit is the returned SHA. Seen red: with `catch_unwind` removed from `dispatch_maintenance` (a temporary edit, restored byte-exactly), this test alone failed, the hook's panic escaping `commit`; the other 8 tests in this file, the 14 provider commit tests, the 16 oracle tests and the 83 crate tests (1 ignored) passed (`red-no-catch-unwind.log`) |
| none (Rust-only) | | `provider_maintenance::the_pinned_config_refuses_an_ext_remote_that_the_repository_config_allows` | the live witness for the executor's `-c protocol.ext.allow=never`, which the hostile-remote row above cannot be. git refuses `ext::` by default, so the repository, initialized through the production executor, also sets `protocol.ext.allow always` in its own config, as an attacker-controlled checkout could, and adds `evil` as the `ext::` helper remote. `ls-remote evil` through the executor fails with `transport 'ext' not allowed` and the helper's sentinel is absent. Seen red: with `protocol.ext.allow=never` dropped from `PINNED_CONFIG` (a temporary edit, restored byte-exactly), this test failed at the refusal-text assertion with git's `Could not read from remote repository`, so the helper ran, and `git_executor::tests::the_assembled_argv_pins_the_c_config_the_args` failed on the argv golden; every other test passed (`red-ext-pin-dropped-live-witness.log`) |

## Git history provider: commit isolation

`tests/provider_isolation.rs` ports GitCommitIsolationTest over `provider_over` and the raw-git oracle. Kotlin opened
each race window with a MockK spy over `GitExecutor.run` that acted out of band on the first call of one subcommand,
before the original call (`commit-tree`, `read-tree`) or after it (`update-ref`, `write-tree`). `GitExecutor` is a
concrete type the provider owns, so the Rust tests build the provider's executor with `GitExecutor::with_options`
naming a stand-in binary (fixture `tests/fixtures/provider_isolation/pausing-git.sh`, installed through a child shell so
no parallel fork can hold it open for writing): every call runs the real git (the first `git` on `PATH`, which the
default executor also runs), except the first call of the target subcommand, which pauses before or after the real call
until the test thread has acted through a separate real executor, as Kotlin's `exec` and `external` did. A pausing test
fails if the save ends without reaching the pause. Kotlin's `shouldThrow<GitCommandException>` becomes
`HistoryError::Command` whose adapter source is `GitError::Command`, and Rust also checks the step it names. Setup
writes go through the executor as in Kotlin; reads that feed assertions go through the oracle, or through raw git
outside the executor for the live index and status, which the oracle does not read.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitCommitIsolationTest.kt | a stray staged entry in the live index does not leak | `provider_isolation::a_stray_staged_entry_in_the_live_index_does_not_leak` | ported, same `stray.txt` staged with the executor's `add` between saves `v1` and `v2`; the HEAD tree is exactly `docs/page.md` |
| frameworks/git/GitCommitIsolationTest.kt | crash-residue staged entry does not leak | `provider_isolation::crash_residue_staged_entry_does_not_leak` | ported, same `residue.bin` staged between saves `v1` and `v3`; the HEAD tree is exactly `docs/page.md` |
| frameworks/git/GitCommitIsolationTest.kt | an out-of-band HEAD advance between capture and update-ref fails the CAS and never clobbers the concurrent commit | `provider_isolation::an_out_of_band_head_advance_between_capture_and_update_ref_fails_the_cas_and_never_clobbers_the_concurrent_commit` | ported: before the first `commit-tree`, the test commits `external.md` with the `Ext` identity through a separate real executor; the save fails as a command failure whose step is `update-ref` (Kotlin checks only the exception type), HEAD is the out-of-band commit and its tree holds `external.md` |
| frameworks/git/GitCommitIsolationTest.kt | a branch switch mid-commit advances the branch the save started on, not the switched-to branch | `provider_isolation::a_branch_switch_mid_commit_advances_the_branch_the_save_started_on_not_the_switched_to_branch` | ported: `other` is branched at main's tip and HEAD is pointed at it before the first `commit-tree`; `main` is the returned SHA and `other` keeps the start tip |
| frameworks/git/GitCommitIsolationTest.kt | an unrelated staged change survives a commit; the saved path is coherent in the live index | `provider_isolation::an_unrelated_staged_change_survives_a_commit_the_saved_path_is_coherent_in_the_live_index` | ported, same `unrelated.txt` staged between saves; `status --porcelain` has a line that trims to `A  unrelated.txt` and `diff-index --cached HEAD -- docs/page.md` trims to empty (`kt::lines`, `kt::trim`) |
| frameworks/git/GitCommitIsolationTest.kt | a branch switch mid-commit skips the live-index sync (never stages onto the switched-to branch) | `provider_isolation::a_branch_switch_mid_commit_skips_the_live_index_sync_never_stages_onto_the_switched_to_branch` | ported: HEAD is pointed at `other` before the first `commit-tree`; the live index's stage line for `docs/page.md` is still the `v1` line. Rust also requires that line to be non-empty, so the test cannot pass when no save syncs at all |
| frameworks/git/GitCommitIsolationTest.kt | a branch switch before the seed read-tree builds the tree from the captured base, not the switched-to branch | `provider_isolation::a_branch_switch_before_the_seed_read_tree_builds_the_tree_from_the_captured_base_not_the_switched_to_branch` | ported: `other` gains `other-only.txt` through the provider, and HEAD is pointed at it before the first `read-tree` (the seed); the returned commit's tree set is exactly `{docs/page.md}` and its first parent is main's tip. The mutation below |
| frameworks/git/GitCommitIsolationTest.kt | a detached save that gets re-attached mid-commit advances HEAD via --no-deref, not the branch | `provider_isolation::a_detached_save_that_gets_re_attached_mid_commit_advances_head_via_no_deref_not_the_branch` | ported: `checkout --detach`, then HEAD is re-attached to `main` before the first `commit-tree`; `main` keeps its tip and HEAD is the returned SHA |
| frameworks/git/GitCommitIsolationTest.kt | a same-branch advance after update-ref skips the live-index sync (no stale revert staged) | `provider_isolation::a_same_branch_advance_after_update_ref_skips_the_live_index_sync_no_stale_revert_staged` | ported: after the first `update-ref` returns, the test commits `ext.txt` with the `Ext` identity; the live index's stage line for `docs/page.md` is still the `v1` line, required non-empty as above |
| frameworks/git/GitCommitIsolationTest.kt | the no-op branch raises (not silent no-op) when HEAD advanced out-of-band after capture (P2-3) | `provider_isolation::the_no_op_branch_raises_not_silent_no_op_when_head_advanced_out_of_band_after_capture_p2_3` | ported: after the first `write-tree` returns, the test commits a different `docs/page.md` with the `Ext` identity; re-committing the same bytes fails as a command failure whose step is `no-op race`, `main` moved, HEAD has 2 commits (Kotlin's `rev-list --count HEAD`) and `HEAD~1` is the original tip |

Mutation (a temporary edit of `git_cli_history_provider.rs`, restored byte-exactly): seeding the temp index from live
`HEAD` (`old_head.map(|_| "HEAD")` at the seed call; an unborn HEAD still seeds `--empty`) made exactly
`a_branch_switch_before_the_seed_read_tree_builds_the_tree_from_the_captured_base_not_the_switched_to_branch` fail, its
tree `{"docs/page.md", "other-only.txt"}`; the other 9 isolation tests, the 14 provider commit tests, the 16 oracle
tests and the 83 crate tests (1 ignored) passed (`red-seed-live-head.log`). Control (a temporary edit of the test file,
restored byte-exactly): pointing the stand-in at a subcommand no call runs made all 7 pausing tests fail with `the
provider never ran git <subcommand>` while the 3 others passed (`red-control-pause-never-reached.log`), so each pausing
test opens its window.

## Git history provider: live-index sync, nested, detached and SHA-256 commits

`tests/provider_commit_settings.rs` holds the commit tests of GitCliHistoryProviderTest not in `provider_commit.rs`,
GitNativeSmokeTest, and the three GitForegroundSettingsTest and one GitForegroundSettingsNativeTest rows in the Git
executor section above. The native suites run as ordinary tests. Stored commits, refs, trees and blobs are read through
the raw-git oracle where Kotlin read them through the executor or JGit; the live-index reads the oracle does not offer
(`status --porcelain`, `write-tree`, the object format) use a raw-git helper outside the executor. Repository setup
(`read-tree --empty`, `checkout --detach`, `init --object-format=sha256`) runs through the executor as Kotlin's did. In
the foreground-settings tests the effective config, `status` and maintenance go through the executor, because its
`-c` pins are what those tests observe.

The foreground-settings JVM fixture (`withForegroundGitRepoHome`, `withForegroundNativeGitRepo`) is not ported. It ran
the body on a worker thread under a 30 s bound, logged diagnostics, required one completion observation and kept the
temp directories after a failure. Every git call is already bounded by the executor's 30 s timeout; its interrupt arms
have no input (D5:190: "CompletionWait's interrupt half disappears; what remains is `wait_timeout` with the 100 ms
warning poll"); its suppressed-failure dedup compares exception identity, which has no Rust input (F14); the diagnostics
are the assertion messages; and the temp directories are removed on drop. Two of its checks are dropped with it: the
30 s bound on the whole test body (each git call and the automatic-work wait keep their own 30 s bounds), and failing
the test when the directories cannot be deleted or the worker outlives its 5 s cleanup bound (`TempDir`'s drop ignores
removal errors, and there is no worker). Its completion observations stay as assertions, the settled counts of the
forced-fallback test among them.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitCliHistoryProviderTest.kt | after a commit on a fresh repo the live index == HEAD and git status is clean (no phantom deletions) | `provider_commit_settings::after_a_commit_on_a_fresh_repo_the_live_index_head_and_git_status_is_clean_no_phantom_deletions` | ported, the same bytes written to `docs/page.md` on disk and committed: `status --porcelain` is empty and the live index's `write-tree` is HEAD's tree |
| frameworks/git/GitCliHistoryProviderTest.kt | the idempotent no-op recovery path repairs the live index (git status clean, no new commit) | `provider_commit_settings::the_idempotent_no_op_recovery_path_repairs_the_live_index_git_status_clean_no_new_commit` | ported, the same bytes on disk and committed; after `read-tree --empty` status lists `D  docs/page.md`; re-committing the same bytes leaves the commit count unchanged and status empty |
| frameworks/git/GitCliHistoryProviderTest.kt | CONTENT_DIR nested in an outer repo gets its own nested repo; the outer repo is never mutated | `provider_commit_settings::content_dir_nested_in_an_outer_repo_gets_its_own_nested_repo_the_outer_repo_is_never_mutated` | ported, an outer repo initialized and given `outer.md` through the provider, then `content/` with no `.git`: the provider over `content/` creates `content/.git`, its single commit's tree is exactly `page.md`, and the outer HEAD and commit count are unchanged |
| frameworks/git/GitCliHistoryProviderTest.kt | a commit on a detached HEAD advances the detached HEAD itself, not a branch | `provider_commit_settings::a_commit_on_a_detached_head_advances_the_detached_head_itself_not_a_branch` | ported, a born `main`, `checkout --detach` (HEAD then names no ref), a second save: HEAD is the returned SHA and still names no ref, and `main` is unchanged |
| frameworks/git/GitCliHistoryProviderTest.kt | a sha256 repo round-trips a commit (first commit + a second), 64-hex ids throughout (r6e) | `provider_commit_settings::a_sha256_repo_round_trips_a_commit_first_commit_a_second_64_hex_ids_throughout_r6e` | ported, `init --object-format=sha256 -b main .` before the provider, which then skips its own init; two saves whose ids are 64 characters long (UTF-16 length, as Kotlin's `length`), two commits, HEAD the second SHA and its blob `sha256 second\n` (stored bytes where Kotlin compared decoded text). Seen red: an unborn compare-and-swap expecting 40 zeros fails the first save at `update-ref` (`red-sha1-zero-oid.log`) |
| frameworks/git/GitNativeSmokeTest.kt | a real commit round-trips through GitCliHistoryProvider in the native image | `provider_commit_settings::a_real_commit_round_trips_through_git_cli_history_provider_in_the_native_image` | ported as an ordinary test, the provider built with the constructor (the default identity, the 1780272000 clock, no maintenance): one commit reachable from HEAD, HEAD the returned SHA, author name `Plainbase`, HEAD's blob the bytes |
| none (Rust-only) | | `provider_commit_settings::a_no_op_re_commit_over_a_head_with_a_non_utf_8_author_name_returns_it_leniently_decoded` | identity bytes that are not UTF-8: a HEAD commit object written with `hash-object -t commit` whose author name is Latin-1 `Jos\xE9` (`git commit` and `commit-tree` read such bytes as Latin-1 and store them re-encoded as UTF-8, seen on git 2.54.0, so the object is written directly). Re-committing the same page bytes takes the no-op path and returns that commit with author name `Jos\u{FFFD}`, the lenient decode Kotlin's `stdoutText` gave, while the oracle reads the stored `Jos\xE9` |

Mutation (a temporary edit of `git_cli_history_provider.rs`, restored byte-exactly): returning at the top of
`sync_live_index` skips the live-index sync on both the commit and the no-op path. In the whole-crate run
(`red-skip-live-index-sync.log`) six tests failed: `after_a_commit_on_a_fresh_repo_the_live_index_head_and_git_status_is_clean_no_phantom_deletions`
(status `D  docs/page.md` and `?? docs/`), `the_idempotent_no_op_recovery_path_repairs_the_live_index_git_status_clean_no_new_commit`
(the same status after the re-commit), `provider_save_and_live_index_sync_preserve_adopted_bytes_while_hook_and_built_in_fsmonitor_stay_disabled`
(`MM docs/adopted.md`), `real_git_provider_save_preserves_bytes_and_a_clean_live_index_with_foreground_pins`
(`D  docs/native-foreground.md`), and in `provider_commit.rs`
`commit_stages_the_raw_on_disk_path_from_the_resolver_not_the_nfc_tree_path_value_r6b` (the raw path missing from
`ls-files`) and `a_failing_resolver_makes_commit_return_other_with_nothing_staged_and_the_temp_index_deleted` (empty
`ls-files`). The other 6 of the 10 settings tests then present, the other 12 of the 14 provider_commit tests, the 16 oracle tests
and the 83 crate tests passed (1 crate test ignored, the PID-1 one). Two more mutations of the same file, each restored
byte-exactly, ran on the settings tests alone, 10 then present: running the gc fallback only after a successful primary (`red-skip-gc-fallback.log`) failed only
`forced_primary_failure_delegates_fallback_to_real_git_and_records_automatic_pack_work`, and an unborn compare-and-swap
expecting 40 zeros on sha256 (`red-sha1-zero-oid.log`) failed only
`a_sha256_repo_round_trips_a_commit_first_commit_a_second_64_hex_ids_throughout_r6e`.
After the stand-in was anchored on the executor's last pin, a third mutation of the same file, restored byte-exactly,
ran on the settings tests alone, 11 then present: a fallback run as `-c gc.autoDetach=true gc --auto`
(`red-gc-fallback-undoes-detach-pin.log`) failed only
`forced_primary_failure_delegates_fallback_to_real_git_and_records_automatic_pack_work`, at the `gc --auto` count (0).

## Rust-only command failure log text

- `git_cli_history_provider::tests::a_command_failure_logs_its_message_once_and_keeps_the_adapter_error_as_its_source`:
  a `HistoryError` built from `GitError::UnknownRevision` renders through `kt::error_chain` as the git message once, as
  the JVM's single `GitCommandException` was logged, and its `source()` still downcasts to the `GitError` that the diff
  route maps to 404. Before the printer skipped a link repeating its parent's text, the same chain printed the message
  twice, joined by `: `. `git_executor`'s process and spawn warnings and the provider's `auto-maintenance failed`
  WARN use the same printer.

## Git history provider: discussion commit

The inherent `GitCliHistoryProvider::commit_changes`, returning `CommitOutcome` with no error channel (the trait
implementation that lands with the read path wraps it in `Ok`). The tests are in `tests/discussion_commit.rs`; HEAD,
commits, trees and blobs are read through the raw-git oracle. Each git stand-in is the fixture
`tests/fixtures/discussion_commit/shim-prelude.sh` (Kotlin's `installShim` header, which finds the subcommand past the
leading `-c` and `-C` options), then the test's values as shell variables, then one behavior fixture with Kotlin's
inline script bytes. Two installer differences: the Rust executor clears the child's environment, so the installer adds
`export PATH='<the test process's PATH>'` after the prelude (without it the shim's own `git` comes from `/bin/sh`'s
default search path, on macOS the system git rather than the one the executor and oracle run), and it writes the script
with the shared child-shell `install_script` so a concurrent fork cannot hold a writable descriptor and fail the exec with ETXTBSY. Kotlin's
`finally` deletion of the shim is not ported: the shim lives in the test's git-home, removed on drop.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/DiscussionCommitTest.kt | puts and deletes land in one commit | `discussion_commit::puts_and_deletes_land_in_one_commit` | ported, same page, discussion paths, bytes, purge message and Ada identity. Committed whose SHA equals the hydrated commit's, with the purge message; the commit's first parent is the original HEAD, HEAD is the commit and the HEAD walk grew by one (the oracle's walk from HEAD stands in for `rev-list --count <sha>`, so HEAD is also asserted to be the commit); the tree is exactly the page and the added comment, and the comment's blob is `comment\n`. Beyond Kotlin, it reads the live index with raw `git ls-files`: before the commit it holds the page and the file to be deleted, after it exactly the added comment and the page, so the live-index sync's delete arm ran |
| frameworks/git/DiscussionCommitTest.kt | a real cas refusal is reconciled to not committed | `discussion_commit::a_real_cas_refusal_is_reconciled_to_not_committed` | ported, same `user.useConfigOnly true` config and shim (`real-cas-refusal.sh`): on update-ref it moves the branch to an external commit, then runs the real CAS update-ref, which refuses. NotCommitted with a non-blank cause, HEAD moved off the old head, exactly one merge-base call |
| frameworks/git/DiscussionCommitTest.kt | a shimmed refusal is reconciled to not committed | `discussion_commit::a_shimmed_refusal_is_reconciled_to_not_committed` | ported, update-ref exits 1 without running (`shimmed-refusal.sh`). NotCommitted, HEAD unchanged, exactly one merge-base call |
| frameworks/git/DiscussionCommitTest.kt | an uncertain update ref that landed is committed | `discussion_commit::an_uncertain_update_ref_that_landed_is_committed` | ported, the update lands, then the shim sleeps 3 s past the same 2 s executor timeout (`landed-then-timeout.sh`); Committed |
| frameworks/git/DiscussionCommitTest.kt | an uncertain update ref under an external descendant is committed | `discussion_commit::an_uncertain_update_ref_under_an_external_descendant_is_committed` | ported, same config and external descendant of the landed commit (`external-descendant.sh`), then exit 1. Committed; HEAD is not the returned SHA, and the SHA is reachable from HEAD (the oracle's HEAD walk stands in for `merge-base --is-ancestor`) |
| frameworks/git/DiscussionCommitTest.kt | an uncertain update ref that never landed is not committed | `discussion_commit::an_uncertain_update_ref_that_never_landed_is_not_committed` | ported, the shim sleeps 3 s before running update-ref under the same 2 s timeout (`never-landed.sh`); NotCommitted |
| frameworks/git/DiscussionCommitTest.kt | a nonzero update ref that landed is committed | `discussion_commit::a_nonzero_update_ref_that_landed_is_committed` | ported, update-ref runs, then the shim exits 1 (`nonzero-landed.sh`). Committed with HEAD's SHA, and no merge-base call (no tally file) |
| frameworks/git/DiscussionCommitTest.kt | a failed ancestry query makes an update ref outcome unknown | `discussion_commit::a_failed_ancestry_query_makes_an_update_ref_outcome_unknown` | ported, update-ref refused with `refused`, merge-base exits 2 with `uncertain` (`failed-ancestry.sh`); Unknown |
| frameworks/git/DiscussionCommitTest.kt | a failed ref reread makes an update ref outcome unknown | `discussion_commit::a_failed_ref_reread_makes_an_update_ref_outcome_unknown` | ported, update-ref lands and drops a marker in the work tree, after which every `rev-parse --verify` exits 128 (`failed-reread.sh`). Unknown, marker present |

Rust-only tests:

- `discussion_commit::a_failing_resolver_is_not_committed_and_leaves_head_and_no_temp_index`: a resolver answering
  "object history callbacks are not armed" gives NotCommitted whose cause reads exactly that, HEAD unchanged and no
  `idx-*` entry left in git-home.
- `discussion_commit::a_panic_before_the_ref_update_is_not_committed_and_leaves_head_and_no_temp_index`: a panicking
  resolver gives NotCommitted whose cause is the panic message, HEAD unchanged and no `idx-*` entry left.
- `discussion_commit::a_panic_after_the_ref_update_keeps_the_landed_commit_committed`: the maintenance hook (the one
  injectable step after the ref update) counts its dispatch and panics; the outcome is Committed with HEAD's new SHA
  and the hydrated commit, and the hook ran once.

Kotlin's `commitChanges` lets only two `Exception`s escape: taking the repository monitor and
`checkNotNull(prepared.sha)`. Neither has a Rust input (the write lock recovers from poisoning; a no-op without a
captured head is unrepresentable), so `commit_changes` answers every case with an outcome. A JVM `Error`, which every
`catch (Exception)` there and `dispatchMaintenance`'s rethrow let through, has no Rust input either: a panic takes the
`Exception` path. DiscussionWriter's mapping of a thrown commit failure to Unknown (DiscussionWriter.kt:482-491) and
DiscussionBoot's per-root warning keep receiving a `Result` from the trait. What each failure becomes:

- Before the ref update, NotCommitted whose cause is the failure as `commit` reports it: the resolver's
  `HistoryError::Other` with its message, failed git steps as `HistoryError::Command`, creating git-home as `Io`; a
  panic there carries its message. A git-home path that is not UTF-8 cannot name the temp index and is NotCommitted
  (`Other`) before anything runs; Kotlin cannot reach it.
- A non-zero update-ref (`git update-ref failed (exit N): ...`) or a panic in it is reconciled: the ref (the captured
  branch, or `HEAD` when detached) is re-read and merge-base runs, both under `-c core.useReplaceRefs=false`. Absent:
  Unknown, `git reconcile rev-parse failed (exit 1): ref <ref> did not resolve`. Unreadable: Unknown with that read's
  failure. The ref names the commit or a descendant: Committed. merge-base exit 1: NotCommitted with the update
  failure. Any other exit: Unknown, `git reconcile merge-base failed (exit N): ...`. A panic while reconciling: Unknown.
- After the ref lands, each staged change is mirrored into the live index under the page commit's branch and HEAD
  guards (a put stages its blob, a delete runs `update-index --force-remove --`); a failed update-index WARNs as the page
  commit's does, and a panic WARNs `live-index sync after discussion commit <sha> failed (commit already landed)`.
  Hydration that fails or panics WARNs `commit <sha> landed but could not be read back: <message>` with the error
  (its `kt::error_chain`, or the panic text) as its `error` field and leaves the outcome's commit empty. Maintenance runs only for a real commit, contained as in
  `commit`.
- A same-tree write is a no-op only while HEAD still names the captured head: an advanced HEAD is `git no-op race
  failed (exit 0): HEAD advanced from <old> to <new> during the discussion commit`, an absent one exit 1 `HEAD became
  absent from <old> during the discussion commit`, and an unreadable one propagates its read failure, each
  NotCommitted. A no-op purge logs INFO `purge removed uncommitted file <path> (<message>); no audit commit was
  created` for each deleted path. No test in this file reaches these: the three same-tree HEAD race tests of `discussion_commit_outcomes.rs` (section "Git history provider: discussion commit outcomes") reach the race arms, and the purge INFO is left to DiscussionWriterGitTest's "purging an uncommitted file logs that there is no audit commit".
- Kotlin's catch arms around the ref read and merge-base handle exceptions thrown by `exec.run`, which has no Rust
  input: the executor returns a `GitResult`.

The page commit's live-index sync and the discussion sync share one guarded update (`update_live_index`): same HEAD
read, guards, debug line and failure WARN as before.

No seam reaches four panic arms: the update-ref panic, the reconcile panic, the per-change live-index sync panic and the
hydration panic; nothing here observes them, and their WARN texts above are read from the code. The hydration `Err` arm
has a seam, a git shim whose `show` fails, and DiscussionCommitTest :475 and :546 drive it in the outcome suite
(`discussion_commit_outcomes::hydration_failure_after_exit_zero_stays_committed` and `discussion_commit_outcomes::a_no_op_hydration_failure_stays_committed`); this file does not. The live-index sync's delete arm runs in `puts_and_deletes_land_in_one_commit`, whose live-index
assertion witnesses it.

Mutation (the RED floor): reading merge-base exit 1 as an ancestor made three tests fail
(`red-merge-base-exit-1-committed.log`): `a_real_cas_refusal_is_reconciled_to_not_committed`,
`a_shimmed_refusal_is_reconciled_to_not_committed` and `an_uncertain_update_ref_that_never_landed_is_not_committed`,
each Committed where NotCommitted was expected; the other nine passed. Restored by editing to the exact bytes. A second
probe, calling the preparation without catching its unwind, failed only
`a_panic_before_the_ref_update_is_not_committed_and_leaves_head_and_no_temp_index` with the resolver's panic
(`red-uncaught-preparation-panic.log`); restored by editing. A third, making the live-index sync's delete arm do
nothing, failed only `puts_and_deletes_land_in_one_commit`: after the commit the live index still listed
`old.md` beside the added comment and the page (`red-live-index-delete-arm-no-op.log`); restored by editing to the
exact bytes.

The shim installer single-quotes the exported PATH (an embedded `'` becomes `'\''`), so no character of it is expanded,
and skips the export when PATH is unset or not Unicode.

## Git test script installer

`install_script` in `tests/support/git_repo.rs` writes every executable script the provider tests run through a child
shell, so no parallel fork can inherit a writable descriptor and fail the script's exec with ETXTBSY.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | | `script_install_stress::install_script_never_races_etxtbsy_under_fork_load` | ignored: 2000 rounds of `install_script` then an immediate exec of the script (fixture `tests/fixtures/script_install_stress/exit-zero.sh`) while four threads spawn `/usr/bin/true`; no exec may fail with errno 26 (ETXTBSY), and any other spawn error or a failing script fails the test. Slow, and meaningful on Linux only, since macOS never refuses an exec of a file open for writing; run with `--ignored --test-threads=1`. Passed on macOS outside the command sandbox in 109 s (`green-script-install-stress-macos.log`); inside it, and with forkers spinning on the missing `/bin/true`, children were SIGKILLed. The in-process writer is not kept as a test: on Linux it saw ETXTBSY in 116 of 2000 execs under the same load (`red-in-process-script-writer-etxtbsy.log`) |

## Git history provider: discussion commit on an unborn or unreadable HEAD

The unborn and failed-HEAD-read tests of DiscussionCommitTest and the commit tests of the native suite
DiscussionGitCommitNativeTest, in `tests/discussion_commit_unborn.rs`. The native tests run as ordinary tests over the
installed `git`; Kotlin's `nativeProvider` (the default test identity, the 1780272000 clock, no maintenance, the path's
own value as its repo path) is exactly `provider_over`'s defaults. HEAD, commits, trees and blobs are read through the
raw-git oracle where Kotlin read them through the executor. Each git stand-in is the discussion commit suite's
`tests/fixtures/discussion_commit/shim-prelude.sh` (the header Kotlin's `installShim` and `installNativeShim` share),
then the test's values as shell variables, then one behavior fixture from `tests/fixtures/discussion_commit_unborn/`
with Kotlin's inline script bytes; the shared `install_shim` in `tests/support/discussion.rs` exports PATH and writes the
script with the shared `install_script`. The two failed-HEAD-read tests share one behavior fixture (identical scripts).
Kotlin's `finally` deletion of the shim is not ported: the shim lives in the test's git-home, removed on drop.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/DiscussionCommitTest.kt | a first commit on an unborn head is a root commit | `discussion_commit_unborn::a_first_commit_on_an_unborn_head_is_a_root_commit` | ported, same discussion path, bytes, start message and test identity on a fresh repository. Committed with a SHA whose commit has no parent. Beyond Kotlin, after the commit `symbolic-ref HEAD` must still name a branch (read from the repository, never a hard-coded name; a detached HEAD names none; read after the commit because reading it first needs `prepare`, which would skip the commit's own init, and the commit path never rewrites HEAD's symbolic target) and that branch must resolve to the returned SHA. Seen red: an unborn path running `update-ref --no-deref HEAD <sha>` with no old value detaches HEAD; before these reads every test in this file passed (`gap-unborn-detached-head-before-assertions.log`); with them this test and the delete row's fail at the HEAD read, and the crate's only other red is incidental: `discussion_commit_outcomes::hydration_reports_the_created_commit_when_head_advances_first`, whose shim's `symbolic-ref HEAD` fails on the detached HEAD, so its read-back does (`red-unborn-detached-head-read-after.log`). The unborn arm targeting `HEAD` alone keeps the zero-oid compare-and-swap, which git refuses on the dangling symbolic HEAD (`dangling symref already exists`, `probe-update-ref-on-unborn-head.log`), so it cannot detach HEAD: five tests fail earlier at the outcome (Unknown), this one, the delete and hydration rows' and the outcome suite's `hydration_failure_after_exit_zero_stays_committed` and `hydration_reports_the_created_commit_when_head_advances_first` (`red-unborn-arm-targets-head-read-after.log`), the three in this file the same before these reads (`red-unborn-arm-targets-head-before-assertions.log`); restored to the base's SHA-256 (`restored-provider-vs-base-sha256.log`) |
| frameworks/git/DiscussionCommitTest.kt | a failed initial HEAD read in a born repository is not an unborn delete no-op | `discussion_commit_unborn::a_failed_initial_head_read_in_a_born_repository_is_not_an_unborn_delete_no_op` | ported, same committed comment, then a shim (`failed-combined-head-read.sh`) whose first `rev-parse` carrying `--symbolic-full-name` exits 128 with `transient-head-failure`, and which tallies every update-ref; the purge deletes the committed file. NotCommitted, HEAD unchanged, no update-ref call. Seen red under the mutation below |
| frameworks/git/DiscussionCommitTest.kt | the page commit refuses a failed combined HEAD read on a born repository | `discussion_commit_unborn::the_page_commit_refuses_a_failed_combined_head_read_on_a_born_repository` | ported, same base page commit and shim, then `next\n` through `commit`. Kotlin's `GitCommandException` is `HistoryError::Command` whose source is the adapter's `GitError::Command` or its unknown-revision variant (Kotlin's subclass); HEAD unchanged, no update-ref call. Seen red under the mutation below |
| frameworks/git/DiscussionCommitTest.kt | a delete on an unborn head creates a root audit commit | `discussion_commit_unborn::a_delete_on_an_unborn_head_creates_a_root_audit_commit` | ported, same path and purge message on a fresh repository. Committed; HEAD is the SHA, the stored message trimmed is `discussion: purge id` (what `show -s --format=%s` prints for a one-line message), and the commit has no parent. Beyond Kotlin, as in the first-commit row: after the purge HEAD must still be a symbolic ref to a branch that resolves to the SHA, where `HEAD is the SHA` alone also holds for a HEAD detached at the SHA. Seen red under that row's two edits at the same points: at the HEAD read under the detaching one (`red-unborn-detached-head-read-after.log`), at the outcome (Unknown) under the unborn arm targeting `HEAD` (`red-unborn-arm-targets-head-read-after.log`) |
| frameworks/git/DiscussionCommitTest.kt | an unborn update ref refusal with no ref is unknown and keeps the file | `discussion_commit_unborn::an_unborn_update_ref_refusal_with_no_ref_is_unknown_and_keeps_the_file` | ported, `marker\n` written to the work tree first, then a shim (`unborn-update-ref-refusal.sh`) that refuses update-ref with `unborn-refused`, exits 128 on any `rev-parse --verify` without `--quiet` and marks one with it. Unknown; HEAD does not resolve (the oracle's read stands in for a failing `rev-parse --verify HEAD`), the quiet-verify marker exists and the file still holds `marker\n` |
| frameworks/git/DiscussionGitCommitNativeTest.kt | discussionCommitWithPutAndDeleteTouchesOnlyItsPaths | `discussion_commit_unborn::discussion_commit_with_put_and_delete_touches_only_its_paths` | ported as an ordinary test, same paths, bytes and purge message. Committed. For `diff-tree --name-status -r HEAD` the oracle reads exactly the added and the deleted path as changed against the parent, the added one in HEAD's tree and not the parent's (A) and the deleted one the reverse (D); object ids only, so a mode-only change (which diff-tree prints as M, and which no input produces: every staged entry is 100644) is not compared; HEAD's blobs are `keep\n` for the page and `new discussion file\n` for the comment |
| frameworks/git/DiscussionGitCommitNativeTest.kt | hydrationFailureAfterUpdateRefIsCommitted | `discussion_commit_unborn::hydration_failure_after_update_ref_is_committed` | ported as an ordinary test, the whole provider over a shim (`native-hydration-unavailable.sh`) whose `show` exits 1 with `hydration unavailable`. Committed, and HEAD's blob at the path is `marker\n`. Beyond Kotlin, the outcome carries no hydrated commit, witnessing the hydration `Err` arm |
| frameworks/git/DiscussionGitCommitNativeTest.kt | refusedUpdateRefIsNotCommitted | `discussion_commit_unborn::refused_update_ref_is_not_committed` | ported as an ordinary test, a base page commit, then a shim (`native-refused-update-ref.sh`) that refuses update-ref with `refused`. NotCommitted, HEAD unchanged |

DiscussionCommitTest's `the noop provider commits nothing` is the no-op provider's row at the top of this file, ported as
`no_op_history_provider::tests::the_noop_provider_commits_nothing` with the same inputs and outcome; it is not repeated
here.

Mutation (the RED floor): reading a born HEAD whose combined read failed as unborn (`captured_head` answering no head
when the quiet re-read resolves) made two tests fail (`red-failed-born-head-read-as-unborn.log`):
`a_failed_initial_head_read_in_a_born_repository_is_not_an_unborn_delete_no_op` and
`the_page_commit_refuses_a_failed_combined_head_read_on_a_born_repository`, each on the update-ref tally. The misread
takes the unborn path, whose zero-oid update-ref runs and is refused by the existing branch, so the outcome
(NotCommitted, a command failure) and HEAD match and only the tally sees it. The other six passed. Restored by editing
to the exact bytes.

## Git history provider: discussion commit outcomes

The rest of DiscussionCommitTest's outcome tests (the hung ref update, a failure before the ref update, hydration, the
same-tree no-op and its HEAD races) are in `tests/discussion_commit_outcomes.rs`. Its shims come from the shared
`install_shim` in `tests/support/discussion.rs`: the prelude (`tests/fixtures/discussion_commit/shim-prelude.sh`), the
exported PATH, the test's values, then one behavior fixture with Kotlin's inline script bytes, written through the
shared `install_script`. The two hydration-failure tests share `show-fails.sh` and the three race tests share `no-op-head-race.sh`
with `readOutcome` as a value, since Kotlin's scripts are byte-identical. HEAD is read through the raw-git oracle and
`status --porcelain` through raw Git outside the executor. Kotlin's ListAppender on the provider's logger becomes a
tracing subscriber local to the file that keeps WARN messages whose target is the provider's module. Kotlin's `finally`
deletion of the shim and detach of the appender are not ported: the shim lives in the test's git-home, removed on drop,
and the capture ends with its scope.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/DiscussionCommitTest.kt | an interrupted commit after update ref is unknown when reconciliation cannot read the ref | `discussion_commit_outcomes::an_interrupted_commit_after_update_ref_is_unknown_when_reconciliation_cannot_read_the_ref` | adapted: nothing in the Rust server interrupts threads, so the executor's timeout (2 s) ends the update-ref that lands, drops a git-home marker and sleeps 60 s (`hung-unreadable-ref.sh`), where Kotlin interrupted the committing thread under a 30 s timeout; once the marker exists every `rev-parse --verify` exits 2 with `interrupted-ref-read`. Unknown, marker present, and the call returns within 20 s (Kotlin's two 10 s waits, for the marker and for the interrupted call to finish). Kotlin's `interruptedOnReturn` has no Rust input: there is no interrupt flag. Seen red with Kotlin's 30 s timeout in place of 2 s: the call took 30.4 s, past the bound (`red-hung-update-bound-30s-timeout.log`), so the bound shows the timeout ended the hung update |
| frameworks/git/DiscussionCommitTest.kt | an interrupt after update ref is unknown without a verify shim | not applicable | D5:190: "CompletionWait's interrupt half disappears; what remains is `wait_timeout` with the 100 ms warning poll". Traced: every `exec.run` goes through `CompletionWait.run` (GitExecutor.kt:369), which restores the interrupt in its `finally` after the interrupted update-ref and latches an interruption at entry when the flag is already set (CompletionWait.kt:69-79); so the reconcile reread, a plain `exec.run` through `readRef` (GitCliHistoryProvider.kt:895-914), fails too and the outcome is Unknown (DiscussionCommitTest.kt:399-440). The Rust-only counterpart is the next row |
| none (Rust-only) | | `discussion_commit_outcomes::an_update_ref_timed_out_after_the_ref_landed_is_committed_after_the_ref_reread` | the :399 shim (`hung-after-landing.sh`: the update lands, drops the git-home marker and sleeps 60 s, with no verify arm) under a 2 s timeout: the update times out after the ref landed and the reread finds the new commit, so Committed with HEAD's SHA, marker present, and the call returns within 20 s |
| frameworks/git/DiscussionCommitTest.kt | a failure before update ref is not committed | `discussion_commit_outcomes::a_failure_before_update_ref_is_not_committed` | ported, `base\n` committed, then commit-tree exits 2 with `commit-tree-failed` (`commit-tree-fails.sh`). NotCommitted, HEAD unchanged |
| frameworks/git/DiscussionCommitTest.kt | hydration failure after exit zero stays committed | `discussion_commit_outcomes::hydration_failure_after_exit_zero_stays_committed` | ported, a fresh repository with no base commit, `show` exits 128 with `hydration-failed` (`show-fails.sh`), `new\n` as `discussion: start id`. Committed with HEAD's SHA and no hydrated commit, and a provider WARN whose message contains `landed but could not be read back` (the message only, as Kotlin's `formattedMessage`; the `error` field is not pinned) |
| frameworks/git/DiscussionCommitTest.kt | an unchanged tree resyncs the live index without maintenance | `discussion_commit_outcomes::an_unchanged_tree_resyncs_the_live_index_without_maintenance` | ported, `same\n` written to `docs/page.md` on disk and committed through the page commit with a counting maintenance hook, the count reset to 0, then `update-index --force-remove -- docs/page.md` through the executor (succeeds). The same bytes as a discussion edit: Committed with HEAD's SHA, the hook ran 0 times, and `status --porcelain` is empty |
| frameworks/git/DiscussionCommitTest.kt | a moved HEAD during a same-tree write is not accepted as a no-op | `discussion_commit_outcomes::a_moved_head_during_a_same_tree_write_is_not_accepted_as_a_no_op` | ported, `same\n` committed; on the first `write-tree` the shim (`no-op-head-race.sh`) moves the branch to an external commit with the same tree and drops a git-home marker, then `rev-parse --verify --quiet` passes through. Re-committing `same\n`: NotCommitted, marker present, HEAD off the old head, no update-ref call (no tally file). The RED below |
| frameworks/git/DiscussionCommitTest.kt | an absent HEAD during a same-tree write is not accepted as a no-op | `discussion_commit_outcomes::an_absent_head_during_a_same_tree_write_is_not_accepted_as_a_no_op` | ported, the same race with `rev-parse --verify --quiet` exiting 1 after the marker; the same four assertions |
| frameworks/git/DiscussionCommitTest.kt | a failed HEAD read during a same-tree write is not accepted as a no-op | `discussion_commit_outcomes::a_failed_head_read_during_a_same_tree_write_is_not_accepted_as_a_no_op` | ported, the same race with `rev-parse --verify --quiet` exiting 128 with `head-read-failed` after the marker; the same four assertions |
| frameworks/git/DiscussionCommitTest.kt | a no-op hydration failure stays committed | `discussion_commit_outcomes::a_no_op_hydration_failure_stays_committed` | ported, `same\n` committed, then the same bytes as a discussion edit with `show` exiting 128 (`show-fails.sh`). Committed with the old HEAD's SHA, no hydrated commit, and the `landed but could not be read back` WARN |
| frameworks/git/DiscussionCommitTest.kt | hydration reports the created commit when HEAD advances first | `discussion_commit_outcomes::hydration_reports_the_created_commit_when_head_advances_first` | ported, a fresh repository, `.plainbase/discussions/id/discussion.md` as `marker\n`; on the first `show` the shim (`external-before-hydration.sh`) moves the branch to an external child of the landed commit and drops a work-tree marker. Committed whose hydrated commit's SHA is the returned SHA and not the final HEAD; marker present |

Mutation (the RED floor): in `is_discussion_commit_no_op`, answering a resolved HEAD that differs from the captured head
with `Ok(true)`, so a same-tree write is accepted as a no-op after HEAD moved, failed exactly one test in the whole-crate
run (`red-same-tree-no-op-after-head-moved.log`): `a_moved_head_during_a_same_tree_write_is_not_accepted_as_a_no_op`,
Committed with the old head where NotCommitted was expected. The other 9 tests of this file, the 12 of
`discussion_commit.rs`, 16 oracle, 14 provider_commit, 11 settings, 10 isolation, 9 maintenance and 84 crate tests passed
(1 crate test ignored, the PID-1 one). Restored by editing to the exact bytes (the file's SHA-256 matched before and
after).

## Git bundle DR: restore, reconcile, cadence and ship

`GitBundleDr::new(GitBundleDrPorts)` takes Kotlin's ten required constructor inputs as fields (ten positional
parameters fail the `too_many_arguments` lint), with the repo path as the same fallible `RepoPathResolver` the provider
takes. It fills Kotlin's two defaults, an `ExecutorAlarm` named `plainbase-bundle-dr-cadence` and a `ShipThread`, and
returns `io::Result` because that alarm's thread can fail to start; `with_alarm` and `with_ship_dispatcher` replace them.
It has `git_state`, `sentinel_present`, `restore`, `reconcile_boot_commit` (which ships after a landed reconcile
commit), the cadence (`record_commit`, `on_commit`, `on_commit_async`, `on_alarm`, `ship_best_effort`), `ship` and
`close`. The cadence entry points and `reconcile_boot_commit` take `self: &Arc<Self>`, because the debounce alarm's
action (holding a weak handle) and the ship worker's job (holding a strong one) run on the DR's behalf later. Kotlin's
companion `classify` is `GitState::classify`. `Restored` (`NOT_RESTORED`, `is_restored`, `tip`) keeps its tip in a
private `Option`, so "restored without a tip" cannot be built and Kotlin's `requireNotNull` has no counterpart. The boot
abort is `GitMirrorUnreadableException`; `restore`, `reconcile_boot_commit` and `ship` return `GitBundleDrError`; `close`
returns `GitBundleDrCloseError` (a primary and ordered secondaries). The ship worker is the `ShipDispatcher` trait
(`submit`, `shutdown`, `await_termination`, `join`) over `ShipJob`, refusing with `ShipRejected`; `ShipThread` is the
production worker, one thread named `plainbase-bundle-dr-ship` fed by a channel, started by its first job and carrying
the tracing dispatcher of the caller that built it. The constants are `PRE_RESTORE_HUSK_PREFIX`, `HUSK_KEEP_COUNT`,
`SHIP_COMMIT_THRESHOLD` (20), `SHIP_MAX_LATENCY_MILLIS` (300000) and `SHIP_FAILURE_ESCALATION_THRESHOLD` (5). The
classifier and `ShipThread` tests are in the crate's test module. The others are in plainbase-testkit
`tests/git_bundle_dr_core.rs` over `tests/support/git_dr.rs`, which ports GitBundleDrShipTest's `providerFor`
(`provider_for`: the mirror as work tree, the mirror's resolver, no object mode and no write lock), `bundleDrFor`
(`bundle_dr_ports`, and `bundle_dr_for`, which returns an `Arc`; a test overrides `locks` or the resolver with struct
update syntax) and `huskDirs` (`husk_dirs`); its `withHarness` is `git_repo::DataDirHarness`. Trees are read through the
raw-git oracle.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: an ok result is COMPLETE regardless of .git presence | `git_bundle_dr::tests::classify_an_ok_result_is_complete_regardless_of_git_presence` | ported, exit 0 with `deadbeef` stdout and `.git` present gives `Complete` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: .git absent entirely is DEFINITIVELY_INCOMPLETE even if stderr looks unreadable | `git_bundle_dr::tests::classify_git_absent_entirely_is_definitively_incomplete_even_if_stderr_looks_unreadable` | ported, exit 128 with the same dubious-ownership stderr and `.git` absent gives `DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: exit 128 + dubious-ownership stderr is UNREADABLE, never DEFINITIVELY_INCOMPLETE | `git_bundle_dr::tests::classify_exit_128_dubious_ownership_stderr_is_unreadable_never_definitively_incomplete` | ported, the same stderr naming `/data/mirror` with `.git` present gives `Unreadable` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: exit 128 + "not a git repository" (a non-repo dir) is DEFINITIVELY_INCOMPLETE | `git_bundle_dr::tests::classify_exit_128_not_a_git_repository_a_non_repo_dir_is_definitively_incomplete` | ported, the same stderr gives `DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: exit 128 + "Needed a single revision" (unborn HEAD) is DEFINITIVELY_INCOMPLETE | `git_bundle_dr::tests::classify_exit_128_needed_a_single_revision_unborn_head_is_definitively_incomplete` | ported, the same stderr gives `DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: permission-denied (a non-definitive failure) is UNREADABLE - fail closed | `git_bundle_dr::tests::classify_permission_denied_a_non_definitive_failure_is_unreadable_fail_closed` | ported, the same `Permission denied` stderr gives `Unreadable` |
| frameworks/git/GitBundleDrGitStateTest.kt | classify: a timeout (exit -1, no definitive stderr signature) is UNREADABLE - fail closed | `git_bundle_dr::tests::classify_a_timeout_exit_1_no_definitive_stderr_signature_is_unreadable_fail_closed` | ported, exit -1 with the same timeout stderr gives `Unreadable` |
| frameworks/git/GitBundleDrGitStateTest.kt | gitState(): a real genuinely-absent .git classifies DEFINITIVELY_INCOMPLETE | `git_bundle_dr_core::git_state_a_real_genuinely_absent_git_classifies_definitively_incomplete` | ported, a real executor over the hybrid mirror with no `.git` (asserted) gives `DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrGitStateTest.kt | gitState(): a real complete repo (an actual commit) classifies COMPLETE | `git_bundle_dr_core::git_state_a_real_complete_repo_an_actual_commit_classifies_complete` | ported, one provider commit of `a.md` with `v1`, then `Complete`. Kotlin calls `providerOver` with the mirror as work tree and the mirror's resolver, which is exactly what `provider_for` builds |
| frameworks/git/GitBundleDrGitStateTest.kt | restore(): a complete-but-UNREADABLE mirror (dubious ownership) ABORTS the boot, never deletes .git, and never GETs the bucket bundle | `git_bundle_dr_core::restore_a_complete_but_unreadable_mirror_dubious_ownership_aborts_the_boot_never_deletes_git_and_never_gets_the_bucket_bundle` | ported, the same fake git (fixture `tests/fixtures/git_bundle_dr_core/dubious-ownership-git.sh`) over a present `.git`: `GitBundleDrError::MirrorUnreadable` whose message contains `ownership`, `.git` kept, zero GETs. Rust also pins the whole refusal (fixture `unreadable-mirror-refusal.txt`, Kotlin's text with the mirror root substituted). The fake git is written by the shared `git_repo::install_script` (a child shell), so the test process never holds a writable descriptor to a file a forked git child then executes |
| frameworks/git/GitBundleDrShipTest.kt | HOLE A / BLOCKING #4: reconcile force-removes a tip file absent from authority (incl. a leading-dash hostile name), and BLOCKING #3: the live index matches the new tip afterward | `git_bundle_dr_core::hole_a_blocking_4_reconcile_force_removes_a_tip_file_absent_from_authority_incl_a_leading_dash_hostile_name_and_blocking_3_the_live_index_matches_the_new_tip_afterward` | ported, the same two source commits (`keep.md`, then the hostile `--stdin.md`) through a provider whose work tree is the mirror and whose resolver is the path's value, as the Kotlin helper call builds it; the bundle put in the bucket, `keep.md` seeded as the only authority, then restore, strict hydrate and reconcile. The HEAD tree read through the oracle is exactly `keep.md`, and `git status --porcelain` trims to empty; that read uses raw hermetic git outside the executor where Kotlin used the executor, since the oracle reads no worktree |
| frameworks/git/GitBundleDrShipTest.kt | cadence: recordCommit ships on the FIRST commit, defers 2..19, ships at the 20-commit threshold (resetting the pending alarm), and the 300s debounce alarm path never throws | `git_bundle_dr_core::cadence_record_commit_ships_on_the_first_commit_defers_2_19_ships_at_the_20_commit_threshold_resetting_the_pending_alarm_and_the_300s_debounce_alarm_path_never_throws` | ported over a seed commit with a fake alarm recording every schedule: the first commit is due with nothing scheduled; after `ship_best_effort`, commits 2 to 19 defer with exactly one schedule of 300000 ms; the 19th deferred commit schedules nothing more, where Kotlin compared the stored action's identity (one schedule in all is the same observation); the 20th is due; running the captured action does not panic. Rust then closes the DR, so the ship that action dispatched is joined before the fixture is removed |

Rust-only tests:

- `git_bundle_dr_core::a_panicking_bundle_fetch_deletes_the_tmp_bundle_and_refuses_the_boot_with_the_panic_text`: a
  bucket client that panics on the bundle GET, over a mirror without `.git` and a stale `tmp/history.bundle`. `restore`
  returns `GitBundleDrError::BootRefusal` reading exactly `object storage self-check failed: simulated transport panic.
  Check the endpoint, bucket, credentials, and this host's clock (SigV4); never disable certificate validation to fix
  this.`, the stale tmp bundle is gone and no `.git` was created.
- `git_bundle_dr_core::a_failing_reconcile_resolver_propagates_with_the_temp_index_deleted_and_the_sentinel_kept`: a
  committed mirror with the restore-pending sentinel present restores to its HEAD; after strict hydrate, a resolver
  refusing with "object history callbacks are not armed" makes `reconcile_boot_commit` return
  `GitBundleDrError::RepoPath` with exactly that text, HEAD unmoved, the sentinel kept and no `idx-*` left in git-home.
- `git_bundle_dr_core::a_landed_reconcile_commit_ships_the_refreshed_bundle_before_reconcile_returns`: a bundle tip of
  `keep.md` and `drop.md` against an authority of `keep.md` alone; `reconcile_boot_commit` lands the reconcile commit,
  logs the INFO `boot reconcile committed; shipping the refreshed DR bundle synchronously before serving (a slow upload
  here is not a hang)` and makes exactly one streamed bundle upload before it returns, and the bucket's bundle lists the
  new HEAD, whose message is `reconcile: bucket state at boot`.
- `git_bundle_dr_core::close_joins_an_in_flight_scheduled_ship_and_a_later_commit_is_not_dispatched`: a scheduled ship
  started on the production worker (wrapped to count submissions and flag a job's end) is held on the `ship` lock; close,
  on another thread, has not returned 300 ms later and the job has not ended; after the lock is released close returns
  `Ok` only once the job ended. Then `SHIP_COMMIT_THRESHOLD` (20) `on_commit_async` calls, which would reach the
  threshold on an open DR, submit nothing (one submission in all), and `record_commit` answers false. No upload count is
  asserted.
- `git_bundle_dr_core::an_alarm_action_that_runs_after_close_dispatches_no_ship`: after a shipped first commit, the
  second commit's debounce action is captured; the DR is closed; running the action then submits nothing.
- `git_bundle_dr_core::a_panicking_log_subscriber_on_a_failed_ship_still_releases_the_reservation_and_arms_the_retry`: a
  ship over a mirror with no repository fails, and a subscriber that panics on any warning panics on its failure
  WARN; the retry is still scheduled (one accepted action) and the next `record_commit` is due, so the reservation was
  released.
- Refused alarm schedules (owner ruling R4-A2, "Disarm and log"), each with a fake alarm and a WARN capture:
  `a_refused_debounce_schedule_on_a_commit_disarms_and_logs_so_the_next_commit_schedules_again` (after a shipped first
  commit, a refused debounce schedule, then the next commit schedules again: two schedules, one accepted, one WARN);
  `a_refused_retry_schedule_after_a_rejected_dispatch_disarms_and_logs_so_the_next_commit_schedules_again` (a shut-down
  `ShipThread` refuses the first commit's ship, the reservation is released and the retry schedule refused, then the
  next commit schedules again; the rejection WARN, with `the bundle ship thread is shut down` as its error, precedes the
  scheduling WARN); and
  `a_refused_retry_schedule_after_a_failed_ship_disarms_and_logs_and_an_earlier_debounce_action_still_ships` (a threshold
  ship fails on a refused connection and its retry schedule is refused; the WARNs are `bundle ship failed (simulated
  connection refusal); the next commit or cadence tick retries` and the scheduling WARN; the next commit schedules again;
  the debounce action accepted before the refusal then runs and its ship uploads once, counted after joining the worker
  itself, so the count does not depend on what close does). Under Kotlin's order the next commit schedules nothing.
- `git_bundle_dr::tests::ship_thread_runs_jobs_in_order_on_its_named_thread_under_the_builders_dispatcher`,
  `ship_thread_refuses_jobs_after_shutdown_and_terminates_only_when_its_running_job_ends` and
  `ship_thread_join_returns_a_panicking_jobs_text` pin the production worker: submission order, the thread name, the
  builder's dispatcher, the refusal after shutdown, the timed termination query before and after a held job ends (and at
  once for a worker that never started), and a panicking job's text from `join`.

Kotlin throws where `restore` and `reconcile_boot_commit` return `GitBundleDrError`. Application.kt:671-697 catches every
failure of the restore, hydrate and reconcile block, logs `serve object hydrate or bundle restore failed` and refuses
`serve: <message>`; each variant shows the Kotlin message unchanged. `MirrorUnreadable` is
`GitMirrorUnreadableException`; `BootRefusal` the object store's boot refusal for a fetch `Err` or panic; `Git` a failed
step, `git <step> failed (exit N): ...`, including a step whose stdout held no SHA (`no SHA parsed from: <stdout>`);
`Io` creating tmp, git-home or the mirror, writing or clearing the sentinel, the fallback delete of a `.git` that could
not be renamed aside, or reading a mirror file; `Store` enumerating the hydrated mirror; `RepoPath` the resolver; and
`Glob` the husk listing's glob, a constant that always compiles. The restore fetch runs under `catch_unwind`: an `Err`
or a panic deletes the tmp bundle and becomes the boot refusal, with a panic's text as the cause.

`ship` returns `Io` (creating tmp, deleting a stale lock file), `Git` (`bundle create`) or `Transfer` (the upload's
`ClientError`). `ship_best_effort` contains the ship's `Err` or panic, as Kotlin's catch did: the failure is counted
and logged as WARN `bundle ship failed (<cause>); the next commit or cadence tick retries`, or from the fifth in a row
ERROR `bundle ship failed <n> times in a row (<cause>); the DR bundle is stale until a ship succeeds`, with the error
chain as its `error` field. A drop guard then releases the reservation and re-arms one retry on every way out, a panic
from a log subscriber included, as Kotlin's `finally` did. A refused dispatch logs WARN `bundle
ship dispatch rejected (shutting down?); the graceful-shutdown flush covers the latest state`. `close` returns the
alarm's close failure as the primary and a join failure, worker panic or classification panic as the primary or the next
secondary (the close section below). The composition (wave 8) registers `close` with the resource owner, which records
the failure for the DR's teardown phase, as Kotlin's owner recorded the thrown primary.

Differences:
- Allocation failure aborts the process (owner ruling R4-A3, accept the abort). The JVM server turned an
  `OutOfMemoryError` in the bundle fetch into the boot refusal and rethrew any other JVM `Error`, which has no Rust input.
- The rename-aside checks for an existing target without following links and then renames, as the JVM's non-replacing
  move does, because `std::fs::rename` replaces; a failed rename warns and deletes, as in Kotlin. Deletes follow the JVM
  helpers: the recursive delete (a `.git`, a husk) removes a directory tree or any other entry by itself, never
  following a link, and delete-if-exists (the sentinel, the tmp bundle) removes a file, a link or an empty directory.
  The reconcile's temp index also goes through delete-if-exists where Kotlin used the recursive delete; the outcome is
  the same, because git always writes the index as a file. Kotlin's recursive delete attempts every entry and reports
  all failures, while `remove_dir_all` stops at the first; either leaves a partial delete and the same warning or
  error.
- A git-home path that is not UTF-8 cannot name a temp index in the executor's text environment and is `Io` with
  `InvalidInput`, worded as the provider's commit words it; Kotlin cannot reach it.
- A refused alarm schedule (owner ruling R4-A2, "Disarm and log") leaves the cadence disarmed and logs WARN `could not
  schedule the next bundle ship; the next commit schedules it again`, with the refusal as its `error` field, at all
  three schedule sites: the commit's debounce, the retry after a refused dispatch and the retry after a ship. Kotlin set
  `armed` before scheduling and threw the refusal to its caller with `armed` still set.
- A ship that fails by running out of memory aborts the process (R4-A3); Kotlin contained it and re-armed. Kotlin's
  rethrow of any other JVM `Error` from a ship has no Rust input: a panic is contained like an ordinary failure.
- Before each `bundle create`, the ship deletes a stale `history.bundle.lock` beside the tmp bundle under the `ship`
  lock: a `bundle create` killed mid-run leaves it, and every later create would refuse to start. Kotlin had no such
  step.
- The production ship worker starts its thread with the first job, as the JVM's single-thread executor did, and logs
  through the tracing dispatcher captured when it was built. A job that panics ends the worker; later submissions are
  refused (the JVM pool would have started a replacement thread). `ship_best_effort` contains a panic from its ship, so
  a production job panics only when logging its failure does (a panicking log subscriber), and its drop guard has
  settled the reservation and the retry by then.
- `close` marks the DR closed, closes the alarm, drains the ship worker through its two graces, the stop and an
  unbounded join, classifies the mirror and runs the final flush; "Git bundle DR: close" below has each step.

Mutation (`evidence-gitdr-core/red-classify-needed-single-revision-unreadable-final.log`, on the cadence-and-ship
tree, every plainbase-git and plainbase-testkit target with `--no-fail-fast`): dropping "Needed a single revision" from the
definitive signatures, so that stderr classifies as unreadable, made only
`git_bundle_dr::tests::classify_exit_128_needed_a_single_revision_unborn_head_is_definitively_incomplete` fail; 92
other crate tests (one more is ignored), the 12 `git_bundle_dr_core` tests and every other target passed. The same
mutation on the restore-and-reconcile tree (`red-classify-needed-single-revision-unreadable.log`) failed the same single
test. A second probe on that tree (`red-reconcile-temp-index-kept.log`, the `git_bundle_dr_core` target) kept the
reconcile's temp index instead of deleting it, and only the failing-resolver test failed, naming the leftover `idx-*`.
Each restored by editing to the exact bytes.

Mutations for the cadence and ship, each restored by editing to the exact bytes:
- `red-a2-armed-kept-after-refused-schedule.log` (every plainbase-git and plainbase-testkit target; bound to an earlier
  tree whose `arm` was the same): Kotlin's order, setting `armed` before scheduling and keeping it after a refusal,
  made exactly the three refused-schedule tests fail (one schedule where two were expected, two where three were); the
  other 9 `git_bundle_dr_core` tests, the 93 crate tests (one more ignored) and every other target passed.
- `red-reconcile-commit-not-shipped.log` (the `git_bundle_dr_core` target; bound to the same earlier tree): dropping
  `on_commit` after a landed reconcile commit, the INFO kept, made only the reconcile-ship test fail (zero uploads where
  one was expected).
- `red-close-skips-ship-join-final.log` (the `git_bundle_dr_core` target, on the cadence-and-ship tree before the
  closed-state tests below were added): stopping the ship worker without joining it made only the close-joins test fail
  (`close returned while the scheduled ship was still running`).
- `red-record-commit-ignores-closed.log` (the `git_bundle_dr_core` target): dropping `record_commit`'s closed check
  made only the close-joins test fail, with two submissions where one was expected.
- `red-close-never-marks-closed.log` (the same target): dropping close's write of the closed flag made exactly the
  close-joins test and the alarm-after-close test fail.
- `red-on-alarm-ignores-closed.log` (the same target): dropping `on_alarm`'s closed check made only the alarm-after-close
  test fail, with one submission where none was expected.
- `red-ship-settled-after-logging.log` (the same target): settling the ship after its failure log instead of through
  the drop guard made only the panicking-subscriber test fail (no retry scheduled).

## Git history provider: reads, startup gate and the history port

`GitCliHistoryProvider::with_object_mode`; the inherent `last_commits`, `log`, `diff`, `current_head`, `is_ancestor`,
`deleted_in`, `head_blobs`, `blob_id` and `gate_check`; and `impl HistoryProvider`, which delegates to the inherent
methods (`commit` wrapped in `Some`, `commit_changes` in `Ok`), so the earlier test files compile unchanged. The tests
are in `tests/provider_reads.rs`; commits are read back through the raw-git oracle. Each git stand-in is a fixture under
`tests/fixtures/provider_reads/` holding Kotlin's inline script, with Kotlin's interpolated values passed as
single-quoted shell variables after an exported PATH (the executor clears the child's environment, so the stand-in's
own `git` would otherwise be `/bin/sh`'s default, on macOS the system git), written by the shared child-shell
`install_script` so a concurrent fork cannot hold a writable descriptor and fail the exec with ETXTBSY. They live in the test's
git-home, removed on drop, where Kotlin deleted temp files in `finally`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitCliHistoryProviderTest.kt | a transient object format probe failure is retried by a later blob id | `provider_reads::a_transient_object_format_probe_failure_is_retried_by_a_later_blob_id` | ported, the same stand-in (`object-format-retry.sh`: the first `--show-object-format` call leaves the marker in the work tree and exits 128, every call runs real git with `-C <root>`), `init` through it and the same bytes: the first `blob_id` is `None`, the second is not. Beyond Kotlin, the marker exists after the first call, so that probe ran and failed |
| frameworks/git/GitCliHistoryProviderTest.kt | log returns the file's commits newest-first, one record per commit (JGit oracle) | `provider_reads::log_returns_the_files_commits_newest_first_one_record_per_commit_jgit_oracle` | ported, three saves `version 0` to `version 2`; three entries whose SHAs equal the oracle's HEAD walk, in order |
| frameworks/git/GitCliHistoryProviderTest.kt | log of an unborn repo is empty | `provider_reads::log_of_an_unborn_repo_is_empty` | ported, `init`, then `log` of `docs/page.md` is empty |
| frameworks/git/GitCliHistoryProviderTest.kt | log surfaces an operational git failure instead of returning empty | `provider_reads::log_surfaces_an_operational_git_failure_instead_of_returning_empty` | ported, the same stand-in (`fatal-subcommand.sh`: `log` prints `fatal: unable to read tree object` and exits 128, other calls run real git) over an empty work tree. Where Kotlin asserts `shouldThrow<GitCommandException>`, the error is `HistoryError::Command` whose source is exactly `GitError::Command { step: "log", exit_code: 128, stderr: "fatal: unable to read tree object\n" }` |
| frameworks/git/GitHistoryReadNativeSmokeTest.kt | log and diff round-trip through GitCliHistoryProvider in the native image | `provider_reads::log_and_diff_round_trip_through_git_cli_history_provider_in_the_native_image` | ported as an ordinary test, the provider built with the constructor (the default identity, the 1780272000 clock, a no-op maintenance hook): two saves; two log entries, the first of which is HEAD (read through the oracle where Kotlin ran `rev-parse HEAD` through the executor), and the diff from the older to the newer contains `-first line` and `+second line` |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with a too-old git fails the gate with an actionable upgrade message | `provider_reads::git_mode_on_with_a_too_old_git_fails_the_gate_with_an_actionable_upgrade_message` | ported, the same stand-in (`too-old-git.sh`, banner `git version 2.25.1`) and no `.git`: `HistoryError::Other` holding `GitError::Unavailable` whose message contains `2.31`, `2.25` and `PLAINBASE_GIT_ENABLED=false`. Beyond Kotlin, the whole message equals Kotlin's text |
| frameworks/git/GitAbsenceOracleNativeTest.kt | deletedIn - git rm shows D, a plain git mv shows ONLY the old md path, non-md deletions are dropped | `provider_reads::deleted_in_git_rm_shows_d_a_plain_git_mv_shows_only_the_old_md_path_non_md_deletions_are_dropped` | ported as an ordinary test, the same files, `rm`, `mv`, `add -A` and pinned-identity commits through the executor: `{guides/a.md}` (`note.txt` dropped), then `{guides/keep.md}`. The provider's git-home is the executor's home where Kotlin passed a second temp directory, which `deleted_in` never reads |
| frameworks/git/DiscussionGitCommitNativeTest.kt | headBlobsListsCommittedFilesAndVerifiesAnUnbornHead | `provider_reads::head_blobs_lists_committed_files_and_verifies_an_unborn_head` | ported as an ordinary test, the harness provider (the same identity, clock and no-op maintenance as Kotlin's `nativeProvider`): after `prepare`, the unborn HEAD answers an empty map for the discussion directory; after committing `discussion.md` under it, one blob, keyed by that path |

Rust-only tests:

- `provider_reads::a_failing_resolver_and_a_panicking_resolver_each_answer_none_with_no_git_process_started`: over a
  born repository and a stand-in that records every call (`recording-git.sh`), the default resolver's `head_blobs` of
  `docs` answers one blob and records calls (the control); then a resolver answering "object history callbacks are not
  armed" and one that panics each answer `None` with nothing recorded.
- `provider_reads::the_history_port_reaches_the_providers_own_commit_and_reads`: through `&dyn HistoryProvider`,
  `enabled` is true, `commit` answers the commit, `log` equals it, `current_head` is its SHA, `head_blobs` answers one
  blob and `blob_id` equals the committed blob's id read through the oracle (`HEAD:docs/page.md`); the last two would be
  the port's `None` defaults if the impl missed them.
- `provider_reads::a_commit_dated_past_the_year_9999_is_listed_with_its_times_clamped_to_the_last_whole_second`: a
  porcelain commit with `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE` `@253402300800 +0000` (the oracle reads both stored
  times as 253402300800, the control); `log` lists that one commit, HEAD's SHA and message, with both times
  9999-12-31T23:59:59Z. No below-range case: git 2.54.0 refuses `@-377705116801 +0000` with `fatal: invalid date
  format` (`probe-negative-epoch-refused.log`).
- `git_cli_history_provider::tests::a_commit_time_outside_the_representable_years_is_clamped_to_the_nearest_whole_second`:
  the parser alone, since no committed history reaches the lower bound: 253402300799, 253402300800 and `i64::MAX`
  give 9999-12-31T23:59:59Z; -377705116800, -377705116801 and `i64::MIN` give -9999-01-01T00:00:00Z; one past
  `i64::MAX` stays `OutputNotUnderstood` with the unreadable-time message.

What each read returns, and where its callers catch it:

- `last_commits`, `log`, `diff`: a resolver failure is `HistoryError::Other` with the resolver's message, before any git
  process. A failed `git log` whose stderr carries an unborn-HEAD signature is empty; any other is `HistoryError::Command`
  (`git log failed (exit N): ...`, or `git lastCommits failed ...` for the batched read, Kotlin's step names). A diff over
  a ref git cannot resolve is `HistoryError::Command` whose source is `GitError::UnknownRevision` (the history routes'
  404), any other failed diff `GitError::Command` (500). An unreadable commit time fails the whole read as
  `HistoryError::Other` (`GitError::OutputNotUnderstood`), as Kotlin's `toLong` throw did; `last_commits` parses every
  record of a walk before using any. The Kotlin callers that catch these are the trait's documented consumers:
  IndexSourceReader and `RootLossClassifier.guarding` (IndexBuilder, GuardedReadFacade) re-probe `Command` and `Io` and
  pass `Other` on; HistoryRoutes finds the unknown revision in the source chain.
- `current_head`, `is_ancestor`, `deleted_in`: `None` or false on any failure, under `-c core.useReplaceRefs=false`.
- `head_blobs` (a containment site): empty dirs answer an empty map; every dir resolves inside one `catch_unwind` before
  git runs, and a resolver `Err` or panic answers `None`, so discussion boot keeps tombstones and skips reconciliation.
  Any listing entry that cannot be fully understood answers `None`; a failed `ls-tree` is a verified empty tree only
  when `symbolic-ref -q HEAD` names a `refs/heads/` branch that `for-each-ref` does not list.
- `blob_id`: `None` when the object-format probe fails or names neither sha1 nor sha256; only a successful probe is
  cached, under a poison-tolerant mutex held across the probe as Kotlin's `synchronized` was.
- `gate_check`: the four refusals (no binary, unreadable banner, a version below 2.31, an inaccessible repository outside
  object mode) and the claimed-repository guard's refusal are `GitError::Unavailable` with Kotlin's text, reaching the
  port as `HistoryError::Other`; Application turns them into a refused root gate verdict.
- Kotlin's catch arms around `exec.run` in `headBlobs` and the object-format probe have no Rust input: the executor
  returns a `GitResult`.

A commit time outside the years -9999..9999 (owner ruling R4-B5, 2026-11-25, "Clamp the date"): `commit_from` keeps the
commit and clamps the time to `time`'s range at whole seconds, 9999-12-31T23:59:59Z above and -9999-01-01T00:00:00Z
below, with no feature change. Every reader of the shared parser gets it: `log`, `last_commits`, `show`, so `commit`'s
no-op return over such a HEAD and `commit_changes`' hydration list the commit instead of failing. A time that does not
fit an i64 stays the parse failure (`HistoryError::Other`), as Kotlin's `toLong` threw. Client-visible difference: Kotlin
returns the real instant (kotlin-stdlib 2.4.20's `Instant.fromEpochSeconds` clamps only near its own bounds, about a
billion years), so a commit dated in the year 10000 or later shows as 9999-12-31T23:59:59Z here. Git 2.54.0 accepts such
a time (`GIT_AUTHOR_DATE='@253402300800 +0000'` commits, and `log --format=%at` prints `253402300800`); it refuses a
negative epoch date, so only the upper clamp is reachable through git's own date parser.

Mutation (the RED floor): returning empty for every non-zero `log` exit failed only
`log_surfaces_an_operational_git_failure_instead_of_returning_empty` (the expected error came back as an empty list);
`log_of_an_unborn_repo_is_empty` and the other eight tests then in the file passed (`red-log-nonzero-exit-empty.log`), and
across the whole crate that test was the only failure (`red-log-nonzero-exit-empty-crate.log`). Restored by editing to
the exact bytes (the file's SHA-256 matched before and after). A second probe, resolving `head_blobs`' dirs without
catching the unwind, failed only `a_failing_resolver_and_a_panicking_resolver_each_answer_none_with_no_git_process_started`
with the resolver's panic (`red-head-blobs-uncaught-resolver-panic.log`); restored to the same bytes. With the clamp
removed (the earlier out-of-range refusal put back), exactly two tests in the crate failed
(`red-commit-time-unclamped.log`): `a_commit_dated_past_the_year_9999_is_listed_with_its_times_clamped_to_the_last_whole_second`,
whose `log` returned `Other` (`git printed a commit time outside the supported range: 253402300800`), and the parser
bound test, whose first out-of-range case got that error; restored to the exact bytes (SHA-256 matched).

## Git bundle DR: restore truth table, bucket refusals and partial `.git` clears

Tests only, in plainbase-testkit `tests/git_bundle_dr_restore.rs` over the shared `tests/support/git_dr.rs` helpers
(`provider_for`, `bundle_dr_for`, `bundle_dr_ports`, `husk_dirs`, `put_source_bundle`) and `git_repo::DataDirHarness`,
Kotlin's `withHarness`. Git state is read through the raw-git oracle where Kotlin read it through the executor;
setup Git (`init`, `write-tree`, `commit-tree`, `update-ref`, `bundle create`) stays on the executor, as in Kotlin.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitBundleDrShipTest.kt | 2b truth table: complete .git + no sentinel => NOT_RESTORED (warm restart), no GET issued | `git_bundle_dr_restore::_2b_truth_table_complete_git_no_sentinel_not_restored_warm_restart_no_get_issued` | ported, one provider commit of `a.md` with `v1` in the mirror; `restore` returns `Restored::NOT_RESTORED` and the fake bucket saw zero GETs |
| frameworks/git/GitBundleDrShipTest.kt | 2b truth table: complete .git + sentinel present => RESTORED(tip=HEAD), no GET (reconcile merely owed) | `git_bundle_dr_restore::_2b_truth_table_complete_git_sentinel_present_restored_tip_head_no_get_reconcile_merely_owed` | ported, the same commit plus an empty restore-pending sentinel; `restore` is restored with the oracle's HEAD as its tip, and zero GETs |
| frameworks/git/GitBundleDrShipTest.kt | 2b truth table: incomplete/absent .git + a 404 bucket clears a STALE sentinel and returns NOT_RESTORED | `git_bundle_dr_restore::_2b_truth_table_incomplete_absent_git_a_404_bucket_clears_a_stale_sentinel_and_returns_not_restored` | ported, no `.git`, an empty bucket and a stale sentinel; `NOT_RESTORED` and the sentinel is gone. Seen red when the 404 branch keeps the sentinel (below) |
| frameworks/git/GitBundleDrShipTest.kt | 2b truth table: incomplete/absent .git + a present bundle performs init -> fetch -> retarget -> reset; tmp bundle cleaned up | `git_bundle_dr_restore::_2b_truth_table_incomplete_absent_git_a_present_bundle_performs_init_fetch_retarget_reset_tmp_bundle_cleaned_up` | ported, a source repository commits `history.md` (`from the bundle`) through `provider_for` with the path's own value as resolver, as the Kotlin helper call builds it, and its `bundle create --all` is put in the bucket. `restore` is restored with a tip, `tmp/history.bundle` is gone, the sentinel is present and the oracle resolves `HEAD^{commit}`. The source build is the shared `git_dr::put_source_bundle`, which the core suite also uses, where Kotlin wrote it inline in the test body |
| frameworks/git/GitBundleDrShipTest.kt | HOLE C / R16 (confirm fix): a non-404 bundle GET connect-refusal aborts the restore with the SAME operator-actionable refusal object hydrate/LIST uses, not a raw exception; no repo is init'd | `git_bundle_dr_restore::hole_c_r16_confirm_fix_a_non_404_bundle_get_connect_refusal_aborts_the_restore_with_the_same_operator_actionable_refusal_object_hydrate_list_uses_not_a_raw_exception_no_repo_is_init_d` | ported, the fake bucket refuses connections; `restore` returns `GitBundleDrError::BootRefusal` whose message contains `unreachable`, and the mirror has no `.git` |
| frameworks/git/GitBundleDrShipTest.kt | HOLE C / R16 (confirm fix): a non-404 bundle GET TLS/signature rejection aborts the restore naming the TLS cause specifically, never disable certificate validation; no repo is init'd | `git_bundle_dr_restore::hole_c_r16_confirm_fix_a_non_404_bundle_get_tls_signature_rejection_aborts_the_restore_naming_the_tls_cause_specifically_never_disable_certificate_validation_no_repo_is_init_d` | ported, the fake bucket rejects TLS; `GitBundleDrError::BootRefusal` whose message contains `object storage TLS self-check failed` (beyond Kotlin's `TLS`, which the generic refusal would also match through the cause text) and `never disable certificate validation`, and no `.git`; seen red with TLS failures routed to the generic refusal (`red-tls-refusal-routed-generic.log`) |
| frameworks/git/GitBundleDrShipTest.kt | husk fix: an UNBORN/EMPTY .git (freshly init'd by prepare(), nothing ever committed, bundle 404) is DELETED outright, not renamed aside | `git_bundle_dr_restore::husk_fix_an_unborn_empty_git_freshly_init_d_by_prepare_nothing_ever_committed_bundle_404_is_deleted_outright_not_renamed_aside` | ported, `init` through the executor and an empty bucket; `NOT_RESTORED`, no `.git` and no husk directory |
| frameworks/git/GitBundleDrShipTest.kt | husk fix: a .git carrying a real ref/commit (crash-mid-fetch after ONE branch landed, HEAD still unborn) still takes the preserve/rename-aside path | `git_bundle_dr_restore::husk_fix_a_git_carrying_a_real_ref_commit_crash_mid_fetch_after_one_branch_landed_head_still_unborn_still_takes_the_preserve_rename_aside_path` | ported, `init`, the empty tree's `commit-tree` with message `partial fetch landed this branch` under the test identity at the fixed clock (`GitPlumbing::write_tree`, `identity_env` and `commit_tree`, the same argv Kotlin ran), then `update-ref refs/heads/other`; `NOT_RESTORED`, no `.git` and exactly one husk directory |
| frameworks/git/GitBundleDrGitStateTest.kt | gitState(): a real unborn-HEAD freshly-init'd repo classifies DEFINITIVELY_INCOMPLETE | `git_bundle_dr_restore::git_state_a_real_unborn_head_freshly_init_d_repo_classifies_definitively_incomplete` | ported, `init` through the executor, then `git_state` is `GitState::DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrGitStateTest.kt | gitState(): a real crash-mid-fetch partial .git (HEAD only, no objects) classifies DEFINITIVELY_INCOMPLETE | `git_bundle_dr_restore::git_state_a_real_crash_mid_fetch_partial_git_head_only_no_objects_classifies_definitively_incomplete` | ported, a `.git` holding only `HEAD` (`ref: refs/heads/main\n`), then `GitState::DefinitivelyIncomplete` |
| frameworks/git/GitBundleDrNativeTest.kt | husk reap C - an absent mirrorRoot with an empty bucket restores nothing and never throws (D1 boot-safety) | `git_bundle_dr_restore::husk_reap_c_an_absent_mirror_root_with_an_empty_bucket_restores_nothing_and_never_throws_d1_boot_safety` | ported as an ordinary test: the DR's mirror root and executor work tree name a never-created child of a fresh temp directory and its sentinel sits beside it; the mirror is asserted absent, then `restore` returns `Ok(NOT_RESTORED)`. Kotlin's own in-memory bucket client becomes the hybrid fixture's empty bucket, whose store mirror exists; a 404 restore never reads that mirror |

Mutation (the RED floor, `evidence-gitdr-restore-t/red-stale-sentinel-kept-on-404.log`, every plainbase-git and
plainbase-testkit target with `--no-fail-fast`): deleting `restore`'s sentinel clear in its 404 branch made exactly one
test fail, `_2b_truth_table_incomplete_absent_git_a_404_bucket_clears_a_stale_sentinel_and_returns_not_restored`
(`!harness.sentinel_path.exists()`). The other 10 tests of this file, the 14 `git_bundle_dr_core` tests, the 94 crate
tests (one more ignored) and every other target passed. Restored by editing to the exact bytes (the file's SHA-256
matched before and after).

## Git bundle DR: ship and lifecycle tests

In plainbase-testkit `tests/git_bundle_dr_ship.rs`, over `tests/support/git_dr.rs` and `tests/support/log_capture.rs`.
GitBundleDrShipLifecycleTest's `withLifecycleHarness` is `with_lifecycle_harness` (the hybrid mirror without `.git`, the
DR's default alarm and a capturing ship worker), and its `CapturingExecutorService` is `CapturingDispatcher`: it keeps
submitted jobs without running them and, once shut down, refuses every submit with `captured executor is shut down` and
counts the refusals. A captured job holds the DR, which holds the worker, so the harness drops the captured jobs after
the test body. Debounce and retry schedules are recorded by the testkit's `ManualAlarm`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitBundleDrShipTest.kt | ship-vs-commit exclusion: concurrent commits and ships sharing one GitRepoLocks never corrupt the repo (real git fsck, not a mock) | `git_bundle_dr_ship::ship_vs_commit_exclusion_concurrent_commits_and_ships_sharing_one_git_repo_locks_never_corrupt_the_repo_real_git_fsck_not_a_mock` | ported: one `GitRepoLocks` shared by the provider (`with_repo_write_lock`) and the DR, a seed commit, then one thread making 20 commits (`race<i>.md` with `v<i>`) and four threads each calling `ship` five times, every outcome ignored as Kotlin's `runCatching` did; `fsck --no-progress` then succeeds. The fsck runs through raw hermetic git outside the executor where Kotlin used the executor, since the oracle has no fsck. Scoped threads join without Kotlin's 20 s bound |
| frameworks/git/GitBundleDrShipTest.kt | best-effort shipping contains an out-of-memory transfer failure and schedules one retry | not applicable | its only input is an `OutOfMemoryError` thrown by the fake client. Owner ruling R4-A3, "Accept the abort": "Running out of memory aborts the process on both bundle paths (D3 standing question 1's default); GitBundleDrShipTest:348, whose only input is an injected OOM, is not applicable." The retry and tmp-bundle cleanup it observed are pinned on an ordinary transfer failure (Rust-only test below) |
| frameworks/git/GitBundleDrShipLifecycleTest.kt | R2: onAlarm reserves-and-dispatches atomically - a second onAlarm while one is reserved dispatches NO second worker | `git_bundle_dr_ship::r2_on_alarm_reserves_and_dispatches_atomically_a_second_on_alarm_while_one_is_reserved_dispatches_no_second_worker` | ported over `with_lifecycle_harness`: the first `on_alarm` reserves and leaves one captured job, the second, with that reservation still held, captures nothing more |
| frameworks/git/GitBundleDrShipLifecycleTest.kt | R2: a rejected dispatch RELEASES the reservation so the cadence cannot wedge with shipInFlight stuck true | `git_bundle_dr_ship::r2_a_rejected_dispatch_releases_the_reservation_so_the_cadence_cannot_wedge_with_ship_in_flight_stuck_true` | ported over `with_lifecycle_harness`: the capturing worker is shut down, then two `on_alarm` calls make two refused attempts, so the first refusal released the reservation |
| frameworks/git/GitBundleDrShipLifecycleTest.kt | R1: close() drains and JOINS the owned ship executor before returning (no worker outlives close) | `git_bundle_dr_ship::r1_close_drains_and_joins_the_owned_ship_executor_before_returning_no_worker_outlives_close` | ported: the DR's production `ShipThread`, also held by the test, runs a marker job (signal started, sleep 200 ms, set finished); once it started, `close` returns `Ok` with the job finished, and the worker then refuses a job with `the bundle ship thread is shut down` (Kotlin's `isShutdown`) and reports termination. The mirror has no `.git` (asserted), so no flush could run |

Rust-only tests:

- `git_bundle_dr_ship::an_ordinary_transfer_failure_re_arms_one_retry_and_deletes_the_tmp_bundle`: over a seed commit,
  a refused connection fails the upload; `ship_best_effort` schedules exactly one 300000 ms retry, the tmp bundle is
  gone, one streamed upload was attempted (so `bundle create` succeeded), and the one WARN is `bundle ship failed
  (simulated connection refusal); the next commit or cadence tick retries` with `simulated connection refusal` as its
  error. This is GitBundleDrShipTest:348's observation on an input Rust can contain.
- `git_bundle_dr_ship::a_panicking_ship_releases_the_reservation_and_arms_one_retry`: the fake client panics on the
  upload; `ship_best_effort` returns, logs WARN `bundle ship failed (simulated transport panic); the next commit or
  cadence tick retries` with the panic text as its error, schedules one 300000 ms retry and removes the tmp bundle, and
  the next `record_commit` is due, so the reservation was released.
- `git_bundle_dr_ship::on_commit_async_returns_within_a_bound_while_repo_write_is_held`: with `repo_write` held by the
  test, `on_commit_async` on another thread returns within 5 s and nothing is uploaded while the lock is held; after
  release, joining the worker itself shows exactly one upload, counted before `close`. Production calls this hook from
  a commit that holds `repo_write`, which the ship's `bundle create` also takes and which does not re-enter.
- `git_bundle_dr_ship::reconcile_removes_a_tip_file_present_on_disk_but_absent_from_the_authority`: a committed tip of
  `.hidden.md` and `keep.md`, `.hidden.md` also on the mirror disk, `keep.md` the only authority (the content scan skips
  dot-prefixed entries; both facts asserted after strict hydrate), the sentinel present over a complete `.git`. The
  reconcile commit's tree is exactly `keep.md`, and `.hidden.md` stays on disk with its bytes. Core's leading-dash test
  cannot tell an authority key from a disk-absence key, because its removed file is absent on disk too.
- `git_bundle_dr_ship::a_stale_bundle_lock_is_deleted_and_the_ship_succeeds`: an empty `tmp/history.bundle.lock` before
  a ship over a seed commit; `ship` returns `Ok`, the lock and the tmp bundle are gone, one upload was made and the
  bucket's bundle passes `git bundle verify`.

Mutations, each through `logged.py` and restored by editing to the exact bytes (git_bundle_dr.rs's SHA-256 matched
before and after each):
- The RED floor, `evidence-gitdr-ship-t/red-reservation-kept-after-rejected-dispatch.log` (every plainbase-git and
  plainbase-testkit target, `--no-fail-fast`): dropping `dispatch_ship`'s release of `ship_in_flight` after a refused
  submit made exactly two tests fail: the GitBundleDrShipLifecycleTest:37 port (one refused attempt where two were
  expected) and `git_bundle_dr_core::a_refused_retry_schedule_after_a_rejected_dispatch_disarms_and_logs_so_the_next_commit_schedules_again`
  (one schedule where two were expected: the still-reserved cadence skips the second commit's debounce). The other 8
  ship tests, 13 core tests, 94 crate tests (one more ignored) and every other target passed.
- `red-stale-lock-not-deleted.log` (the ship and core targets): dropping the stale-lock delete made only the stale-lock
  test fail, `bundle create` exiting 128 with git's `Unable to create '.../history.bundle.lock': File exists`.
- `red-reconcile-removes-on-disk-absence.log` (the same targets): keying the remove set on a tip file's absence from
  the mirror disk made only the on-disk reconcile test fail (no reconcile commit landed); core's leading-dash test
  passed.
- `red-on-commit-async-ships-synchronously.log` (the same targets): shipping on the hook's thread instead of
  dispatching made the bounded hook test time out; in core, the refused-retry-after-rejected-dispatch test failed and
  the close-joins test deadlocked on the `ship` lock its own thread holds, so that test binary was stopped with SIGTERM.

## Git bundle DR: native ship and restore, and lost DATA_DIR recovery

The Kotlin native suite GitBundleDrNativeTest (its census `@Test` lines :48, :113, :142, :177, :234) and the object-mode
test of LostDataDirRecoveryTest are in plainbase-testkit `tests/git_bundle_dr_native.rs`. Its `Harness` ports the native
suite's private harness: one boot over a caller-owned mirror root and sentinel path and a bucket shared across boots,
with its own git-home and tmp directories (removed with it, as Kotlin's `close` deleted them), a `LocalContentStore` and
an `ObjectContentStore` over the mirror (binding `https://fake|bucket|`, no key prefix, a 3600 s poll, no dirty paths,
the mirror state under its tmp directory), an executor, a provider built through `ProviderOver` with the mirror's
resolver and the harness's write lock, and a `GitBundleDr` sharing that lock pair. Dropping a harness closes its object
store, as Kotlin's `close` did. It does not use `git_dr::bundle_dr_for`, `bundle_dr_ports` or `provider_for`: the
`HybridFixture` those read always builds its own bucket and keeps its mirror in its own temp tree, while these tests
share one bucket across several mirrors and reuse one mirror across boots. The bucket is the testkit `FakeObjectStore`.
Kotlin's native source set defined its own minimal map-backed client only because it cannot see the JVM test fakes;
LostDataDirRecoveryTest used the JVM `FakeObjectStore` itself. Git state is read through the raw-git oracle. The
executor runs only setup (`config`, `init`, `symbolic-ref`), each asserted to succeed, where Kotlin ignored the result
of `init` and `symbolic-ref`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitBundleDrNativeTest.kt | restore + reconcile recovers content and history after a total DATA_DIR wipe, capturing exactly the divergence | `git_bundle_dr_native::restore_reconcile_recovers_content_and_history_after_a_total_data_dir_wipe_capturing_exactly_the_divergence` | ported: day 1 seeds `page1.md` (`page one\n`), hydrates, commits the mirror's bytes and ships; day 2 seeds `page2.md` with no commit; the mirror is removed and a fresh mirror over the same bucket and sentinel restores (restored, its tip the shipped tip), hydrates strictly, sets the clean filter `tr a-z A-Z` and `*.md filter=evil` in `.gitattributes`, and reconciles. Both pages read back byte for byte from the mirror; HEAD has exactly two commits, its one parent is the shipped tip, its message is `reconcile: bucket state at boot` (Kotlin read the `%s` subject; the oracle reads the whole message, that line and its newline), HEAD resolves to the same id, the committed `page2.md` blob is the bucket bytes, and the sentinel is gone. Kotlin's `rev-list --count HEAD` is the oracle's HEAD commit count |
| frameworks/git/GitBundleDrNativeTest.kt | a crash mid-fetch (a partial dot-git from an earlier interrupted restore) self-heals on the next restore | `git_bundle_dr_native::a_crash_mid_fetch_a_partial_dot_git_from_an_earlier_interrupted_restore_self_heals_on_the_next_restore` | ported: a source mirror ships `page.md` (`content\n`); a fresh mirror whose `.git` holds only `HEAD` (`ref: refs/heads/main\n`) restores (restored) and `HEAD^{commit}` resolves |
| frameworks/git/GitBundleDrNativeTest.kt | a crash between restore and reconcile is recovered via the FORK-2 sentinel on the next boot | `git_bundle_dr_native::a_crash_between_restore_and_reconcile_is_recovered_via_the_fork_2_sentinel_on_the_next_boot` | ported: the source ships `page.md`; boot 1 restores (restored) and its harness is dropped before any reconcile, leaving the sentinel; boot 2 over the same mirror and sentinel restores again (restored, the same tip), hydrates strictly and reconciles, and the sentinel is gone |
| frameworks/git/GitBundleDrNativeTest.kt | husk reap A - the rename-aside mints a husk and the reap keeps only the newest HUSK_KEEP_COUNT | `git_bundle_dr_native::husk_reap_a_the_rename_aside_mints_a_husk_and_the_reap_keeps_only_the_newest_husk_keep_count` | ported: the source ships `page1.md`; the fresh mirror holds husks at epochs 1000, 2000, 3000 and 4000 ms and a `.git.pre-restore-not-an-epoch` sibling, each with a marker file; `seed.md` is written, `git init` runs, the provider commits `seed.md` (`x\n`) and HEAD is retargeted to `refs/heads/unborn`. Restore is restored with a resolvable `HEAD^{commit}`; exactly one husk starts with `.git.pre-restore-1780272000000-` and holds `HEAD`; 4000 and 3000 remain, 2000 and 1000 are gone, and the sibling remains. Kotlin named each seeded husk with a random UUID; testkit has no `uuid` dependency, so each name carries fixed UUID text of the minted shape (`00000000-0000-4000-8000-` and the epoch in 12 digits), which the reap matches by shape and orders by epoch. The prefix is a test literal, as in Kotlin; the listing is `git_dr::husk_dirs` |
| frameworks/git/GitBundleDrNativeTest.kt | husk reap B - the absent-git clear-branch bounds legacy husks even when none are minted | `git_bundle_dr_native::husk_reap_b_the_absent_git_clear_branch_bounds_legacy_husks_even_when_none_are_minted` | ported: the source ships `page.md`; the fresh mirror holds the same four husks and no `.git`; restore is restored; 4000, 3000 and 2000 remain and 1000 is gone. Beyond the JVM test, a `.git.pre-restore-5000-not-a-uuid` sibling (a newer-looking epoch with no UUID after it) is also seeded and survives with its marker, which observes the UUID half of the reap's shape check: with only the digits checked it counts as the newest husk and 2000 is reaped (`evidence-gitdr-native-t/red-reap-uuid-shape-unchecked.log`) |
| frameworks/cli/LostDataDirRecoveryTest.kt | object mode + git.enabled: a lost DATA_DIR recovers commit-grained history via the bundle DR restore | `git_bundle_dr_native::object_mode_git_enabled_a_lost_data_dir_recovers_commit_grained_history_via_the_bundle_dr_restore` | ported over the same harness: mirror A seeds `deploy-guide.md` (`# Deploy Guide\n\nRolling deploy checklist.\n`), hydrates, commits and ships, and its HEAD is read; mirror A, its git-home and tmp are removed. Mirror B over the same bucket and sentinel restores (restored, its tip the shipped tip), hydrates strictly and reconciles: `HEAD^{commit}` resolves, HEAD is the shipped tip, its message is `Update deploy-guide.md` (Kotlin's `%s`), and the mirror reads the page bytes. Kotlin built this provider with no write lock and gave the DR fresh locks, where the harness gives both one lock pair; nothing runs concurrently in this test, so no outcome depends on it |

No Rust-only test; nothing deferred or not applicable.

Mutation (`evidence-gitdr-native-t/red-sentinel-kept-after-reconcile-commit.log`, the `git_bundle_dr_native` and
`git_bundle_dr_core` targets with `--no-fail-fast`): clearing the restore-pending sentinel only after a reconcile that
did not commit made only the wipe-recovery test fail, at its final `!sentinel_path.exists()`; the other 5
`git_bundle_dr_native` tests and the 14 `git_bundle_dr_core` tests passed. The FORK-2 sentinel test and the lost
DATA_DIR test reconcile a tip that matches the bucket, a clean no-op whose clear the mutation keeps; the lost DATA_DIR
test never checks the sentinel, and the husk and mid-fetch tests never reconcile. Restored by editing to the exact bytes
(commit 647f6819 leaves `git_bundle_dr.rs` byte-identical to the base 95194830).

## Git history provider: batched last commits and the diff reads

The batched `last_commits` read and the `log` and `diff` reads over a real `git`, tested in
`tests/provider_last_commits.rs`. Head SHAs are read through the raw-git oracle where Kotlin ran `rev-parse` through the
executor; setup steps (`init`, `add`, porcelain `commit`, `checkout`, `merge`) run through the executor with Kotlin's
identity variables on the commits and the merge. The counting stand-in is
`tests/fixtures/provider_last_commits/counting-git.sh`, Kotlin's inline script: it skips the executor's `-C` and `-c`
pairs and other options, appends `log` to the tally for each `log` call, then runs the real git. The operational diff
failure reuses `tests/fixtures/provider_reads/fatal-subcommand.sh` read-only. Both are written, after an exported PATH and
single-quoted values, by the shared child-shell `install_script` into the test's git-home, removed on drop, where Kotlin
deleted temp files in `finally`. An em dash in a Kotlin test name is written as a colon.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits batches the newest touch per path and returns the right shas (JGit oracle) | `provider_last_commits::last_commits_batches_the_newest_touch_per_path_and_returns_the_right_shas_jgit_oracle` | ported, saves `a1` of `docs/a.md`, `b1` of `docs/b.md`, `a2` of `docs/a.md`: `docs/a.md` maps to the third commit and `docs/b.md` to the second. Like Kotlin, it compares with the returned commits and reads no oracle |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits omits a path that has no commit (caller treats absent as null) | `provider_last_commits::last_commits_omits_a_path_that_has_no_commit_caller_treats_absent_as_null` | ported, one save of `docs/a.md`, then `last_commits` of it and `docs/missing.md`: the key set is exactly `{docs/a.md}` |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits maps ALL paths touched by one commit to that commit (don't stop at the first) | `provider_last_commits::last_commits_maps_all_paths_touched_by_one_commit_to_that_commit_dont_stop_at_the_first` | ported, `init`, `docs/a.md` and `docs/b.md` written, staged by porcelain `add` and committed once: both map to HEAD. The RED floor, below |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits attributes a file last changed by a MERGE via first-parent: MUST-FIX 3 | `provider_last_commits::last_commits_attributes_a_file_last_changed_by_a_merge_via_first_parent_must_fix_3` | ported, the same `base` commit on `main`, `side edit` on `side`, `checkout main` and `merge --no-ff -m "merge side" side`: the `last_commits` entry and the first `log` entry of `docs/page.md` are both the merge (HEAD) |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits issues ONE git log process for a normal batch of paths (not one-per-path) | `provider_last_commits::last_commits_issues_one_git_log_process_for_a_normal_batch_of_paths_not_one_per_path` | ported, the counting stand-in as the executor's binary for the whole test, saves of `docs/a.md`, `docs/b.md`, `docs/c.md`, the tally emptied: one `last_commits` of the three records exactly one `log` call |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits batches a large path set under the argv budget: correct attributions, O(N/batch) walks | `provider_last_commits::last_commits_batches_a_large_path_set_under_the_argv_budget_correct_attributions_o_n_batch_walks` | ported over the counting stand-in: 400 paths `docs/<200 a>/<200 a>/page-N.md` seeded by `add -A` and one porcelain commit, paths 0, 199 and 399 re-touched in their own commits, the tally emptied: the key set is all 400 paths, the three map to their own commits and the rest to the seed commit, and the `log` walks are 2 to 8 inclusive |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits attributes a leading-newline filename in the SECOND name-list slot: P3 | `provider_last_commits::last_commits_attributes_a_leading_newline_filename_in_the_second_name_list_slot_p3` | ported, `\ttab.md` and `\nleadingnl.md` committed together by `add -A` and one porcelain commit: both map to HEAD |
| frameworks/git/GitCliHistoryProviderTest.kt | read paths are literal, not globs: a filename with brackets never matches a sibling (GIT_LITERAL_PATHSPECS) | `provider_last_commits::read_paths_are_literal_not_globs_a_filename_with_brackets_never_matches_a_sibling_git_literal_pathspecs` | ported, a save of `docs/weird1.md`, then two of `docs/weird[1].md`: `last_commits` gives the second bracket commit, `log` exactly the two bracket commits newest first and never the sibling's, and the diff between them contains `-bracket one` and `+bracket two` and not `sibling content` |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits/log/diff use the raw repoPath, not the NFC TreePath.value (r6b) | `provider_last_commits::last_commits_log_diff_use_the_raw_repo_path_not_the_nfc_tree_path_value_r6b` | ported, a resolver answering the NFD `café.md` for every path and a save of the NFC `café.md`: the `last_commits` key set is exactly the NFC path and `log` has one entry. Like Kotlin, it calls no `diff` despite the name |
| frameworks/git/GitCliHistoryProviderTest.kt | diff between two shas yields the unified diff for the path | `provider_last_commits::diff_between_two_shas_yields_the_unified_diff_for_the_path` | ported, saves `first line` and `second line`: the diff from HEAD~1 to HEAD carries those two SHAs as `from` and `to` and contains `-first line` and `+second line` |
| frameworks/git/GitCliHistoryProviderTest.kt | diff of an unknown sha surfaces an UnknownRevisionException (→ route 404), never a silent empty | `provider_last_commits::diff_of_an_unknown_sha_surfaces_an_unknown_revision_exception_route_404_never_a_silent_empty` | ported, one save, then a diff from `deadbeef` to `HEAD`. Where Kotlin asserts `shouldThrow<UnknownRevisionException>`, the error is `HistoryError::Command` whose source is `GitError::UnknownRevision` with step `diff deadbeef..HEAD` and exit 128; git's own stderr is not pinned, since its wording is the installed git's |
| frameworks/git/GitCliHistoryProviderTest.kt | diff surfaces an operational failure as a plain GitCommandException, not UnknownRevisionException: P2 | `provider_last_commits::diff_surfaces_an_operational_failure_as_a_plain_git_command_exception_not_unknown_revision_exception_p2` | ported, `fatal-subcommand.sh` with `diff` and `fatal: unable to read tree object` over an empty, uninitialized work tree, as Kotlin's `withFatalDiffGit`. Where Kotlin asserts a `GitCommandException` that is not an `UnknownRevisionException`, the error is `HistoryError::Command` whose source is exactly `GitError::Command { step: "diff HEAD~1..HEAD", exit_code: 128, stderr: "fatal: unable to read tree object\n" }` |

Mutation (the RED floor): a `break` after the first requested path a commit touched, inside `last_commits`' loop over
that commit's files, failed exactly three tests across the whole crate (`red-stop-at-first-touched-path.log` for this
file, `red-stop-at-first-touched-path-crate.log` for the crate):
`last_commits_maps_all_paths_touched_by_one_commit_to_that_commit_dont_stop_at_the_first` (`docs/a.md` mapped to HEAD,
`docs/b.md` absent), `last_commits_attributes_a_leading_newline_filename_in_the_second_name_list_slot_p3` (the
`\n`-leading path absent) and `last_commits_batches_a_large_path_set_under_the_argv_budget_correct_attributions_o_n_batch_walks`
(the key set short of the 400 paths). No other test in the crate failed; its two ignored tests stayed ignored, as at the
base. Restored by editing to the exact bytes (the file's SHA-256 matched before and after).

## Git history provider: startup gate, failed init, log limit and blob id

Tests only, in `tests/provider_gate.rs`, over the provider the earlier sections port. Each gate refusal is
`HistoryError::Other` holding `GitError::Unavailable` (Kotlin's `GitUnavailableException`). Git stand-ins are installed
in the test's git-home through the shared child-shell `install_script`, with an exported PATH and single-quoted values as
in `tests/provider_reads.rs`: `fatal-subcommand.sh` is reused read-only from `tests/fixtures/provider_reads/`, and
`tests/fixtures/provider_gate/version-banner.sh` answers `--version` with `$banner` (Kotlin's inline banner scripts,
the banner passed as a value). In the three gate tests over `withGitRepo` (git absent, git present, forced on), Kotlin
gave the provider a second temp directory as its git-home where these use the repository harness's home, which
`gate_check` never reads.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with git absent fails fast with an actionable message and no commit | `provider_gate::git_mode_on_with_git_absent_fails_fast_with_an_actionable_message_and_no_commit` | ported, an executor whose binary is `/nonexistent/git` over an empty tree: the refusal contains `git` and `PLAINBASE_GIT_ENABLED=false`, and no `.git` exists afterwards. Beyond Kotlin, it contains `binary is unavailable`, since every refusal names git |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with git present passes the gate cleanly | `provider_gate::git_mode_on_with_git_present_passes_the_gate_cleanly` | ported, the real git over an empty tree passes. As in Kotlin (`withGitRepo` never inits), there is no `.git`, so the input equals the forced-on test's and the access probe is skipped |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with a present but inaccessible repo fails the gate with an actionable message | `provider_gate::git_mode_on_with_a_present_but_inaccessible_repo_fails_the_gate_with_an_actionable_message` | ported, an empty `.git` directory and a stand-in whose `rev-parse` prints `fatal: detected dubious ownership in repository` and exits 128: the refusal contains `not accessible`, `change ownership` (beyond Kotlin's `ownership`, which the injected stderr alone would satisfy) and `PLAINBASE_GIT_ENABLED=false`. Kotlin's stand-in answered `--version` with `git version 2.54.0`; `fatal-subcommand.sh` passes it to the host git, which the suite already requires to be at least 2.31. Beyond Kotlin, the refusal carries the probe's stderr |
| frameworks/git/HistoryGateCheckTest.kt | git mode forced on without a .git passes the gate (repo init deferred to first commit) | `provider_gate::git_mode_forced_on_without_a_git_passes_the_gate_repo_init_deferred_to_first_commit` | ported, no `.git` (asserted) and the real git: the gate passes |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with a modern vendor-suffixed git passes the version gate | `provider_gate::git_mode_on_with_a_modern_vendor_suffixed_git_passes_the_version_gate` | ported, `version-banner.sh` with banner `git version 2.39.5 (Apple Git-154)` and no `.git`: the gate passes |
| frameworks/git/HistoryGateCheckTest.kt | git mode on with an unparseable version banner FAILS the gate - an unreadable version is not a passing one | `provider_gate::git_mode_on_with_an_unparseable_version_banner_fails_the_gate_an_unreadable_version_is_not_a_passing_one` | ported, `version-banner.sh` with banner `totally unexpected banner` and no `.git`: the refusal contains the banner, `2.31` and `PLAINBASE_GIT_ENABLED=false`. Beyond Kotlin, the whole message equals Kotlin's text |
| frameworks/git/HistoryGateCheckTest.kt | prepare() throws an actionable git failure when the content-root repo cannot be initialized | `provider_gate::prepare_throws_an_actionable_git_failure_when_the_content_root_repo_cannot_be_initialized` | ported, no `.git` and a stand-in whose `init` prints `fatal: could not create work tree dir: Permission denied` and exits 128 (`prepare` runs no other git command, so `fatal-subcommand.sh` passing other calls to the real git changes nothing): where Kotlin asserts `shouldThrow<GitCommandException>` whose message contains `git init`, the error is `HistoryError::Command` whose message contains `git init` and whose source is exactly `GitError::Command { step: "init", exit_code: 128, stderr: "fatal: could not create work tree dir: Permission denied\n" }` |
| frameworks/git/GitCliHistoryProviderTest.kt | log respects limit | `provider_gate::log_respects_limit` | ported, four saves `v0` to `v3`; `log` with limit 2 has two entries |
| frameworks/git/GitCliHistoryProviderTest.kt | log of an unbuilt path is empty (no commit, no crash) | `provider_gate::log_of_an_unbuilt_path_is_empty_no_commit_no_crash` | ported, one save of `docs/page.md`; `log` of `docs/never.md` is empty |
| frameworks/git/DiscussionGitCommitNativeTest.kt | blobIdEqualsHashObjectForSha1AndSha256Repositories | `provider_gate::blob_id_equals_hash_object_for_sha1_and_sha256_repositories` | ported as an ordinary test, the harness provider (the same identity, clock and no-op maintenance as Kotlin's `nativeProvider`) over two fresh repositories, the first readied by `prepare`, the second by `init --object-format=sha256`: `blob_id` of the same bytes equals `hash-object --stdin` run through the executor in each, as in Kotlin (the oracle has no `hash-object` read). Beyond Kotlin, the second id is 64 hex digits, so that half reaches the sha256 digest; the first repository's format is git's default (sha1 on git 2.54.0) and is not asserted, since a git whose default is sha256 would otherwise fail a test of `blob_id` |

Mutation (the RED floor): passing an empty string instead of the observed banner into the unrecognizable-banner refusal
(the refusal stays) failed only
`git_mode_on_with_an_unparseable_version_banner_fails_the_gate_an_unreadable_version_is_not_a_passing_one`, at its
`contains("totally unexpected banner")` assertion; the other nine tests in the file passed
(`red-banner-dropped-from-refusal.log`), and across the whole crate it was the only failure
(`red-banner-dropped-from-refusal-crate.log`). Restored by editing to the exact bytes (the file's SHA-256 matched before
and after).

## Git history provider: read hardening, the object-mode gate and the old-git refusal

`tests/provider_reads_hardening.rs` holds the remaining read tests of GitCliHistoryProviderTest, the native suite
GitObjectBootGateNativeTest as ordinary tests, and the gate half of MigrationProposalBootProcessTest. Commits and refs
are read through the raw-git oracle (HEAD, `HEAD~1` and the ancestor's HEAD are resolved there where Kotlin ran
`rev-parse` through the executor); config, porcelain setup and `show -s` go through the executor, whose pinned config is
what those steps observe. Porcelain setup commits carry Kotlin's identity variables (`T`, `t@localhost`, `@100 +0000`).
The hostile helpers are fixtures under `tests/fixtures/provider_reads_hardening/` holding Kotlin's inline scripts,
installed into the work tree by the shared child-shell `install_script`; each writes its sentinel beside itself with a
shell builtin (`${0%/*}`, the directory Kotlin interpolated), so the sentinel does not depend on the PATH git hands its
child. Each `Seen red` probe below was a temporary edit restored by editing to the exact bytes (SHA-256 matched).

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitCliHistoryProviderTest.kt | prepare() creates the content-root repo so the first read is empty (no serve abort), and a later save commits there | `provider_reads_hardening::prepare_creates_the_content_root_repo_so_the_first_read_is_empty_no_serve_abort_and_a_later_save_commits_there` | ported: `prepare` over an empty work tree creates `.git`; `last_commits` of `docs/page.md` is the empty map and `log` the empty list (`Ok`, not a command failure); a save of `first\n` is then the one HEAD commit (oracle) |
| frameworks/git/GitCliHistoryProviderTest.kt | prepare() inits a nested repo for a CONTENT_DIR inside an ancestor checkout; reads never see the ancestor | `provider_reads_hardening::prepare_inits_a_nested_repo_for_a_content_dir_inside_an_ancestor_checkout_reads_never_see_the_ancestor` | ported: an outer repo (`init`, `docs/`, a provider save of `ancestor version\n`) and `content/` inside it, sharing one git-home. After `prepare`, `content/.git` exists and both reads are empty; the nested save of `content version\n` has a SHA other than the ancestor's, `last_commits` answers it, `log` never lists the ancestor SHA, and the outer HEAD is unchanged (oracle) |
| frameworks/git/GitCliHistoryProviderTest.kt | log of a single-commit history parses cleanly (no trailing-empty-record crash): MUST-FIX 1 | `provider_reads_hardening::log_of_a_single_commit_history_parses_cleanly_no_trailing_empty_record_crash_must_fix_1` | ported: one save of `only\n`; `log` is exactly that SHA |
| frameworks/git/GitCliHistoryProviderTest.kt | log parses a commit message containing newlines and an embedded separator byte: MUST-FIX 2 | `provider_reads_hardening::log_parses_a_commit_message_containing_newlines_and_an_embedded_separator_byte_must_fix_2` | ported: a save of `seed\n`, then porcelain `commit --amend` with the same message (`line one`, a blank line, then a body holding U+001E and U+001F, a final newline) and the identity variables; the one `log` entry's message contains `line one`, `embedded` and `U+001E and U+001F`, and equals the message without its final newline |
| frameworks/git/GitCliHistoryProviderTest.kt | diff does not run a repo-local external diff helper (--no-ext-diff) | `provider_reads_hardening::diff_does_not_run_a_repo_local_external_diff_helper_no_ext_diff` | ported: the same two saves, `diff.external` and `diff.evil.textconv` set to the helpers (`evil-diff.sh`, `evil-textconv.sh`) and a work-tree `.gitattributes` of `*.md diff=evil`; after `diff(HEAD~1, HEAD)` neither sentinel exists and the diff contains `-first line` and `+second line`. Beyond Kotlin, a control after its assertions: the same diff through the executor without the provider's flags writes `EXT_RAN`, and with `--no-ext-diff` alone writes `TEXTCONV_RAN`, so the absent sentinels mean the flags disarmed the helpers. Seen red: without `--no-ext-diff` the test failed at `the external diff driver ran` (`red-diff-without-no-ext-diff.log`), without `--no-textconv` at `the textconv driver ran` (`red-diff-without-no-textconv.log`); the other 11 tests of the file passed both times |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits attributes correctly when a touching commit has an empty message | `provider_reads_hardening::last_commits_attributes_correctly_when_a_touching_commit_has_an_empty_message` | ported: porcelain `init`, a `base` commit, then an empty-message commit (`--allow-empty-message -m ""`) of `docs/page.md` with the identity variables; `last_commits` and the first `log` entry are the empty-message commit. Beyond Kotlin, the whole `log` is that commit and then `base`, with messages empty and `base`: a shifted `log` parse still puts the newest SHA first, so Kotlin's first-entry check cannot see it (mutation paragraph below). The RED floor |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits/log follow first-parent traversal (a side-branch-only commit is not reported) | `provider_reads_hardening::last_commits_log_follow_first_parent_traversal_a_side_branch_only_commit_is_not_reported` | ported: the same branch shape with the identity variables (`base on main` writes the page, `side` changes it, `main` then adds `docs/other.md`, `merge --no-ff -s ours -m "merge side" side`); `last_commits` is the mainline commit, not the side commit, and `log` never lists the side commit |
| frameworks/git/GitCliHistoryProviderTest.kt | history reads never invoke a repo-configured gpg.program (-c log.showSignature=false) | `provider_reads_hardening::history_reads_never_invoke_a_repo_configured_gpg_program_c_log_show_signature_false` | ported faithfully: a save of `first line\n`, then repository `log.showSignature true` and `gpg.program` the helper (`evil-gpg.sh`) through the executor; the first `log` entry and `last_commits` are the save, executor `show -s <sha>` succeeds, and no sentinel. Like the Kotlin test it cannot fail for its title: every commit is unsigned, and git verifies only a commit that carries a signature (git 2.54.0, raw git with a recording `gpg.program`: `log` over an unsigned HEAD ran nothing, over a signed one it ran `--verify`). With `log.showSignature=false` removed from the executor's pinned config, this test stayed green while the Rust-only witness below failed (`red-probe-show-signature-pin-dropped-final.log`) |
| frameworks/git/GitObjectBootGateNativeTest.kt | gateCheck() passes over a present-but-incomplete object-mode mirror dot-git (self-heal is restore()'s job, not the gate's) | `provider_reads_hardening::gate_check_passes_over_a_present_but_incomplete_object_mode_mirror_dot_git_self_heal_is_restores_job_not_the_gates` | ported as an ordinary test, both providers built with the constructor (the default identity, the 1780272000 clock, a no-op maintenance hook): an empty `.git` directory in the work tree, whose `rev-parse --is-inside-work-tree` through the executor exits non-zero (the precondition, kept); the object-mode provider's `gate_check` passes, and the local-mode one refuses with `HistoryError::Other` holding `GitError::Unavailable` whose message begins with the inaccessible-repository text for that path. Kotlin caught only the exception type, which a version refusal shares. Seen red with object mode running the access probe: the object-mode gate refused (`red-object-mode-runs-access-probe.log`) |
| frameworks/cli/MigrationProposalBootProcessTest.kt | a real public process with old Git preserves exact typed refusal at ${level ?: | `provider_reads_hardening::a_real_public_process_with_old_git_preserves_exact_typed_refusal_at_default_logging` | gate half ported (row in `ledger/cli/cli.md`): over an empty work tree, a harness provider whose git is `tests/fixtures/provider_reads/too-old-git.sh` (`git version 2.25.1` for `--version`, exit 0) refuses with `HistoryError::Other` holding `GitError::Unavailable`, the whole message being the 2.31-floor text naming 2.25, and the work tree stays empty. Kotlin's stand-in printed the banner for every call; with no `.git` the gate runs only the version probe, so the input is the same. The local migrate envelope and logging-level matrix retire |

Rust-only test:

- `provider_reads_hardening::the_pinned_config_keeps_history_reads_from_verifying_a_signed_commit_with_the_repository_gpg_program`:
  the live witness for the executor's `-c log.showSignature=false`. After a provider save, a porcelain commit of
  `docs/page.md` through the executor with `-c gpg.program=<fake-gpg-signer.sh> commit -S` and the identity variables
  (the stand-in reads the payload to the end, then prints a creation status and a placeholder signature block, so HEAD
  carries a `gpgsig` header, checked on the raw commit object); then repository `log.showSignature true` and
  `gpg.program` the sentinel helper. The first `log` entry and `last_commits` are the signed commit, executor `show -s`
  succeeds, and no sentinel; the control, raw git `log -1` outside the executor, writes it. Seen red with the pin
  removed, at the sentinel assertion (`red-probe-show-signature-pin-dropped-final.log`, on the final fixture; there the
  argv unit test `git_executor::tests::the_assembled_argv_pins_the_c_config_the_args` failed too, and every other test
  passed). An earlier run with a signer that did not read its input failed the same way
  (`red-probe-show-signature-pin-dropped.log`).

Mutation (the RED floor): dropping empty tokens at the split in `parse_log_with_names` failed only
`last_commits_attributes_correctly_when_a_touching_commit_has_an_empty_message`, at its `last_commits` assertion (the
`base` commit came back), across the whole crate (`red-split-drops-empty-tokens-final.log`, on the final tree; the first
run, `red-split-drops-empty-tokens.log`, before the whole-walk `log` assertions were added, failed the same way). The
same filter in `chunk_fields`, the `log` parse, left every test in the crate green under Kotlin's assertions alone
(`red-log-split-drops-empty-tokens.log`, exit 0), which is why the whole-walk check was added; with it, only that test
failed, at the whole-walk assertion (one SHA where two were expected; `red-log-split-drops-empty-tokens-whole-walk.log`).

## Git history provider: the absence oracle and the batched read's outcomes

The tests are in `tests/absence_oracle.rs`, over real `git` through the hermetic executor. Kotlin's per-test `Repo` (a
throwaway work tree with its own git-home, the executor and the provider over it, and `add -A` plus porcelain commits
pinned to `Plainbase Test <test@plainbase.local>` by `-c user.*`) is a test-local struct over the harness `GitRepo`. The
expected heads come from the raw-git oracle's `resolve("HEAD")` where Kotlin ran `rev-parse HEAD` through the executor
under test. The provider's git-home is the executor's home where Kotlin passed a second temp directory, which none of
these reads touch, and its author and committer are the harness identity, which no test here commits with. The one
stand-in reuses `tests/fixtures/provider_reads/fatal-subcommand.sh` read-only, written by the shared child-shell
`install_script` after an exported PATH and Kotlin's values as single-quoted shell variables.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitAbsenceOracleNativeTest.kt | currentHead - a commit yields a full sha, no-repo, no-commits, a SHALLOW clone, and a failed probe are null | `absence_oracle::current_head_a_commit_yields_a_full_sha_no_repo_no_commits_a_shallow_clone_and_a_failed_probe_are_null` | ported as an ordinary test, the same five cases: a plain directory, an `init`-only repo, a repo with one commit (`current_head` is its SHA), a `clone --depth 1 file://` of a two-commit repo into a path the clone creates, and a provider whose executor runs `definitely-not-git-<8 hex of a v4 UUID>`; every case but the committed repo answers `None`. Beyond Kotlin, the shallow clone's HEAD resolves through the oracle to the source's HEAD, so only the shallow gate can answer `None` |
| frameworks/git/GitAbsenceOracleNativeTest.kt | isAncestor - linear history is true, reversed, unrelated, and unknown-sha are false | `absence_oracle::is_ancestor_linear_history_is_true_reversed_unrelated_and_unknown_sha_are_false` | ported as an ordinary test, the same commits: c1 before c2 is true; c2 before c1, forty zeros before c2, and a `checkout --orphan` commit before c2 are false |
| frameworks/git/GitAbsenceOracleNativeTest.kt | deletedIn fails CLOSED to null on a ref that does not resolve | `absence_oracle::deleted_in_fails_closed_to_null_on_a_ref_that_does_not_resolve` | ported as an ordinary test: `deleted_in` from forty zeros to the only commit is `None` |
| frameworks/git/GitAbsenceOracleNativeTest.kt | deletedIn maps an NFD-named deletion to its NFC TreePath - the form the walk would have produced | `absence_oracle::deleted_in_maps_an_nfd_named_deletion_to_its_nfc_tree_path_the_form_the_walk_would_have_produced` | ported as an ordinary test, `café.md` written decomposed (`cafe` U+0301), committed, `git rm` by that name and committed: `{café.md}` precomposed (U+00E9). The names are literals where Kotlin normalized one source string. Beyond Kotlin, the oracle lists the decomposed name in the first commit's tree, so the range really carries an NFD path on macOS too |
| frameworks/git/GitAbsenceOracleNativeTest.kt | a hostile repo-local diff-external cannot execute during deletedIn | `absence_oracle::a_hostile_repo_local_diff_external_cannot_execute_during_deleted_in` | ported as an ordinary test, the same `a.md` deletion range, `diff.external` set to `sh -c 'touch <sentinel>'` and an untracked `.gitattributes` `*.md diff=hostile`: no sentinel after `deleted_in`, which answers `{a.md}`. The sentinel sits in the git-home the harness removes, where Kotlin put a `pwned-<UUID>` sibling of the work tree. Beyond Kotlin, a plain `git diff` of the same range then creates the sentinel, so the driver was armed. The test pins the outcome, not the flags: with `--no-ext-diff --no-textconv` removed it stays green (`probe-deleted-in-without-no-ext-diff.log`), since a name-status read runs no diff driver |
| frameworks/git/GitAbsenceOracleNativeTest.kt | a replace-ref graft cannot steer the oracle - the useReplaceRefs=false seal holds | `absence_oracle::a_replace_ref_graft_cannot_steer_the_oracle_the_use_replace_refs_false_seal_holds` | ported as an ordinary test, three commits and `replace --graft c1 c3`: c3 before c1 is false. Beyond Kotlin, the same `merge-base --is-ancestor c3 c1` through the executor without the seal exits 0, so the graft is live; dropping the seal from `is_ancestor` fails only this test of the ten in `absence_oracle` (`probe-is-ancestor-without-replace-refs-seal.log`) |
| frameworks/git/GitAbsenceOracleNativeTest.kt | a no-op boot (gc, no new commit) leaves head unchanged so the range is empty | `absence_oracle::a_no_op_boot_gc_no_new_commit_leaves_head_unchanged_so_the_range_is_empty` | ported as an ordinary test: `current_head` is the commit before and after `git gc`, and `deleted_in(head, head)` is an empty set |
| frameworks/git/GitAbsenceOracleNativeTest.kt | end to end - a real rm+commit range proves the deletion, a sibling mv+commit proves ONLY the old path | `absence_oracle::end_to_end_a_real_rm_commit_range_proves_the_deletion_a_sibling_mv_commit_proves_only_the_old_path` | ported as an ordinary test, the same `notes/` files and contents: the checkpoint is an ancestor of the `rm` commit and that range is `{notes/rollback.md}`; the `mv` range is `{notes/keep.md}` |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits on an unborn HEAD (empty repo) returns empty, not an error | `absence_oracle::last_commits_on_an_unborn_head_empty_repo_returns_empty_not_an_error` | ported, `init`, then `last_commits` of `docs/page.md` is an empty map |
| frameworks/git/GitCliHistoryProviderTest.kt | lastCommits surfaces an operational git failure instead of returning empty | `absence_oracle::last_commits_surfaces_an_operational_git_failure_instead_of_returning_empty` | ported, the same stand-in (`fatal-subcommand.sh`: `log` prints `fatal: index file corrupt` and exits 128, other calls run real git) over an empty work tree. Where Kotlin asserts `shouldThrow<GitCommandException>`, the error is `HistoryError::Command` whose source is exactly `GitError::Command { step: "lastCommits", exit_code: 128, stderr: "fatal: index file corrupt\n" }` |

Mutation (the RED floor): dropping `--no-renames` from `deleted_in` failed exactly two tests across every plainbase-git
target (`red-deleted-in-without-no-renames-final.log`, run with `--no-fail-fast`): the end-to-end test above at its `mv` range
and `provider_reads::deleted_in_git_rm_shows_d_a_plain_git_mv_shows_only_the_old_md_path_non_md_deletions_are_dropped`
at its `mv` range, each answering `None` where the old path was expected. The `rm` ranges hold no move, so every other
test passed. Restored by editing to the exact bytes (the file's SHA-256 matched before and after, as it did after each
probe above).

## Git bundle DR: close

`GitBundleDr::close` now runs Kotlin's whole graceful-shutdown flush (GitBundleDr.kt:510-597), every step under
`catch_unwind` so a failure or panic never skips a later one: mark the DR closed; close the alarm (its failure is the
primary); shut the ship worker down and wait up to 30 s; if it still runs, WARN `a bundle ship worker did not finish
within 30s of shutdown; interrupting it`, request the DR's stop and wait 30 s more; if it still runs, WARN `a bundle ship
worker is still running after interrupt; waiting for actual termination before the final flush`; join the worker
without bound (a join failure or ship-thread panic is the primary or the next secondary); classify the mirror (a panic
is the primary or the next secondary and reads as UNREADABLE); then, for a complete mirror only, the final flush. An
UNREADABLE mirror skips the flush with WARN `graceful-shutdown bundle ship skipped: the mirror .git is UNREADABLE
(ownership/permissions?); the DR bundle stays as of the last successful ship`; a mirror with no commit skips it
silently. The final flush is `ship` on plain `run` and the plain upload: its `Err` or panic logs WARN `graceful-shutdown
bundle ship failed (<cause>); the DR bundle stays as of the last successful ship`, with the error chain as its `error`
field, and never enters the result. `GitBundleDrCloseError` keeps the primary and the ordered secondaries.

The stop is `ShipStop`, crate-private in git_bundle_dr.rs: its constructor and `request` are private to the module, so
no commit, discussion commit, maintenance, restore or rebuild can obtain one; `request` sets a flag and cancels a
`tokio_util` token. Only the job a dispatched scheduled ship runs carries the DR's stop: its `bundle create` goes
through the crate-private `GitExecutor::run_stoppable(args, timeout_override, &ShipStop)`, which reads only
`git_stop_requested`, and its upload through `put_history_bundle_from_cancellable`. `ship`, `ship_best_effort`, the boot
reconcile's synchronous ship and the final flush stay on plain `run` and the plain upload, so the stop, which stays set
after close, never reaches them. `run_stoppable` latches the new `GitAbnormalCause::Interruption` (`INTERRUPTION` in
the pending WARN) at the executor's 25 ms cadence, even for a stop requested before the spawn, then kills and reaps the
group and returns exit -1 with `git <operation> interrupted while completing the invocation`, as Kotlin's interrupted
invocation did. `CLOSE_BOUND_MILLIS` (1,260,000: the two 30 s graces, the 600 s bundle git timeout and the 600 s
bundle transfer timeout) is the forecast the composition (wave 8) gives the DR's teardown phase.

The shutdown tests are in plainbase-testkit `tests/git_bundle_dr_shutdown.rs`. Their graph is the JVM suite's: a
`ServerResources` owner holding the DR (DISASTER_RECOVERY), the object store's transport (OBJECT_TRANSPORT) and the
DATA_DIR lock, over an object-mode provider sharing the DR's locks, whose store is built by
`ObjectContentStoreFactory::build_with_client` around the real `S3ObjectClient` talking to a loopback endpoint
(`127.0.0.1`, std sockets) that stores each `history.bundle` PUT; a wrapping client captures the first bundle upload's
file and can hold it in a pending future, and the ship worker is the production `ShipThread` wrapped to record its
shutdown and termination waits and to stay alive after its job until the test allows it to end. The bounded run is
a parent deadline over every wait (180 s; 45 s for :629) with no `runServer`. Bundles read back through raw hermetic git
(`bundle verify`, `bundle list-heads`), HEAD through the oracle. `git_dr.rs`'s helpers are typed to the fake bucket,
so this graph builds its ports directly; the Rust-only fake-bucket cases use them.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/Stage0cW3DrShutdownTest.kt | W3: a real ship is joined before the final PUT and before transport close | `git_bundle_dr_shutdown::w3_a_real_ship_is_joined_before_the_final_put_and_before_transport_close` | partial. The same seed commit (`w3-ship.md`, `ship\n`), held first upload and owner close; with no grace seam close waits the real 30 s, warns, requests the stop and waits 30 s more, and the injected worker stays alive after its job, so the second WARN (the JVM grace callback's moment) comes at least 60 s after shutdown began, exactly once, after the first. Observed then: close still waiting, the client not closed, no transport or DATA_DIR lock close, no bucket PUT, the first bundle file present and non-empty at `tmp/history.bundle`, the DATA_DIR lock HELD. After the worker may end: a clean report, close completed after the release, the lock AVAILABLE, the final upload stored after the worker ended, two bundle uploads entered, the one receipt verifying with the seeded HEAD, the client closed, DR close before transport close before the lock release. Where D5 replaces the held upload with a cancelled one, the stop drops the held upload's future before it delegates (asserted, with the ship's WARN `bundle ship failed (object operation cancelled); the next commit or cadence tick retries`), so the JVM test's delegated first upload, its second receipt and that receipt's bytes have no counterpart. The worker's interrupt flag after its job is not applicable: "CompletionWait's interrupt half disappears" (D5:190) |
| frameworks/git/Stage0cW3DrShutdownTest.kt | W3: the real cadence callback drains before final flush and transport close | `git_bundle_dr_shutdown::w3_the_real_cadence_callback_drains_before_final_flush_and_transport_close` | partial, keeping the merged alarm's `configure_shutdown_wait_for_test` (100 ms graces, a counting callback): a synchronous warm-up ship of `cadence-1`, then `cadence-2` arms the holding alarm once with 300000 ms, delegated as 0. With the action held, the DR's close is still inside the alarm's close after both alarm graces: no callback run yet, the real alarm live, close waiting, the ship worker not shut down, one receipt, no final upload, no transport or lock close, the lock HELD. After release: the callback ran once without failure (finding the DR closed, it dispatched nothing), the alarm closed after the release with its grace callback run once, the worker shut down and terminated, a clean report, no endpoint failure, the final upload stored after the worker ended, two uploads, the first receipt's bytes equal to the warm-up bundle, the receipts verifying with the first and the final HEAD, the client closed, the lock AVAILABLE, the same close order. Not applicable: the held action's identity against the supplied one ("assertions that exist only for a JVM `Error` or exception identity are not applicable", F14) and the alarm worker's observed interrupts and restored flag (D5:190) |
| frameworks/git/Stage0cW3DrShutdownTest.kt | W3: repeated interrupts during real executor drain preserve the final attempt | `git_bundle_dr_shutdown::w3_repeated_interrupts_during_real_executor_drain_preserve_the_final_attempt` | partial: the same real alarm thread name, held first upload of `w3-interrupt.md` and owner close. While close drains: one upload entered, no final upload, no receipt, close waiting, no transport or lock close. Released inside the grace, the held upload is stored, the job completes, the worker terminates, the final upload is stored after it ended, the report is clean, the endpoint recorded no failure, two uploads and two receipts, the first equal to the held bundle, both verifying with HEAD, the client closed, the lock AVAILABLE, the same close order; beyond Kotlin, no grace WARN was logged. The two interrupts of the closing thread, their observed waits and the interrupt flag close returned with are not applicable: "CompletionWait's interrupt half disappears" (D5:190) |

Rust-only tests, in `git_bundle_dr_shutdown` unless named:

- `a_stalled_body_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads` and
  `a_withheld_header_scheduled_upload_is_cancelled_after_the_grace_and_the_final_flush_uploads` (D5's T2 and D8's T15
  final-flush half): the endpoint holds the first bundle PUT, reading the head and never a body of 32 MiB that zlib
  cannot shrink (larger than both loopback socket buffers), or reading the whole body and never answering. The client's
  request timeout, which is also its socket gap, is 120 s so the stalled upload is still pending when close stops it.
  Exactly the first grace runs out and its WARN is logged once, never the second; the ship ends within 10 s of the
  missed grace, its upload future dropped before completing, with the cancelled-ship WARN; the endpoint then sees the
  connection closed, having read part of the body, or all of it; the final flush's upload is stored after the worker
  ended and its one receipt verifies with HEAD; the report is clean and the lock AVAILABLE.
- `a_failing_alarm_close_and_a_panicking_ship_thread_give_the_alarm_failure_as_primary_and_the_drain_failure_as_the_one_secondary`:
  over the fake bucket, an alarm whose close fails and a `ShipThread` whose job panicked: close's error reads as the
  alarm failure and its only secondary is the ship thread's panic text.
- `a_final_flush_that_returns_an_error_only_warns_and_records_no_cleanup_failure` and
  `a_final_flush_that_panics_only_warns_and_records_no_cleanup_failure`: over a committed mirror and the fake bucket
  refusing the connection or panicking on the upload, the owner's walk records no failure and the only flush WARN is
  `graceful-shutdown bundle ship failed (simulated connection refusal); ...` (one upload attempted) or `...(simulated
  transport panic); ...`, with the cause in its `error` field.
- `git_bundle_dr::tests::the_close_forecast_is_two_graces_plus_the_bundle_create_and_upload_bounds` pins
  `CLOSE_BOUND_MILLIS`.

Differences:
- Kotlin's test seams `configureShutdownWaitForTest` and `isClosedForTest` are dropped (frameworks-git.md), so the
  shutdown tests wait the real graces. `formatDuration` goes with the seam: the grace is a fixed 30 s, so the WARN reads
  `30s` as Kotlin's did. Kotlin's `captureCurrentInterrupt` calls have no counterpart, since nothing in the Rust server
  interrupts threads.
- The stop replaces `shutdownNow`'s interrupt with the same WARN texts. A stopped scheduled `bundle create` fails as
  `git bundle create failed (exit -1): git bundle interrupted while completing the invocation` and a cancelled upload as
  `object operation cancelled`, each logged by the ship's ordinary failure WARN; Kotlin's interrupted upload surfaced the
  JVM's interrupt exception there instead. The stop drops the upload's future, so an upload held anywhere, a stalled body
  write and the wait for response headers included, ends at once.
- The final flush's `Error` rethrow (GitBundleDr.kt:549-552) has no Rust input (F14): a panic warns like an `Err`.
- A join failure or ship-thread panic enters close's result; Kotlin's executor gave no such input. A classification
  panic has no reachable input (`git_state` returns its state), so that branch has no test.
- The DATA_DIR lock probe runs in the test process: the Rust lock keeps a per-process registry, so `try_acquire`
  answers HELD while the owner holds the lock and takes and releases it once released. Kotlin probed from a child JVM,
  because a JVM cannot probe its own file lock.
- `run_stoppable` checks the stop at the top of each turn and again before the deadline re-check, so a stop that lands
  on the turn observing completion is still the invocation's cause, and wins over a deadline that expired on that turn,
  as Kotlin's final interrupt capture, taken before its deadline verdict, made it. No
  deterministic input reaches that window (Kotlin's case used its final helper-observer callback, which has no
  counterpart), so it has no test; a scheduled ship fails either way, then or at its upload.

Mutations, each restored by editing to the exact bytes (file SHA-256 matched before and after):
- `red-final-flush-with-cancelled-token.log` (the RED floor; every plainbase-git and plainbase-testkit target,
  `--no-fail-fast`): running the final flush with the DR's already requested stop (`ship_with(Some(&self.ship_stop))`)
  made exactly three tests fail, all in `git_bundle_dr_shutdown`: both stalled-upload tests (no final upload stored)
  and :58's port (no final upload); the other five shutdown tests and every other target passed.
- `red-final-flush-failure-counted.log` (the `tests/git_bundle_dr_shutdown.rs` and `tests/git_bundle_dr_core.rs` targets): adding a
  failed final flush to close's failures made exactly the two flush-failure tests fail (the report held `(Resource,
  "simulated connection refusal")`).
- `red-run-stoppable-ignores-stop.log` (the crate's own tests): `run_stoppable` passing no stop made only
  `interrupting_the_caller_kills_the_entire_git_process_tree_and_restores_its_interrupt_flag` fail (the stopped run did
  not return within ten seconds); 96 other crate tests passed and one is ignored.
- `red-released-held-upload-fails-after-receipt.log` (the `tests/git_bundle_dr_shutdown.rs` target): the client's held
  first upload, once released, returning an error after the endpoint stored its receipt made only :629's port fail, at
  its new check that the held upload was stored; the control `control-released-held-upload-fails-without-stored-assertion.log`
  (that test alone, the check removed) passed under the same edit. Both restored to the exact bytes.
- `red-later-stop-replaces-first-cause.log` (the crate's own tests): the stop replacing an already latched cause at the
  result made exactly the three later-stop ports fail (stdout overflow, stderr overflow, timeout); the other 97
  crate tests passed and one is ignored.
- `red-later-overflow-replaces-first-cause.log` (the crate's own tests): the latch letting a later output overflow
  replace an earlier cause made exactly `the_first_abnormal_cause_wins_in_barrier_ordered_races` (Kotlin's interruption
  then overflow pair) and `first_abnormal_cause_survives_cleanup_failures` fail; 98 other crate tests passed.
- `red-pending-warning-dropped.log` (the crate's own tests): never logging the completion-pending WARN made exactly
  `timeout_wins_before_a_later_interruption`, `repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues`
  and `a_hung_git_is_force_killed_at_the_timeout_and_returns_a_git_result_failure_p1_1` fail; 98 other crate tests passed.
- `red-stop-abandons-pending-confirmation.log` (the crate's own tests): ending an invocation whose cause is the stop
  once its group is empty, without waiting for its pipes, made only
  `repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues` fail (it returned while the pipe holder
  was alive); the other 100 crate tests passed.

## Git bundle DR: lifecycle

The lifecycle tests are in plainbase-testkit `tests/git_bundle_dr_lifecycle.rs`, over real git and the hybrid fixture's
fake bucket. The two G4 ports build the DR's executor with `GitExecutor::with_options` (through
`git_repo::executor_running`) naming a stand-in, `tests/fixtures/git_bundle_dr_lifecycle/first-create-holds-git.sh`,
written by `git_repo::install_git` (the shared child-shell `install_script`). It appends each invocation's process group
(its own pid: the executor makes every git a group leader) and arguments to a file, then delegates to the real git;
when holding, its first `bundle create` writes the bundle through the real git, marks it written and sleeps in the same
group. A recorded group has ended once the shell's `kill -0 -<group>` fails (no `--`, which dash's `kill` reads as an
operand and fails on, so every group would read as ended). Their subscriber wraps the shared WARN
`LogCapture` with watches: each matching WARN on a named thread releases a `fake_object_store::Latch` and may hold that
thread on a second latch, waited on without holding any lock another thread logs through. With no grace seam each G4
port waits the real 30 s grace. ServerRunTest:3044 (`objectHistoryCallbacksReadyBeforeRestore`) runs through `run_server`
and the owned DR join. Its test and host-rerun disposition are recorded in `ledger/lifecycle/lifecycle.md`.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/git/GitBundleDrActualCompletionTest.kt | G4: interrupted real ship retains both shared locks and history.bundle until helper confirmation | `git_bundle_dr_lifecycle::g4_interrupted_real_ship_retains_both_shared_locks_and_history_bundle_until_helper_confirmation` | ported through the scheduled ship and the real close, where Kotlin interrupted a caller running `ship` directly and held its stdout-drain helper's completion. A seed commit (`g4-seed.md`, `g4 seed\n`) through a provider sharing the DR's locks; `on_commit_async` dispatches the first-ever scheduled ship, whose `bundle create` the holding stand-in writes and sleeps on: the bundle is non-empty, verifies (raw hermetic git) and is the stand-in's only invocation so far, whose group the probe sees alive (its control). A `repo_write` and a `ship` contender start. Close, on its own thread, warns at the end of its 30 s grace and requests the stop; the executor kills the group and logs the completion-pending WARN on `plainbase-bundle-dr-ship`, where the subscriber holds it. After 1.2 s held: the WARN came at least 30 s after close began and after the first grace WARN; close is still waiting; neither contender acquired and both locks are held (`try_lock`); the bundle bytes are unchanged; no PUT; exactly one pending WARN, containing `cause=INTERRUPTION` and `git-stdout-drain`; the ship has not failed. After release the subscriber holds the ship thread again at the stopped ship's WARN `bundle ship failed (git bundle create failed (exit -1): git bundle interrupted while completing the invocation); the next commit or cadence tick retries`, with that cause as its `error` field (Kotlin's `GitCommandException` naming `bundle create`): it is logged after `ship` returned, its tmp bundle guard and both locks released, while the worker's job, and so close's final flush, which writes and deletes the same `tmp/history.bundle`, still waits. Held there: both contenders have acquired, `tmp/history.bundle` does not exist, there was no PUT and the bucket holds no bundle (Kotlin's post-stop `putCount == 0` and null `currentBytes`), HEAD is the seeded HEAD (oracle) and close is still waiting; seen red with the stopped create's tmp bundle guard forgotten on its error return (below). Once released, beyond Kotlin, whose direct ship had no close: close returns `Ok` with one stopped-ship WARN and no second grace WARN, its final flush is the stand-in's second, delegated `bundle create`, every recorded group has ended, and exactly one PUT, the flush's, holds a bundle that verifies. Not applicable: the restored interrupt flag (D5:190) and the helper threads' liveness, since the executor drains its pipes on the calling thread |
| frameworks/git/GitBundleDrActualCompletionTest.kt | G4: final ship Error retains a distinct alarm failure without self-suppression | `git_bundle_dr_lifecycle::g4_final_ship_error_retains_a_distinct_alarm_failure_without_self_suppression` | partial. A seed commit (`g4-final-ship.md`, `g4 final ship\n`), the stand-in with the first-create sleep off, an alarm whose `after` does nothing and whose close fails (`g4 alarm close failure`), counted, and the production `ShipThread` wrapped so that after its one job (submitted by the test, seen run) the worker stays alive, apart from the ship lock, until the subscriber sees close's first grace WARN on the close thread after the real 30 s grace (no grace seam, frameworks-git.md:201-202); Kotlin's ship executor had no job and terminated at once. The bucket's network hook, at its first entry, records whether `tmp/history.bundle` is a non-empty file, how many `bundle create` calls the stand-in recorded, whether every recorded group (the final create's included) has ended, and whether the worker has ended, then panics `g4 final ship failure` where Kotlin threw an `AssertionError`. Close returns within the grace plus 20 s: the alarm closed once, one upload entry, and at it the bundle present, exactly one create, every group ended and the worker ended, each asserted on its own; close's error has the alarm failure as its primary and no secondaries, the flush only warned (`graceful-shutdown bundle ship failed (g4 final ship failure); the DR bundle stays as of the last successful ship`, its `error` field the panic text), one first grace WARN and no second, no `tmp/history.bundle`, no bucket object, and the DATA_DIR is gone once the harness drops. Not applicable: the final `Error` as close's primary and the identity checks (`=== finalFailure`, suppressed counts), with Kotlin's second pass where both failures were one object: "assertions that exist only for a JVM `Error` or exception identity are not applicable" (F14); a final flush failure never enters close's result (D5:108, :172) |
| frameworks/git/GitBundleDrShipTest.kt | HOLE B: concurrent ships, and a close()-flush racing them, never corrupt the shipped bundle | `git_bundle_dr_lifecycle::hole_b_concurrent_ships_and_a_close_flush_racing_them_never_corrupt_the_shipped_bundle` | ported: five provider commits (`f<i>.md` with `v<i>`), the DR from `bundle_dr_for` (its own alarm and ship thread), then eight threads each calling `ship` and one calling `close`, every outcome ignored as Kotlin's `runCatching` did; the bucket's bundle streams to `tmp/verify.bundle` (`fetch_history_bundle_to` true) and verifies. Scoped threads join without Kotlin's 10 s bound; `bundle verify` runs through raw hermetic git outside the executor, where Kotlin used the executor, since the oracle does not verify bundles |
| frameworks/git/GitPlumbingNoPorcelainTest.kt | GitPlumbing.kt, GitBundleDr.kt, and GitCliHistoryProvider.kt never invoke porcelain `git add` or `git commit` | `git_bundle_dr_lifecycle::git_plumbing_kt_git_bundle_dr_kt_and_git_cli_history_provider_kt_never_invoke_porcelain_git_add_or_git_commit` | ported over `tests/support/source_scan.rs`: the production text (test modules cut, `//` comments stripped) of `git_bundle_dr.rs`, `git_cli_history_provider.rs` and `git_plumbing.rs`, all three required present, holds no argv start naming `add` or `commit`: `[`, `&[` or `vec![`, an optional `OsStr::new(`, then the quoted subcommand with its closing quote, so `commit-tree` and `--add` never match. Kotlin scanned each line for `listOf(` and the subcommand; the whole text is scanned here, because rustfmt puts a long array's first element on its own line. Controls: seven planted sources (`tests/fixtures/git_bundle_dr_lifecycle/porcelain_controls.txt`, count asserted) count 1 for a slice, a one-element-per-line `OsStr::new` array and a `vec!` naming a porcelain subcommand, and 0 for `commit-tree`, update-index's `--add`, a test module and a line comment; and each scanned file holds an argv start of some subcommand, so the scan reads real argv lists. Seen red (`red-porcelain-commit-argv-in-plumbing.log`) with a production function returning `["commit", "-m"]` appended to git_plumbing.rs, restored to its exact bytes |

Mutations, each restored to the exact bytes (file SHA-256 matched before and after):
- `red-final-flush-before-worker-join.log` (the RED floor; the `tests/git_bundle_dr_lifecycle.rs` target,
  `--no-fail-fast`): moving close's classification and final flush to just after the alarm close, before the drain and
  join, made exactly the two G4 ports fail. :223's port failed at its worker-ended-at-upload assertion (`the ship worker
  was alive at the upload`), the alarm, upload-entry, bundle and process-group checks before it holding; :36's port
  failed because its held scheduled ship keeps the ship lock the early flush waits on, so close never reached its grace
  and the completion-pending WARN never came. The HOLE B and porcelain tests passed.
- `red-pending-warning-at-info.log` (the crate's own tests): logging the completion-pending warning at INFO instead of
  WARN made exactly `timeout_wins_before_a_later_interruption` and
  `repeated_interruption_keeps_one_sticky_cause_while_confirmation_continues` fail, each at its level assertion
  (`Level(Info)` where `Level(Warn)` was expected); 99 other crate tests passed and one is ignored.
- `red-stopped-create-keeps-tmp-bundle.log` (the `tests/git_bundle_dr_lifecycle.rs` target, `--no-fail-fast`): forgetting
  the tmp bundle guard on the failed `bundle create`'s error return (`std::mem::forget(_tmp_bundle)`) made only :36's
  port fail, at the stopped-ship hold (`the stopped ship left its tmp bundle`); the other three tests passed. Without
  that hold the final flush, which writes and deletes the same file, would hide the leftover. Restored, the target
  passes (`green-stopped-create-keeps-tmp-bundle-restored.log`).

## Root command native history controls and recovery

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/cli/RootCommandNativeHistoryTest.kt | the SECOND control - history off over that same plain directory is ACCEPTED | `root_command_native_history::the_second_control_history_off_over_that_same_plain_directory_is_accepted` | The same plain directory is accepted using the default history mode. The add exits 0 and writes the managed roots file. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | THE PROBE-FIRST DIRECTION - a native root on a path that is NOT THERE is ACCEPTED, because serve degrades it to 503 | `root_command_native_history::the_probe_first_direction_a_native_root_on_a_path_that_is_not_there_is_accepted_because_serve_degrades_it_to_503` | Adding `/mnt/definitely-not-mounted` with native history exits 0 and writes the managed roots file. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | INSTANCE SEVEN - an unrelated OFF add over an EXISTING native root that went bad WARNS, names it, and proceeds | `root_command_native_history::instance_seven_an_unrelated_off_add_over_an_existing_native_root_that_went_bad_warns_names_it_and_proceeds` | After `broken` becomes a linked worktree, the unrelated add exits 0, stderr contains `WARNING` and `broken`, the file changes, and reload preserves order `docs, broken, unrelated`. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | THE SIBLING - on that SAME broken install, an add that introduces a NEW fault is REFUSED, and the message names the NEW one | `root_command_native_history::the_sibling_on_that_same_broken_install_an_add_that_introduces_a_new_fault_is_refused_and_the_message_names_the_new_one` | Adding `deeper` inside primary content exits 1, stderr names `roots.deeper`, and the managed roots bytes are preserved. |
| frameworks/cli/RootCommandNativeHistoryTest.kt | an INVALID root can always be REMOVED - the operator is never trapped inside a config only this command can repair | `root_command_native_history::an_invalid_root_can_always_be_removed_the_operator_is_never_trapped_inside_a_config_only_this_command_can_repair` | The loaded topology has a real boot refusal before `remove broken`. The command exits 0, deletes the managed roots file, and leaves the reloaded topology with no refusals. |
