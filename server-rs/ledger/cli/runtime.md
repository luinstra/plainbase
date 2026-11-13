# Ledger: cli/runtime

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| BootRootSignalsTest.kt | pre-arm notifications drain once in FIFO order and retain reentrant appends | `boot_root_signals::tests::pre_arm_notifications_drain_once_in_fifo_order_and_retain_reentrant_appends` | ported, same roots, causes, FIFO and reentrant append |
| BootRootSignalsTest.kt | startup drain failure preserves the delivered prefix and terminalizes the relay | `boot_root_signals::tests::startup_drain_failure_preserves_the_delivered_prefix_and_terminalizes_the_relay` | ported, same prefix and failure identity through Arc; Rust callback failure is an error result |
| BootRootSignalsTest.kt | post-arm callback failure is per-call and does not terminalize the relay | `boot_root_signals::tests::post_arm_callback_failure_is_per_call_and_does_not_terminalize_the_relay` | ported, same causes and call count; Rust callback failure is an error result |
| BootRootSignalsTest.kt | second arm is refused after a successful arm | `boot_root_signals::tests::second_arm_is_refused_after_a_successful_arm` | ported, Kotlin check becomes panic with the same message |
| BootRootSignalsTest.kt | repeated identical queued signals are delivered once per queued event | `boot_root_signals::tests::repeated_identical_queued_signals_are_delivered_once_per_queued_event` | ported, same three identical events |
| BootRootSignalsTest.kt | concurrent startup drain blocks C behind queued A and B, then releases in order | `boot_root_signals::tests::concurrent_startup_drain_blocks_c_behind_queued_a_and_b_then_releases_in_order` | ported, same events, bounded non-completion and one-second worker completion checks; Rust exposes no JVM thread-state query, so awaitThreadState is observed through bounded non-completion |
