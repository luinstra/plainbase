# Ledger: cli/cli

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| frameworks/cli/CommandOutputTest.kt | result and error preserve their exact channels and newline contract | `command_output::tests::result_and_error_preserve_their_exact_channels_and_newline_contract` | Ported, same inputs and output bytes. |
| frameworks/cli/CommandOutputTest.kt | plain intent retains the legacy transcript and supports an unqualified single root | `command_output::tests::plain_intent_retains_the_legacy_transcript_and_supports_an_unqualified_single_root` | Ported, same intent and unqualified transcript. |
| frameworks/cli/CommandOutputTest.kt | container intent is one typed JSON line on its dedicated stream | `command_output::tests::container_intent_is_one_typed_json_line_on_its_dedicated_stream` | Ported, same intent, fields, single LF and forbidden-field assertions. |
| frameworks/cli/CommandOutputTest.kt | a failed checked intent stream fails closed | `command_output::tests::a_failed_checked_intent_stream_fails_closed` | Ported, writer returns the same closed IO failure; publication returns the `PublicationFailed` capability error (asserted by variant) instead of throwing. |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids intent-logs then materializes; a second run reports zero writes | deferred | Asserts the plain sink's `intent: write id` transcript (:111) and its absence on the second run (:121) through CommandOutputCapture. Needs AdoptCommand and its adapters. The transcript bytes are pinned directly by `plain_intent_retains_the_legacy_transcript_and_supports_an_unqualified_single_root`. |
| frameworks/cli/AdoptCommandNativeTest.kt | adopt --write-ids assigns 16-byte ids and a second run performs zero writes | deferred | A native-image test; asserts `intent: write id` (:50) and its absence on the second run (:72) through NativeCommandOutputCapture. Needs AdoptCommand, LocalContentStore, the file-backed app DB and the native gate. |
| PathsCliTest.kt | unknown command usage includes the new public paths command | deferred | A child-process test of main: the usage diagnostic goes through `systemCommandOutput().error` and the test asserts the exact stderr bytes, one LF and an empty stdout. Needs Application's main dispatch and the child-process harness. |
| frameworks/cli/AdoptCommandTest.kt | a failed intent publication prevents the following page write | deferred | Needs AdoptCommand, its filesystem/database fixture and adoption wiring. The Rust-only injected sink test covers failure propagation through StreamCommandOutput only. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled output respects a supplied text-only decorator around the byte-capable stream | deferred | Needs RootCommand, enrollment and rootFixture. Rust-only `encoded_capability_preserves_bytes_and_text_only_decorators_keep_authority` covers the output boundary directly. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled preview checked output failure never resends or rolls back | deferred | Needs RootCommand, enrollment, persisted tree and preview harness. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled preview checked output Error never resends or rolls back | deferred | Same unported command and state harness. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled confirm checked output failure never resends or rolls back | deferred | Same unported command and state harness. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled confirm checked output Error never resends or rolls back | deferred | Same unported command and state harness. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled root preview preserves exact UTF8 on ASCII stdout | deferred | Needs RootCommand and enrollment harness; Rust-only byte-capability test checks exact UTF-8 output directly. Rust byte writers have no text charset. |
| frameworks/cli/EnrolledRootCommandTest.kt | enrolled root confirm preserves exact UTF8 on ASCII stdout | deferred | Same unported command and enrollment harness. |
| frameworks/cli/EnrolledRootNativeTest.kt | enrolled Unicode review uses checked UTF8 bytes even with ASCII stdout | deferred | Needs native enrollment, RootCommand and LocalProvisionTransaction; direct byte-capability assertions do not establish integrated enrollment behavior. |
| frameworks/cli/CommandOutputFixture.kt | fixture helpers (no tests) | not applicable | CommandOutputFixture is ported as a private capture helper in the output tests. CommandOutputCapture's nested JVM ThreadLocal adapter serves legacy command tests, not production behavior, and is not required for these injected-stream tests. |
| frameworks/cli/PathsCommandNativeTest.kt | US ASCII PrintStreams publish exact Unicode UTF8 JSON and help bytes | deferred | Needs PathsCommand, PathWire, ConfigLoader and filesystem command fixture. Rust-only byte sink test checks exact Unicode bytes and one supplied LF, without command JSON or help generation. |
| frameworks/cli/PathsCommandNativeTest.kt | whole legacy diagnostic is Unicode UTF8 and controls become exactly one escaped line | deferred | Needs PathsCommand, PathWire, ConfigLoader and filesystem fixture. |
| frameworks/cli/PathsCommandNativeTest.kt | argument errors have no result and exact status two usage | deferred | Needs PathsCommand argument/status handling. |
| frameworks/cli/PathsCommandNativeTest.kt | unsafe contributing scalars refuse before legacy observation and explicit ignores HOME | deferred | Needs PathsCommand, PathWire, ConfigLoader and legacy filesystem observation. |
| frameworks/cli/PathsCommandNativeTest.kt | new boundary translates invalid path errors safely and CWD error is seam only | deferred | Needs PathsCommand, ConfigLoader and its invocation-path boundary. |
| frameworks/cli/PathsCommandNativeTest.kt | oversized result and legacy diagnostic refuse before stdout publication | deferred | Needs PathsCommand, PathWire byte limits and legacy diagnostic generation. |
| frameworks/cli/PathsCommandNativeTest.kt | runtime only legacy entries and proven alias succeed but both populated refuse | deferred | Needs PathsCommand, ConfigLoader and filesystem identity checks. |
| frameworks/cli/PathsCommandNativeTest.kt | permission denied inspection refuses at command boundary when permissions apply | deferred | Needs PathsCommand and its filesystem permission fixture. |
| frameworks/cli/PathsCommandNativeTest.kt | byte sink reports swallowed write and flush IOExceptions ordinary exceptions and error flags | `paths_command_output::tests::byte_sink_reports_swallowed_write_and_flush_ioexceptions_ordinary_exceptions_and_error_flags` | Ported over Rust Write: same UTF-8 frame, write/flush/ordinary failure lanes return false, a sticky failure remains false, fatal panic escapes. Rust adapters return ordinary failures as io::Error; the JVM checkError override is represented by a first-write error followed by successful writes, retaining the stream error flag. |
| frameworks/cli/PathsCommandNativeTest.kt | broken stdout stderr or both return one with no result retry or recursive diagnostic | deferred | Needs PathsCommand.runAsMain status/retry policy; the sink itself has no status or diagnostic retry policy. |
| frameworks/cli/PathsCommandNativeTest.kt | unexpected ordinary failure emits only a fixed diagnostic | deferred | Needs PathsCommand and throwing environment-map fixture. |
| PathsCliTest.kt | forced ASCII process streams preserve Unicode bytes with UTF8 invocation input | deferred | A child-process test of main with `-Dstdout.encoding=US-ASCII` and `-Dstderr.encoding=US-ASCII`: the `paths --json` result and refusal bytes through `systemPathsByteOutput` equal the default-encoding run, and `-Dplainbase.commandEvents=invalid` is never read on the paths dispatch. Needs Application's main dispatch, PathsCommand and the child-process harness. |
| PathsCliTest.kt | paths CLI argument and contributing input failures keep streams separate | deferred | A child-process test of main: usage and refusal diagnostics reach only stderr and help only stdout through `systemPathsByteOutput`. Needs Application's main dispatch, PathsCommand and the child-process harness. |

Additional Rust tests cover both qualified/unqualified plain events, ordered and escaped JSON fields,
result/error/JSON-event failures, explicit mode validation, mode routing of events (plain to stdout, JSON to
stderr), byte-capability dispatch, strict UTF-8 decoding
for text-only facades, propagation of an injected event error with its source, and the supplied facade's
authority over results. The two-case fixture was transcribed from Kotlin source. Validation later ran the
adjacent Java oracle against compiled Kotlin classes of the same `CommandOutput.kt`, `TreePath.kt` and
`RootedPath.kt` sources, and its output equals `cases.json`.

All other CommandOutputFixture/CommandOutputCapture uses are fixtures for command behavior, not tests of
these output helpers. Stream flush/error-latch controls live with the shared stream in paths_command_output.

Recorded deviation: under a non-UTF-8 locale (`LC_ALL=C`) the JVM distribution encodes command text with the
platform charset and writes `?` per non-ASCII code point. The native binary and the Rust port always write UTF-8;
the Rust deliberately matches the native binary (the Docker image runs a UTF-8 locale anyway).

Recorded deviation: a standard descriptor closed at launch (`>&-`, `2>&-`) discards output instead of failing
publication. Rust std reopens a closed fd 0, 1 or 2 onto `/dev/null` before `main`, so writes succeed. The Kotlin
native binary exits 1 with `paths: output failed` for `paths --help >&-`; the JVM `java` launcher reported success in
a probe. Consequence for the AdoptCommand port: `adopt --write-ids 2>&-` in JSON mode writes pages with its intent
events discarded, where the Kotlin native binary refuses before any write.

Rust-only tests check separate output channels, exact Unicode bytes and a single supplied LF, plus the
explicit flush followed by checkError's own flush. Dropping the explicit flush makes
`explicit_flush_precedes_the_flushing_health_check` fail, because its writer fails on the second flush.

Rust writers expose no text charset or JVM unchecked Exception class. Ordinary adapter failures use
io::Error and are suppressed into the checked boolean; panics correspond to fatal Kotlin Errors and
escape. No thread-interruption counterpart exists. Stream errors stay latched across cloned handles.
