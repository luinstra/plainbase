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

Additional Rust tests cover both qualified/unqualified plain events, ordered and escaped JSON fields,
result/error/JSON-event failures, explicit mode validation, mode routing of events (plain to stdout, JSON to
stderr), byte-capability dispatch, strict UTF-8 decoding
for text-only facades, propagation of an injected event error with its source, and the supplied facade's
authority over results. The two-case fixture was transcribed from Kotlin source. Validation later ran the
adjacent Java oracle against compiled Kotlin classes of the same `CommandOutput.kt`, `TreePath.kt` and
`RootedPath.kt` sources, and its output equals `cases.json`.

All other CommandOutputFixture/CommandOutputCapture uses are fixtures for command behavior, not tests of
these output helpers. Stream flush/error-latch controls live with the shared stream in the local crate.

Recorded deviation: under a non-UTF-8 locale (`LC_ALL=C`) the JVM distribution encodes command text with the
platform charset and writes `?` per non-ASCII code point. The native binary and the Rust port always write UTF-8;
the Rust deliberately matches the native binary (the Docker image runs a UTF-8 locale anyway).

Recorded deviation: a standard descriptor closed at launch (`>&-`, `2>&-`) discards output instead of failing
publication. Rust std reopens a closed fd 0, 1 or 2 onto `/dev/null` before `main`, so writes succeed. The Kotlin
native binary exits 1 with `paths: output failed` for `paths --help >&-`; the JVM `java` launcher reported success in
a probe. Consequence for the AdoptCommand port: `adopt --write-ids 2>&-` in JSON mode writes pages with its intent
events discarded, where the Kotlin native binary refuses before any write.
