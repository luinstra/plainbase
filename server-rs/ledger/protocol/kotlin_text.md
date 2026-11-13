# Ledger: protocol/kotlin_text

This is the Rust-only `pr-text` job. It has no assigned Kotlin source files or Kotlin tests, so no Kotlin test was
ported, deferred or modified. DTO golden and native round-trip tests remain with the DTO jobs that own their adapters.

| Kotlin file | Kotlin test name | Rust test | reason |
| --- | --- | --- | --- |

Rust-only tests:

- `double_edges_match_the_jdk`: minimum subnormals, minimum normal, maximum finite, signed zero, both notation
  boundaries and their neighbors, and non-finite spellings.
- `double_serializer_keeps_raw_number_bytes_and_refuses_non_finite_values`: raw numeric field serialization and
  non-finite refusal instead of serde_json's null.
- `instant_precision_offsets_and_extended_years_match_kotlin`: UTC, grouped fractional seconds, pre-epoch values,
  year zero, negative years, year 10000, and Kotlin's minimum and maximum instants.
- `epoch_parts_refuse_invalid_ranges`: reject invalid normalized epoch parts at the public formatter boundary.
- `jvm_million_doubles_and_extended_instants`: deterministic JDK 25 / kotlin-stdlib 2.4.20 corpus digests for one
  million random double bit patterns and 10000 full-range instants. The checked-in Java oracle emits a TSV for exact
  row-by-row comparison when `PLAINBASE_KOTLIN_TEXT_ORACLE` names its output; the digests always run without Java.
  The TSV also covers the first 1024 subnormals, every finite binary exponent boundary and its neighbors with both
  signs, decimal notation boundaries, and explicit instant precision/year extremes.

`time` cannot construct years outside -9999 through 9999 with its pinned features. The epoch-parts formatter covers
Kotlin's complete instant range without changing the domain instant type or adding dependencies. Its nanosecond
validation is a Rust boundary for already-normalized parts, not Kotlin's normalizing `fromEpochSeconds` constructor.

Non-finite JSON values are refused. The serde error includes the Kotlin diagnostic's core explanation; it cannot
include kotlinx.serialization's surrounding output buffer and suggested JsonBuilder configuration.

The job entry names the differential but no mutation. The local red control removes the JDK two-digit selection
for a one-digit shortest decimal: `double_edges_match_the_jdk` must fail on `Double.MIN_VALUE` before restoration.
