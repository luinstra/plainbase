# Ledger: cli/cli

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| nativeTest/frameworks/cli/LocalLaunchContextNativeTest.kt | shared UTF8 encoder reports malformed input without replacement | not applicable | The exact inputs contain lone high/low UTF-16 surrogates, which cannot inhabit Rust str. The source-derived JDK corpus retains both original inputs and encoder refusals; protocol_body_and_line_limits_match_the_jvm asserts they cannot become Rust strings. Strict malformed UTF-8 byte decoding is exercised separately by decode_is_strict_utf8_and_drops_exactly_one_byte_like_the_jvm, including surrogate UTF-8 and a lone continuation byte. |
| nativeTest/frameworks/cli/LocalLaunchContextNativeTest.kt | exact command byte boundary includes LF and multibyte text | `local_launch_context_codec::tests::exact_command_byte_boundary_includes_lf_and_multibyte_text` | Ported, same ü followed by MAX_BYTES - 3 x characters, exact 65536-byte frame, round-trip and LF, plus the original text + x and text + ü overshoots. The text + ü input is built directly in the test and asserts PathFrameTooLarge with its exact message. Adds empty, ASCII exact and 65536-byte ASCII body cases from the fixture. PathFrameTooLarge remains distinct: PathsCommand.runAsMain catches it for SIZE_ERROR, and refuse catches it to replace an oversized diagnostic. The command is still unported. |
| nativeTest/frameworks/cli/LocalLaunchContextNativeTest.kt | live scalar guard preserves astral paths and refuses replacement and unpaired surrogates | `local_launch_context_codec::tests::live_scalar_guard_preserves_astral_paths_and_refuses_replacement_and_unpaired_surrogates` | Ported for the identical /valid 🌲 and /U+FFFD inputs. Lone high/low surrogate rows are refused by String::from_utf16 because str cannot represent them; they cannot reach safe_path_text. Non-UTF-8 filesystem paths return PathTextError::NonUtf8Path before context serialization. LocalLaunchContextValidator.observe's failed scalar requirement reaches PathsCommand.runAsMain's IllegalArgumentException arm with the fixed unsafe-path message; that caller remains unported. |
| frameworks/local/LifecycleFramesTest.kt | launch gets its own bound while its required original context keeps the independent 64KiB projection bound | not applicable | The private launch frame and its original launch-context projection enforced independent size bounds, including the 64 KiB projection limit. The desktop ruling drops the local server framework and private companion or lifecycle protocol (designs/desktop-model.md:30-35). The public command limit is tested directly by `local_launch_context_codec::tests::protocol_body_and_line_limits_match_the_jvm`. |
| frameworks/cli/CommandOutputTest.kt | result and error preserve their exact channels and newline contract | `command_output::tests::result_and_error_preserve_their_exact_channels_and_newline_contract` | Ported, same inputs and output bytes. |
| frameworks/cli/CommandOutputTest.kt | plain intent retains the legacy transcript and supports an unqualified single root | `command_output::tests::plain_intent_retains_the_legacy_transcript_and_supports_an_unqualified_single_root` | Ported, same intent and unqualified transcript. |
| frameworks/cli/CommandOutputTest.kt | container intent is one typed JSON line on its dedicated stream | `command_output::tests::container_intent_is_one_typed_json_line_on_its_dedicated_stream` | Ported, same intent, fields, single LF and forbidden-field assertions. |
| frameworks/cli/CommandOutputTest.kt | a failed checked intent stream fails closed | `command_output::tests::a_failed_checked_intent_stream_fails_closed` | Ported, writer returns the same closed IO failure; publication returns the `PublicationFailed` capability error (asserted by variant) instead of throwing. |
| frameworks/cli/AdoptCommandTest.kt | adopt --write-ids intent-logs then materializes; a second run reports zero writes | deferred | Asserts the plain sink's `intent: write id` transcript (:111) and its absence on the second run (:121) through CommandOutputCapture. Needs AdoptCommand and its adapters. The transcript bytes are pinned directly by `plain_intent_retains_the_legacy_transcript_and_supports_an_unqualified_single_root`. |
| frameworks/cli/AdoptCommandNativeTest.kt | adopt --write-ids assigns 16-byte ids and a second run performs zero writes | deferred | A native-image test that asserts `intent: write id` (:50) and its absence on the second run (:72) through `NativeCommandOutputCapture`. `LocalContentStore` and the file-backed app DB are ported. The remaining blocker is the `AdoptCommand` port. |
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
| frameworks/cli/PathsCommandNativeTest.kt | US ASCII PrintStreams publish exact Unicode UTF8 JSON and help bytes | deferred | Needs PathsCommand, ConfigLoader and filesystem command fixture. Rust-only byte sink test checks exact Unicode bytes and one supplied LF, without command JSON or help generation. |
| frameworks/cli/PathsCommandNativeTest.kt | whole legacy diagnostic is Unicode UTF8 and controls become exactly one escaped line | deferred | Needs PathsCommand, ConfigLoader and filesystem fixture. |
| frameworks/cli/PathsCommandNativeTest.kt | argument errors have no result and exact status two usage | deferred | Needs PathsCommand argument/status handling. |
| frameworks/cli/PathsCommandNativeTest.kt | unsafe contributing scalars refuse before legacy observation and explicit ignores HOME | deferred | Needs PathsCommand, ConfigLoader and legacy filesystem observation. Its direct `PathWire.safePathText("/cwd/$bad")` checks: the U+FFFD value is covered by `local_launch_context_codec::tests::live_scalar_guard_preserves_astral_paths_and_refuses_replacement_and_unpaired_surrogates`; the lone-surrogate values cannot form a Rust str. |
| frameworks/cli/PathsCommandNativeTest.kt | new boundary translates invalid path errors safely and CWD error is seam only | deferred | Needs PathsCommand, ConfigLoader and its invocation-path boundary. |
| frameworks/cli/PathsCommandNativeTest.kt | oversized result and legacy diagnostic refuse before stdout publication | deferred | Needs PathsCommand and legacy diagnostic generation; the PathWire byte limits it relies on are ported and tested in `local_launch_context_codec`. |
| frameworks/cli/PathsCommandNativeTest.kt | runtime only legacy entries and proven alias succeed but both populated refuse | deferred | Needs PathsCommand, ConfigLoader and filesystem identity checks. |
| frameworks/cli/PathsCommandNativeTest.kt | permission denied inspection refuses at command boundary when permissions apply | deferred | Needs PathsCommand and its filesystem permission fixture. |
| frameworks/cli/PathsCommandNativeTest.kt | byte sink reports swallowed write and flush IOExceptions ordinary exceptions and error flags | `paths_command_output::tests::byte_sink_reports_swallowed_write_and_flush_ioexceptions_ordinary_exceptions_and_error_flags` | Ported over Rust Write: same UTF-8 frame, write/flush/ordinary failure lanes return false, a sticky failure remains false, fatal panic escapes. Rust adapters return ordinary failures as io::Error; the JVM checkError override is represented by a first-write error followed by successful writes, retaining the stream error flag. |
| frameworks/cli/PathsCommandNativeTest.kt | broken stdout stderr or both return one with no result retry or recursive diagnostic | deferred | Needs PathsCommand.runAsMain status/retry policy; the sink itself has no status or diagnostic retry policy. |
| frameworks/cli/PathsCommandNativeTest.kt | unexpected ordinary failure emits only a fixed diagnostic | deferred | Needs PathsCommand and throwing environment-map fixture. |
| PathsCliTest.kt | forced ASCII process streams preserve Unicode bytes with UTF8 invocation input | deferred | A child-process test of main with `-Dstdout.encoding=US-ASCII` and `-Dstderr.encoding=US-ASCII`: the `paths --json` result and refusal bytes through `systemPathsByteOutput` equal the default-encoding run, and `-Dplainbase.commandEvents=invalid` is never read on the paths dispatch. Needs Application's main dispatch, PathsCommand and the child-process harness. |
| PathsCliTest.kt | paths CLI argument and contributing input failures keep streams separate | deferred | A child-process test of main: usage and refusal diagnostics reach only stderr and help only stdout through `systemPathsByteOutput`. Needs Application's main dispatch, PathsCommand and the child-process harness. |
| frameworks/cli/S3SmokeCommandTest.kt | an http endpoint is refused as a usage error (never SigV4 creds over cleartext) unless the insecure override is set | `cli::s3_smoke_command::tests::an_http_endpoint_is_refused_as_a_usage_error_never_sigv4_creds_over_cleartext_unless_the_insecure_override_is_set` | ported, same endpoint and refusal assertions |
| frameworks/cli/S3SmokeCommandTest.kt | a non-URL endpoint is refused as a usage error | `cli::s3_smoke_command::tests::a_non_url_endpoint_is_refused_as_a_usage_error` | ported, same input and refusal assertion |
| frameworks/cli/S3SmokeCommandTest.kt | a negative PLAINBASE_SMOKE_SOAK_GETS is a usage error (never a silent skip) | `cli::s3_smoke_command::tests::a_negative_plainbase_smoke_soak_gets_is_a_usage_error_never_a_silent_skip` | ported, same input and refusal assertion |
| frameworks/cli/S3SmokeCommandTest.kt | a non-integer PLAINBASE_SMOKE_SOAK_GETS is a usage error (never a silent coerce to 100) | `cli::s3_smoke_command::tests::a_non_integer_plainbase_smoke_soak_gets_is_a_usage_error_never_a_silent_coerce_to_100` | ported, same input and refusal assertion |
| frameworks/cli/S3SmokeCommandTest.kt | missing required env is a usage error naming the gaps | `cli::s3_smoke_command::tests::missing_required_env_is_a_usage_error_naming_the_gaps` | ported, same empty environment; strengthened to assert exact ordered gaps |
| frameworks/cli/S3SmokeCommandTest.kt | any argument is a usage error (config comes from env, never argv) | `cli::s3_smoke_command::tests::any_argument_is_a_usage_error_config_comes_from_env_never_argv` | ported, same --bogus argument and usage assertion |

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

Additional Rust tests cover the full local-peer transcript (22-character probe-name column, UUIDv4 prefix, raw
paginated captures, conditional writes and idempotent deletion), capture-before-parse refusal, stale-CAS mutation,
wrong space encoding and the independent raw survivor check, non-blocking soak failure, exact soak count, strict
configuration acceptance and output-independent condition errors. No assigned Kotlin tests are deferred or inapplicable.
The duration fixture contains 26 values generated with the adjacent Java oracle against kotlin-stdlib 2.4.20.

The local peer explicitly restores blocking mode on accepted sockets, including macOS's inherited O_NONBLOCK.
Its request reads share a five-second deadline; writes have five-second socket timeouts and the accept loop polls
the stop flag. `a_put_without_an_etag_prints_the_exact_kotlin_failure_class` pins the exact missing-ETag FAIL line
and cleanup. `capture_paths_match_the_jvm_path_of_oracle` pins Path.of separator normalization, retaining interior
dot segments and the root slash; the full transcript also exercises repeated/trailing separators and a dot segment.
`an_out_of_range_endpoint_port_fails_construction_after_the_headers` pins the constructor error and both header
lines. `transport_chains_skip_duplicate_messages_and_keep_distinct_causes` pins adjacent cause deduplication.
`capture_directory_and_file_failures_keep_the_path_and_still_cleanup` covers capture directory and page-open errors and cleanup.
The capture Path.of value is shared by printing, creation and page writes. Directory creation follows the JDK's
initial mkdir/check, absolute ancestor search and normalized relativize fallback, while writes retain dot segments.
`capture_missing_and_existing_dot_paths_match_jdk_creation_and_writes` covers missing repeated-separator/trailing-dot
paths, interior dots, missing and existing parent-segment paths, existing trailing-dot paths and both raw pages.
`capture_missing_parent_segment_creates_only_the_normalized_destination_then_refuses_the_write` confirms that
newpar/../after creates after without newpar, then fails writing the first page and still cleans the bucket.

Errors: probe checks, client calls, capture I/O and probe-output publication are caught by S3SmokeCommand's probe
runCatching. Soak and cleanup have their own runCatching boundaries. Configuration/output publication outside those
bodies and client/runtime construction propagate as S3SmokeError, whose variants preserve ClientError,
CommandOutputError and std::io::Error. No conversion to ServiceError or Internal is made.
Kotlin catch site for these: none. `Application.kt:122` calls `S3SmokeCommand.runAsMain` with no catch, so the
exception escapes main, the JVM prints its stack trace on stderr and the process exits 1. Observed with
`PLAINBASE_SMOKE_ENDPOINT=https://127.0.0.1:99999` (accepted by the endpoint check): both `s3-smoke:` header lines
on stdout, then `URLParserException` from the S3ObjectClient constructor, exit 1. The main-dispatch port prints the
error on stderr and exits 1 for every S3SmokeError.
The constructor now refuses an out-of-range endpoint port as ClientError::Protocol with the Kotlin cause text:
`Port must be between 0 and 65535, or 0 if not set. Provided: 99999`.
ObjectIo::new eagerly loads platform TLS trust roots and fails if none load, even for an http endpoint; Kotlin
loads TLS lazily. This construction-time difference is retained.

Recorded output change: runtime=rust. Check failures retain IllegalStateException. Status and response-validation
failures (missing ETag/Content-Length, explicit truncation and body caps) retain ObjectStoreException in the CLI chain.
Rust transport/TLS/OS/output errors cannot reproduce JVM concrete class names or platform-dependent messages;
native causes retain distinct messages, skipping adjacent duplicates. Capture I/O retains IOException rather than
JVM subclasses such as AccessDeniedException or FileAlreadyExistsException, while preserving their message rule.
Directory and page-open errors use a bare path for AccessDenied, NoSuchFile and FileAlreadyExists. Other directory or page-open errors use `<path>: <reason>` (for example `<path>: Is a directory` or `<path>: Not a directory`).
Page write and close failures use only the OS reason. Capture errors omit Rust's os-error suffix.
`capture_io_messages_follow_jdk_bare_path_and_reason_rules` pins only the open-error mapping, including EPERM's reason. `capture_write_failure_reports_only_the_os_reason` exercises the shared write and close mapping with an injected write failure. The
capture failure peer test checks existing files, page directories and non-directory parents using system tempdirs.
Invalid redirect ports retain URLParserException and the IllegalArgumentException range cause rather than the
generic native ClientError class; they fail without retrying.
LIST parse-refusal texts inherit the
already recorded XML-library deviation in plainbase-objectstore. Elapsed wall-clock measurements are inherently
variable; their spelling is checked against the JVM duration oracle. Real-provider TLS, credentials and AWS/R2
space-encoding qualification remain operator-run gates.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
| none (Rust-only) | captured page close failure | `cli::s3_smoke_command::tests::capture_close_failure_reports_the_page_and_leaves_its_bytes_on_disk` | injected EIO reaches the probe's capture error mapping and renders only the OS reason. The capture retains its written bytes and the earlier page survives. Dropping the descriptor returned success |
