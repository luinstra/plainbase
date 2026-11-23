//! Kotlin-compatible instant and double text.

use serde::{Serializer, ser::Error};
use serde_json::value::RawValue;
use time::OffsetDateTime;

/// JDK `Double.toString`, including its non-finite spellings.
pub fn kotlin_double_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        }
        .to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }

    let magnitude = value.abs();
    // std's `{:e}` always writes an `e` and a decimal exponent for a finite value, and NaN and infinities returned above.
    let shortest = format!("{magnitude:e}");
    let (mantissa, _) = shortest.split_once('e').expect("std scientific notation");
    let length = mantissa.bytes().filter(u8::is_ascii_digit).count();
    // JDK selects the closest shortest decimal, considering lengths 1 and 2 together, ties to even.
    // std's shortest mode can break decimal ties upward; its explicit precision rounds ties to even.
    let rounded = format!("{:.*e}", length.max(2) - 1, magnitude);
    // At powers of two the rounding interval is asymmetric; the closest decimal may fall outside it.
    // std parses its own `{:e}` output; a decimal rounded up past f64::MAX parses as infinity rather than failing,
    // so it fails the comparison and falls back.
    let rounded = if rounded.parse::<f64>().expect("std decimal number") == magnitude {
        &rounded
    } else {
        &shortest
    };
    // Both candidates are `{:e}` output, and a finite f64's decimal exponent lies within -324..=308.
    let (mantissa, exponent) = rounded.split_once('e').expect("std scientific notation");
    let exponent: i32 = exponent.parse().expect("std decimal exponent");
    let digits = mantissa.replace('.', "");
    let digits = digits.trim_end_matches('0');
    let mut out = if value.is_sign_negative() { "-" } else { "" }.to_owned();
    // JDK uses plain notation for decimal exponents -3 through 6 and always a fractional digit.
    if !(-3..7).contains(&exponent) {
        out.push_str(&digits[..1]);
        out.push('.');
        out.push_str(if digits.len() == 1 { "0" } else { &digits[1..] });
        out.push('E');
        out.push_str(&exponent.to_string());
    } else if exponent < 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
        out.push_str(digits);
    } else {
        let point = exponent as usize + 1;
        if point >= digits.len() {
            out.push_str(digits);
            out.extend(std::iter::repeat_n('0', point - digits.len()));
            out.push_str(".0");
        } else {
            out.push_str(&digits[..point]);
            out.push('.');
            out.push_str(&digits[point..]);
        }
    }
    out
}

/// `#[serde(serialize_with = "serialize_kotlin_double")]` for a protocol `f64` field.
pub fn serialize_kotlin_double<S: Serializer>(
    value: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    // serde_json's f64 formatting changes wire bytes and maps non-finite values to null.
    // RestJson refuses non-finite values instead; RawValue keeps the JDK number bytes unquoted.
    // Only serde_json's writer keeps them: `serde_json::to_value` re-parses the raw text into a number.
    if !value.is_finite() {
        // The HTTP layer answers encoding failures with a 500 internal_error;
        // the MCP search tool's JSON result handler answers with the `internal` tool result.
        return Err(S::Error::custom(format!(
            "Unexpected special floating-point value {}. By default, non-finite floating point values are prohibited because they do not conform JSON specification",
            kotlin_double_text(*value)
        )));
    }
    let raw = RawValue::from_string(kotlin_double_text(*value)).map_err(S::Error::custom)?;
    serde::Serialize::serialize(&raw, serializer)
}

/// Kotlin `Instant.toString()` for the domain's instant type, always rendered in UTC.
pub fn kotlin_instant_text(value: OffsetDateTime) -> String {
    instant_text(value.unix_timestamp(), value.nanosecond())
}

/// Format normalized epoch parts, including Kotlin's years outside `time`'s supported range.
pub fn kotlin_instant_text_from_epoch_seconds(
    seconds: i64,
    nanoseconds: u32,
) -> Result<String, KotlinInstantTextError> {
    if !(-31_557_014_167_219_200..31_556_889_864_403_200).contains(&seconds) {
        return Err(KotlinInstantTextError::OutOfRange);
    }
    if nanoseconds >= 1_000_000_000 {
        return Err(KotlinInstantTextError::NanosecondsOutOfRange);
    }
    Ok(instant_text(seconds, nanoseconds))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KotlinInstantTextError {
    #[error("Instant exceeds minimum or maximum instant")]
    OutOfRange,
    #[error("nanoseconds must be in 0..1000000000")]
    NanosecondsOutOfRange,
}

fn instant_text(seconds: i64, nanoseconds: u32) -> String {
    // Gregorian dates repeat every 400 years, so time can format the calendar within its year range.
    // Euclidean division keeps pre-epoch dates positive within a cycle, without truncation or overflow.
    const CYCLE_SECONDS: i64 = 146_097 * 86_400;
    // rem_euclid yields 0..CYCLE_SECONDS for every input, which is 1970 through 2369, inside time's year range.
    let date = OffsetDateTime::from_unix_timestamp(seconds.rem_euclid(CYCLE_SECONDS))
        .expect("a Gregorian cycle from 1970 fits time");
    let year = i64::from(date.year()) + seconds.div_euclid(CYCLE_SECONDS) * 400;
    let year = match year {
        0..=9999 => format!("{year:04}"),
        10000.. => format!("+{year}"),
        _ => format!("-{:04}", -year),
    };
    let mut out = format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}",
        u8::from(date.month()),
        date.day(),
        date.hour(),
        date.minute(),
        date.second()
    );
    // Kotlin emits fractional seconds in groups of three digits, preserving nanoseconds.
    if nanoseconds != 0 {
        out.push('.');
        if nanoseconds.is_multiple_of(1_000_000) {
            out.push_str(&format!("{:03}", nanoseconds / 1_000_000));
        } else if nanoseconds.is_multiple_of(1_000) {
            out.push_str(&format!("{:06}", nanoseconds / 1_000));
        } else {
            out.push_str(&format!("{nanoseconds:09}"));
        }
    }
    out.push('Z');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_bits(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    fn digest(hash: &mut u64, text: &str) {
        for byte in text.bytes().chain(*b"\n") {
            *hash = (*hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }

    #[test]
    fn jvm_million_doubles_and_extended_instants() {
        // Digests from tests/fixtures/KotlinTextOracle.java on JDK 25 and kotlin-stdlib 2.4.20.
        // Set PLAINBASE_KOTLIN_TEXT_ORACLE to its stdout TSV to also compare every row byte for byte.
        let mut state = 0x6a09e667f3bcc909;
        let mut hash = 0xcbf29ce484222325;
        for _ in 0..1_000_000 {
            digest(
                &mut hash,
                &kotlin_double_text(f64::from_bits(next_bits(&mut state))),
            );
        }
        assert_eq!(hash, 0xf7ec203555d6e8f5, "JDK million-double corpus");
        state = 0x6a09e667f3bcc909;
        hash = 0xcbf29ce484222325;
        for _ in 0..10_000 {
            let seconds =
                (next_bits(&mut state) % 63_113_904_031_622_400) as i64 - 31_557_014_167_219_200;
            let nanos = (next_bits(&mut state) % 1_000_000_000) as u32;
            digest(
                &mut hash,
                &kotlin_instant_text_from_epoch_seconds(seconds, nanos).unwrap(),
            );
        }
        assert_eq!(hash, 0xcac028d4c21feb77, "Kotlin extended-instant corpus");
        if let Some(path) = std::env::var_os("PLAINBASE_KOTLIN_TEXT_ORACLE") {
            use std::io::BufRead;
            let mut doubles = 0;
            let mut instants = 0;
            for line in std::io::BufReader::new(std::fs::File::open(path).unwrap()).lines() {
                let line = line.unwrap();
                let fields: Vec<_> = line.split('\t').collect();
                match fields.as_slice() {
                    ["D", bits, expected] => {
                        let bits = u64::from_str_radix(bits, 16).unwrap();
                        assert_eq!(
                            kotlin_double_text(f64::from_bits(bits)),
                            *expected,
                            "bits={bits:016x}"
                        );
                        doubles += 1;
                    }
                    ["I", seconds, nanos, expected] => {
                        assert_eq!(
                            kotlin_instant_text_from_epoch_seconds(
                                seconds.parse().unwrap(),
                                nanos.parse().unwrap()
                            )
                            .unwrap(),
                            *expected,
                            "{seconds}/{nanos}"
                        );
                        instants += 1;
                    }
                    _ => panic!("bad oracle row: {line}"),
                }
            }
            assert!(doubles >= 1_000_000);
            assert!(instants >= 10_000);
            eprintln!("JVM byte differential: {doubles} doubles, {instants} instants");
        }
    }

    #[test]
    fn double_edges_match_the_jdk() {
        for (value, expected) in [
            (f64::from_bits(1), "4.9E-324"),
            (f64::from_bits(2), "9.9E-324"),
            (f64::MIN_POSITIVE, "2.2250738585072014E-308"),
            (f64::from_bits(0x0060000000000000), "7.120236347223045E-307"),
            (f64::MAX, "1.7976931348623157E308"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (-1.0, "-1.0"),
            (0.001, "0.001"),
            (0.001f64.next_down(), "9.999999999999998E-4"),
            (0.001f64.next_up(), "0.0010000000000000002"),
            (1.0e7, "1.0E7"),
            (1.0e7f64.next_down(), "9999999.999999998"),
            (1.0e7f64.next_up(), "1.0000000000000002E7"),
            (1.0e23, "1.0E23"),
            (1_000_000_000_000_000.0 + 0.25, "1.0000000000000002E15"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "Infinity"),
            (f64::NEG_INFINITY, "-Infinity"),
        ] {
            assert_eq!(
                kotlin_double_text(value),
                expected,
                "{:016x}",
                value.to_bits()
            );
        }
    }

    #[test]
    fn double_serializer_keeps_raw_number_bytes_and_refuses_non_finite_values() {
        #[derive(serde::Serialize)]
        struct Hit {
            #[serde(serialize_with = "serialize_kotlin_double")]
            score: f64,
        }
        for value in [f64::from_bits(1), -0.0, 1.0e7, 0.001, f64::MAX] {
            assert_eq!(
                serde_json::to_string(&Hit { score: value }).unwrap(),
                format!("{{\"score\":{}}}", kotlin_double_text(value))
            );
        }
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(
                serde_json::to_string(&Hit { score: value })
                    .unwrap_err()
                    .to_string()
                    .starts_with(&format!(
                        "Unexpected special floating-point value {}.",
                        kotlin_double_text(value)
                    ))
            );
        }
    }

    #[test]
    fn instant_precision_offsets_and_extended_years_match_kotlin() {
        for (seconds, nanos, expected) in [
            (0, 0, "1970-01-01T00:00:00Z"),
            (0, 100_000_000, "1970-01-01T00:00:00.100Z"),
            (0, 120_000_000, "1970-01-01T00:00:00.120Z"),
            (0, 123_000_000, "1970-01-01T00:00:00.123Z"),
            (0, 123_400_000, "1970-01-01T00:00:00.123400Z"),
            (0, 123_456_000, "1970-01-01T00:00:00.123456Z"),
            (0, 123_456_789, "1970-01-01T00:00:00.123456789Z"),
            (-1, 1, "1969-12-31T23:59:59.000000001Z"),
            (-62_167_219_200, 0, "0000-01-01T00:00:00Z"),
            (-62_198_755_200, 0, "-0001-01-01T00:00:00Z"),
            (253_402_300_800, 0, "+10000-01-01T00:00:00Z"),
            (-31_557_014_167_219_200, 0, "-1000000000-01-01T00:00:00Z"),
            (
                31_556_889_864_403_199,
                999_999_999,
                "+1000000000-12-31T23:59:59.999999999Z",
            ),
        ] {
            assert_eq!(
                kotlin_instant_text_from_epoch_seconds(seconds, nanos).unwrap(),
                expected
            );
        }
        let local =
            OffsetDateTime::UNIX_EPOCH.to_offset(time::UtcOffset::from_hms(5, 30, 0).unwrap());
        assert_eq!(kotlin_instant_text(local), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn epoch_parts_refuse_invalid_ranges() {
        for seconds in [
            i64::MIN,
            -31_557_014_167_219_201,
            31_556_889_864_403_200,
            i64::MAX,
        ] {
            assert_eq!(
                kotlin_instant_text_from_epoch_seconds(seconds, 0),
                Err(KotlinInstantTextError::OutOfRange)
            );
        }
        assert_eq!(
            kotlin_instant_text_from_epoch_seconds(0, 1_000_000_000),
            Err(KotlinInstantTextError::NanosecondsOutOfRange)
        );
    }

    // Powers of two have an asymmetric rounding interval, which is what the fallback in `kotlin_double_text` guards.
    #[test]
    fn every_power_of_two_text_parses_back_bit_for_bit() {
        let mut hash = 0xcbf29ce484222325;
        let mut count = 0;
        for exponent in 1..=2046_u64 {
            let positive = f64::from_bits(exponent << 52);
            for value in [positive, -positive] {
                let text = kotlin_double_text(value);
                digest(&mut hash, &text);
                assert_eq!(
                    text.parse::<f64>().unwrap().to_bits(),
                    value.to_bits(),
                    "{text}"
                );
            }
            count += 1;
        }
        assert_eq!(count, 2046);
        // Double.toString on JDK 25, generated by tests/fixtures/PowerOfTwoOracle.java.
        assert_eq!(hash, 0x6cf4c7f379812425);
    }
}
