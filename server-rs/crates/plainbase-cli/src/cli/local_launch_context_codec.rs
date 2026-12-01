//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/LocalLaunchContextCodec.kt`.

use std::error::Error;
use std::fmt;
use std::str::Utf8Error;

use plainbase_config::ResolvedStatePaths;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[serde(deny_unknown_fields)]
pub struct LocalLaunchContext {
    pub version: i32,
    pub data_dir: String,
    pub source: String,
    pub path_mode: String,
    pub invocation_cwd: String,
}

impl LocalLaunchContext {
    pub fn from(paths: &ResolvedStatePaths) -> Result<Self, PathTextError> {
        // Never replace non-UTF-8 filesystem bytes with a different path in the public context.
        let data_dir = paths.data_dir.to_str().ok_or(PathTextError::NonUtf8Path)?;
        let invocation_cwd = paths
            .invocation_cwd
            .to_str()
            .ok_or(PathTextError::NonUtf8Path)?;
        Ok(Self {
            version: 1,
            data_dir: data_dir.to_owned(),
            source: paths.source.wire_name().to_owned(),
            path_mode: paths.path_mode().to_owned(),
            invocation_cwd: invocation_cwd.to_owned(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolFrameTooLarge;

impl fmt::Display for ProtocolFrameTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Local protocol frame exceeds its boundary")
    }
}

impl Error for ProtocolFrameTooLarge {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolWireError {
    InvalidLimit,
    TooLarge(ProtocolFrameTooLarge),
}

impl fmt::Display for ProtocolWireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimit => f.write_str("Failed requirement."),
            Self::TooLarge(error) => error.fmt(f),
        }
    }
}

impl Error for ProtocolWireError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidLimit => None,
            Self::TooLarge(error) => Some(error),
        }
    }
}

/// Boundary sizes are explicit; record framing and HTTP bodies have distinct limits.
#[derive(Debug)]
pub struct ProtocolWire;

impl ProtocolWire {
    pub fn utf8(text: &str, limit: usize) -> Result<Vec<u8>, ProtocolWireError> {
        if limit == 0 {
            return Err(ProtocolWireError::InvalidLimit);
        }
        // A Rust string contains only Unicode scalars, and its UTF-8 length bounds its UTF-16 length.
        // The byte check therefore also enforces the JVM server's preliminary UTF-16 length check.
        if text.len() > limit {
            return Err(ProtocolWireError::TooLarge(ProtocolFrameTooLarge));
        }
        Ok(text.as_bytes().to_vec())
    }

    pub fn line(text: &str, limit: usize) -> Result<Vec<u8>, ProtocolWireError> {
        let body_limit = limit
            .checked_sub(1)
            .ok_or(ProtocolWireError::InvalidLimit)?;
        let mut frame = Self::utf8(text, body_limit)?;
        frame.push(b'\n');
        Ok(frame)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathFrameTooLarge;

impl fmt::Display for PathFrameTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("path result exceeds 65536 UTF-8 bytes; use shorter absolute paths")
    }
}

impl Error for PathFrameTooLarge {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathTextError {
    EmptyFrame,
    InvalidUtf8(Utf8Error),
    NonUtf8Path,
}

impl fmt::Display for PathTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyFrame => f.write_str("frame must contain a trailing byte"),
            Self::InvalidUtf8(error) => error.fmt(f),
            Self::NonUtf8Path => f.write_str("path input cannot be represented safely; use a UTF-8 locale and valid Unicode paths"),
        }
    }
}

impl Error for PathTextError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidUtf8(error) => Some(error),
            Self::EmptyFrame | Self::NonUtf8Path => None,
        }
    }
}

/// One strict UTF-8 encoder for public command frames. LF is a byte, never a platform newline.
#[derive(Debug)]
pub struct PathWire;

impl PathWire {
    pub const MAX_BYTES: usize = 65_536;

    pub fn encode(text: &str) -> Result<Vec<u8>, PathFrameTooLarge> {
        // The constant limit is positive, so only an oversized frame can fail here.
        ProtocolWire::line(text, Self::MAX_BYTES).map_err(|_| PathFrameTooLarge)
    }

    pub fn decode(frame: &[u8]) -> Result<String, PathTextError> {
        // The JVM server drops the last byte without checking it or any embedded LF; callers own framing.
        let (_, body) = frame.split_last().ok_or(PathTextError::EmptyFrame)?;
        std::str::from_utf8(body)
            .map(str::to_owned)
            .map_err(PathTextError::InvalidUtf8)
    }

    /// Check scalars before serialization, which could otherwise escape an unpaired surrogate on the JVM.
    #[must_use]
    pub fn safe_path_text(text: &str) -> bool {
        // Unpaired surrogates cannot inhabit a Rust string; invalid filesystem bytes are refused before conversion.
        !text.contains('\u{fffd}')
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use plainbase_config::StatePathSource;

    use super::*;

    struct Case<'a> {
        name: &'a str,
        operation: &'a str,
        prefix: &'a str,
        suffix: &'a str,
        repeats: usize,
        limit: usize,
        expected: &'a str,
    }

    fn cases() -> Vec<Case<'static>> {
        let rows: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/launch-context/oracle.tsv"
        ))
        .split_terminator('\n')
        .map(|row| {
            let fields: Vec<_> = row.split('\t').collect();
            assert_eq!(fields.len(), 7);
            Case {
                name: fields[0],
                operation: fields[1],
                prefix: fields[2],
                suffix: fields[3],
                repeats: fields[4].parse().unwrap(),
                limit: fields[5].parse().unwrap(),
                expected: fields[6],
            }
        })
        .collect();
        assert_eq!(rows.len(), 22);
        rows
    }

    fn units(hex: &str) -> Vec<u16> {
        if hex == "-" {
            return Vec::new();
        }
        assert_eq!(hex.len() % 4, 0);
        (0..hex.len())
            .step_by(4)
            .map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap())
            .collect()
    }

    fn text(case: &Case<'_>) -> Result<String, std::string::FromUtf16Error> {
        let prefix = String::from_utf16(&units(case.prefix))?;
        let suffix = String::from_utf16(&units(case.suffix))?;
        Ok(prefix + &suffix.repeat(case.repeats))
    }

    fn bytes(hex: &str) -> Vec<u8> {
        if hex == "-" {
            return Vec::new();
        }
        assert_eq!(hex.len() % 2, 0);
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn protocol_body_and_line_limits_match_the_jvm() {
        for case in cases()
            .into_iter()
            .filter(|case| matches!(case.operation, "utf8" | "line"))
        {
            let Ok(text) = text(&case) else {
                // The JVM encoder refuses these before publishing; Rust strings exclude them altogether.
                assert_eq!(case.expected, "CharacterCodingException");
                continue;
            };
            let result = if case.operation == "utf8" {
                ProtocolWire::utf8(&text, case.limit)
            } else {
                ProtocolWire::line(&text, case.limit)
            };
            match result {
                Ok(bytes) => {
                    assert_eq!(
                        format!("ok:{}", bytes.len()),
                        case.expected,
                        "{}",
                        case.name
                    );
                    let body = if case.operation == "line" {
                        assert_eq!(bytes.last(), Some(&b'\n'));
                        &bytes[..bytes.len() - 1]
                    } else {
                        &bytes[..]
                    };
                    assert_eq!(body, text.as_bytes(), "{}", case.name);
                }
                Err(ProtocolWireError::InvalidLimit) => {
                    assert_eq!(case.expected, "IllegalArgumentException", "{}", case.name)
                }
                Err(ProtocolWireError::TooLarge(error)) => {
                    assert_eq!(case.expected, "ProtocolFrameTooLarge", "{}", case.name);
                    assert_eq!(
                        error.to_string(),
                        "Local protocol frame exceeds its boundary"
                    );
                }
            }
        }
    }

    #[test]
    fn exact_command_byte_boundary_includes_lf_and_multibyte_text() {
        for case in cases()
            .into_iter()
            .filter(|case| case.operation == "line" && case.limit == PathWire::MAX_BYTES)
        {
            let text = text(&case).unwrap();
            if case.expected == "ProtocolFrameTooLarge" {
                let error = PathWire::encode(&text).unwrap_err();
                assert_eq!(
                    error.to_string(),
                    "path result exceeds 65536 UTF-8 bytes; use shorter absolute paths"
                );
            } else {
                let frame = PathWire::encode(&text).unwrap();
                assert_eq!(
                    format!("ok:{}", frame.len()),
                    case.expected,
                    "{}",
                    case.name
                );
                assert_eq!(PathWire::decode(&frame).unwrap(), text);
                assert_eq!(frame.last(), Some(&10));
            }
        }

        let text = String::from("ü") + &"x".repeat(PathWire::MAX_BYTES - 3);
        let error = PathWire::encode(&(text + "ü")).unwrap_err();
        assert_eq!(error, PathFrameTooLarge);
        assert_eq!(
            error.to_string(),
            "path result exceeds 65536 UTF-8 bytes; use shorter absolute paths"
        );
    }

    #[test]
    fn live_scalar_guard_preserves_astral_paths_and_refuses_replacement_and_unpaired_surrogates() {
        for case in cases().into_iter().filter(|case| case.operation == "safe") {
            match text(&case) {
                Ok(text) => assert_eq!(
                    PathWire::safe_path_text(&text).to_string(),
                    case.expected,
                    "{}",
                    case.name
                ),
                Err(_) => assert_eq!(case.expected, "false"),
            }
        }
    }

    #[test]
    fn decode_is_strict_utf8_and_drops_exactly_one_byte_like_the_jvm() {
        for case in cases()
            .into_iter()
            .filter(|case| case.operation == "decode")
        {
            let frame = bytes(case.prefix);
            match PathWire::decode(&frame) {
                Ok(text) => {
                    let expected = case.expected.strip_prefix("text:").unwrap();
                    assert_eq!(
                        text,
                        String::from_utf16(&units(expected)).unwrap(),
                        "{}",
                        case.name
                    );
                }
                Err(PathTextError::EmptyFrame) => {
                    assert_eq!(case.expected, "IndexOutOfBoundsException")
                }
                Err(PathTextError::InvalidUtf8(_)) => {
                    assert_eq!(case.expected, "CharacterCodingException")
                }
                Err(error) => panic!("{}: {error}", case.name),
            }
        }
    }

    #[test]
    fn launch_context_keeps_the_serialized_field_order_and_both_path_sources() {
        let contexts: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/launch-context/context-lines.jsonl"
        ))
        .split_terminator('\n')
        .collect();
        assert_eq!(contexts.len(), 2);
        for expected_line in contexts {
            let expected: LocalLaunchContext = serde_json::from_str(expected_line).unwrap();
            let source = if expected.source == "data_dir_env" {
                StatePathSource::DataDirEnv
            } else {
                StatePathSource::HomeEnv
            };
            let paths = ResolvedStatePaths {
                data_dir: PathBuf::from(&expected.data_dir),
                invocation_cwd: PathBuf::from(&expected.invocation_cwd),
                source,
            };
            let context = LocalLaunchContext::from(&paths).unwrap();
            assert_eq!(context, expected);
            let encoded = serde_json::to_string(&context).unwrap();
            assert_eq!(encoded, expected_line);
            assert_eq!(
                serde_json::from_str::<LocalLaunchContext>(&encoded).unwrap(),
                context
            );
        }
    }

    #[test]
    fn launch_context_refuses_unknown_fields() {
        let json = r#"{"version":1,"dataDir":"/data","source":"data_dir_env","pathMode":"absolute","invocationCwd":"/cwd","unexpected":true}"#;
        let error = serde_json::from_str::<LocalLaunchContext>(json).unwrap_err();
        assert!(error.to_string().starts_with("unknown field `unexpected`"));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_filesystem_paths_are_refused_without_lossy_replacement() {
        use std::os::unix::ffi::OsStringExt;

        let invalid: String = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/launch-context/non-utf8-path.json"
        )))
        .unwrap();
        let invalid = PathBuf::from(std::ffi::OsString::from_vec(bytes(&invalid)));
        let mut paths = ResolvedStatePaths {
            data_dir: invalid.clone(),
            invocation_cwd: PathBuf::from("/cwd"),
            source: StatePathSource::DataDirEnv,
        };
        assert_eq!(
            LocalLaunchContext::from(&paths),
            Err(PathTextError::NonUtf8Path)
        );
        paths.data_dir = PathBuf::from("/data");
        paths.invocation_cwd = invalid;
        let error = LocalLaunchContext::from(&paths).unwrap_err();
        assert_eq!(error, PathTextError::NonUtf8Path);
        assert_eq!(
            error.to_string(),
            "path input cannot be represented safely; use a UTF-8 locale and valid Unicode paths"
        );
    }
}
