# Ledger: fsevents/stream

This wrapper has no Kotlin source counterpart or assigned Kotlin tests. The Kotlin WatchService
tests belong to the filesystem watcher adapter and are not claimed as ports here.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |

Rust-only tests in `stream::tests`:

- `create_rename_and_remove_are_delivered_with_canonical_paths`: live native delivery through a symlinked root, three fixture operations.
- `flush_sync_delivers_a_just_written_file_before_the_five_second_latency`: native synchronous flush with five-second latency and NoDefer disabled, one-second deadline.
- `a_stalled_flush_times_out_refuses_another_request_and_closes_after_release`: held flush, injected deadline, immediate busy refusal and joinable shutdown.
- `an_expired_deadline_does_not_submit_a_flush`: no admission after deadline expiry.
- `drop_stops_delivery_and_releases_the_callback_channel`: native shutdown and callback lifetime.
- `a_panicking_native_callback_yields_one_terminal_died`: unwind containment and terminal failure delivery.
- `callback_copies_keep_path_bytes_unknown_flags_full_ids_and_native_order`: three frozen native callback inputs, including non-UTF-8 bytes, an unknown flag, zero and maximum IDs.
- `construction_refuses_missing_roots_and_regular_files`: typed filesystem construction errors.
- `stream_and_closing_are_safe_to_transfer_between_threads`: safe thread transfer of public handles and events.

The fixtures are hand-authored native inputs, not JVM oracle outputs. No JVM oracle is needed for
an API absent from the Kotlin implementation. `operations.tsv` and `copies.tsv` each have three
distinct cases; tests assert both counts.

The wrapper returns `io::Error` for construction and `FlushError` for flush refusal. It has no domain
crate dependency and does not convert failures to an internal service error. The filesystem watcher
caller owns failure reporting and joins `Closing` using its lifecycle warning poll. Native flags are
preserved for that caller's continuity-break classification.

Validation mutation: replacing the native `FSEventStreamFlushSync` call with a no-op made
`flush_sync_delivers_a_just_written_file_before_the_five_second_latency` fail with a receive timeout
(0 passed, 1 failed). The native call was restored by editing.

Observed platform limitation: an immediate write followed by a single native flush did not deliver
the file event within one second. Neither a startup delay nor file fsync resolved it. Allowing
100 ms after the write for kernel events to reach fseventsd did, so the flush test includes that
interval within its one-second end-to-end bound. There is no ingestion delay in production code.
This test establishes flushing of fseventsd's pending batch, not immediate kernel-to-daemon ingestion
or the filesystem watcher's end-to-end absence barrier. Native stream startup also requires running
the tests outside the execution sandbox to contact the filesystem event service.
