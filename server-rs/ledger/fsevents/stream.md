# Ledger: fsevents/stream

This wrapper has no Kotlin source counterpart or assigned Kotlin tests. The Kotlin WatchService
tests belong to the filesystem watcher adapter and are not claimed as ports here.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |

Rust-only tests in `stream::tests`:

- `create_rename_and_remove_are_delivered_with_canonical_paths`: live native delivery through a symlinked root, three fixture operations.
- `flush_sync_delivers_a_just_written_file_before_the_five_second_latency`: repeated native flushes with five-second latency and NoDefer disabled, four-second deadline to tolerate slow flushes while excluding natural delivery.
- `two_roots_deliver_canonical_paths_before_a_later_sentinel_in_callback_order`: one native stream over two symlinked directories, five first-root creations before a second-root sentinel, canonical paths and arrival positions within and across callback batches.
- `a_stalled_flush_times_out_refuses_another_request_and_closes_after_release`: held flush, injected deadline, immediate busy refusal and joinable shutdown.
- `an_expired_deadline_does_not_submit_a_flush`: no admission after deadline expiry.
- `drop_stops_delivery_and_releases_the_callback_channel`: native shutdown and callback lifetime.
- `a_panicking_native_callback_yields_one_terminal_died`: unwind containment and terminal failure delivery.
- `callback_copies_keep_path_bytes_unknown_flags_full_ids_and_native_order`: three frozen native callback inputs, including non-UTF-8 bytes, an unknown flag, zero and maximum IDs.
- `construction_refuses_missing_roots_and_regular_files`: typed filesystem construction errors for single and multiple roots, plus rejection of an empty path list.
- `stream_and_closing_are_safe_to_transfer_between_threads`: safe thread transfer of public handles and events.

The fixtures are hand-authored native inputs, not JVM oracle outputs. No JVM oracle is needed for
an API absent from the Kotlin implementation. `operations.tsv` and `copies.tsv` each have three
distinct cases; tests assert both counts.

The wrapper returns `io::Error` for construction and `FlushError` for flush refusal. It has no domain
crate dependency and does not convert failures to an internal service error. The filesystem watcher
caller owns failure reporting and joins `Closing` using its lifecycle warning poll. Native flags are
preserved for that caller's continuity-break classification.

`EventStream::new_paths(&[&Path])` canonicalizes and validates every directory before one
`FSEventStreamCreate` call with a CFArray containing all paths. `roots()` exposes those canonical
directories in input order; `new(&Path)` remains available and `root()` returns the first directory.
Event paths remain canonical native paths, allowing callers to distinguish content and sentinel
events. No dependencies or manifest features changed.

The callback context is transferred with `Box::into_raw` and reclaimed with `Box::from_raw` after
native release, or immediately if creation fails. It is never held in a moved Box while C retains
its pointer. Final release can run on whichever thread drops the last Arc, ordered after the
worker's last native call, shutdown and callback queue drain.

Validation mutation: replacing the native `FSEventStreamFlushSync` call with a no-op made
`flush_sync_delivers_a_just_written_file_before_the_five_second_latency` fail at the four-second
event deadline (0 passed, 1 failed, 4.01 s). Restricting the native CFArray to its first path made
`two_roots_deliver_canonical_paths_before_a_later_sentinel_in_callback_order` fail at its ten-second
event deadline (0 passed, 1 failed, 10.01 s). In one run, reversing each callback batch before
sending made the two-root test fail on its ordering assertion, not its deadline, alongside the
native-order copy test (8 passed, 2 failed). With the no-op flush and a temporary seven-second
deadline, the focused flush test passed and finished in 5.01 s (one run, including setup), while
both four-second runs failed first. Every mutation was restored by editing.
With a temporary 1.1-second worker delay before the native flush, the focused flush test passed
(1 passed, 0 failed, 1.11 s). The delay was removed after this check.

Observed platform limitation: FlushSync only triggers delivery. Already-ingested events may still
be absent from the channel when it returns, and a just-completed kernel write may not have reached
fseventsd yet. The delivery tests flush repeatedly until their target event arrives or the overall
deadline expires. The two-root test checks ordinary cross-path ordering, not the filesystem
watcher's end-to-end absence barrier under sustained load or kernel drops. Native stream startup
requires running the tests outside the execution sandbox to contact the filesystem event service.
