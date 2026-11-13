# Ledger: local/cli

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |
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

Rust-only tests check separate output channels, exact Unicode bytes and a single supplied LF, plus the
explicit flush followed by checkError's own flush. Dropping the explicit flush makes
`explicit_flush_precedes_the_flushing_health_check` fail, because its writer fails on the second flush.

Rust writers expose no text charset or JVM unchecked Exception class. Ordinary adapter failures use
io::Error and are suppressed into the checked boolean; panics correspond to fatal Kotlin Errors and
escape. No thread-interruption counterpart exists. Stream errors stay latched across cloned handles.
