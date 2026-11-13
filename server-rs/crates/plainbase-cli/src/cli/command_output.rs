//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/CommandOutput.kt`.
//!
//! Text is always encoded as UTF-8, like the native binary; under `LC_ALL=C` the JVM writes `?` per non-ASCII code point.

use std::error::Error;
use std::fmt;

use plainbase_domain::root::RootedPath;
use plainbase_local::cli::{CommandStream, PathsByteOutput, StreamPathsByteOutput};

/// Deterministic command results/errors plus the checked pre-write command-event channel.
pub trait CommandOutput: Send + Sync {
    /// Callers pass Kotlin's defaults explicitly: empty text and newline = true.
    fn result(&self, text: &str, newline: bool) -> Result<(), CommandOutputError>;
    fn error(&self, text: &str) -> Result<(), CommandOutputError>;
    fn intent(&self, event: &WriteIntent) -> Result<(), CommandOutputError>;

    /// Only an explicitly byte-capable facade opts in; a text decorator keeps its result override.
    fn encoded_output(&self) -> Option<&dyn EncodedCommandOutput> {
        None
    }
}

/// Explicit capability: plain CommandOutput delegation must retain a decorator's result override.
pub trait EncodedCommandOutput: CommandOutput {
    fn encoded_result(&self, frame: &[u8]) -> bool;
}

/// Encoded review frames already include their single LF. The supplied facade owns output.
// hazard 11: Kotlin's strict decode or result can throw; the call at RootCommand.kt:135 runs under
// runControlled (:87-98), which contains a non-Error failure as a logged "root failed" and exit 1.
// Keep them as errors rather than turning them into false or panics.
pub fn publish_encoded_result(
    output: &dyn CommandOutput,
    frame: &[u8],
) -> Result<bool, CommandOutputError> {
    if let Some(encoded) = output.encoded_output() {
        return Ok(encoded.encoded_result(frame));
    }
    let text = std::str::from_utf8(frame).map_err(CommandOutputError::InvalidUtf8)?;
    output.result(text, false)?;
    Ok(true)
}

/// The deliberately allowlisted adoption event cannot carry arbitrary or secret-bearing fields.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WriteIntent {
    pub page_id: String,
    pub page: RootedPath,
    pub qualify_root: bool,
}

/// Returning successfully means the event bytes reached the configured stream synchronously.
pub trait CommandEventSink: Send + Sync {
    fn publish(&self, event: &WriteIntent) -> Result<(), CommandOutputError>;
}

impl<F> CommandEventSink for F
where
    F: Fn(&WriteIntent) -> Result<(), CommandOutputError> + Send + Sync,
{
    fn publish(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
        self(event)
    }
}

pub struct StreamCommandOutput {
    stdout: CommandStream,
    stderr: CommandStream,
    event_sink: Box<dyn CommandEventSink>,
}

impl fmt::Debug for StreamCommandOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamCommandOutput")
            .field("stdout", &self.stdout)
            .field("stderr", &self.stderr)
            .finish_non_exhaustive()
    }
}

impl StreamCommandOutput {
    pub fn new(
        stdout: CommandStream,
        stderr: CommandStream,
        event_sink: impl CommandEventSink + 'static,
    ) -> Self {
        Self {
            stdout,
            stderr,
            event_sink: Box::new(event_sink),
        }
    }
}

impl EncodedCommandOutput for StreamCommandOutput {
    fn encoded_result(&self, frame: &[u8]) -> bool {
        StreamPathsByteOutput::new(self.stdout.clone(), self.stderr.clone()).result(frame)
    }
}

impl CommandOutput for StreamCommandOutput {
    fn result(&self, text: &str, newline: bool) -> Result<(), CommandOutputError> {
        let frame = if newline {
            format!("{text}\n")
        } else {
            text.to_owned()
        };
        require_healthy(self.stdout.publish(frame.as_bytes()), "command result")
    }

    // hazard 11: Kotlin throws; Application.kt:125 does not contain it, so an unknown command on a
    // failed stderr leaves main as an uncaught exception with exit 1 instead of the usage exit 2.
    fn error(&self, text: &str) -> Result<(), CommandOutputError> {
        require_healthy(
            self.stderr.publish(format!("{text}\n").as_bytes()),
            "command error",
        )
    }

    fn intent(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
        self.event_sink.publish(event)
    }

    fn encoded_output(&self) -> Option<&dyn EncodedCommandOutput> {
        Some(self)
    }
}

/// Captures the process streams at the ordinary-command boundary; the caller supplies the mode.
// hazard 11: Kotlin throws at Application.kt:112 before command dispatch and nothing contains it:
// the uncaught IllegalArgumentException prints its stack trace and the process exits 1.
pub fn system_command_output(mode: &str) -> Result<StreamCommandOutput, CommandOutputError> {
    routed_command_output(
        mode,
        CommandStream::new(std::io::stdout()),
        CommandStream::new(std::io::stderr()),
    )
}

fn routed_command_output(
    mode: &str,
    stdout: CommandStream,
    stderr: CommandStream,
) -> Result<StreamCommandOutput, CommandOutputError> {
    match mode {
        "plain" => Ok(StreamCommandOutput::new(
            stdout.clone(),
            stderr,
            PlainCommandEventSink::new(stdout),
        )),
        "json" => Ok(StreamCommandOutput::new(
            stdout,
            stderr.clone(),
            JsonCommandEventSink::new(stderr),
        )),
        _ => Err(CommandOutputError::InvalidMode),
    }
}

#[derive(Debug)]
pub struct PlainCommandEventSink {
    stream: CommandStream,
}

impl PlainCommandEventSink {
    pub fn new(stream: CommandStream) -> Self {
        Self { stream }
    }
}

impl CommandEventSink for PlainCommandEventSink {
    fn publish(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
        let target = if event.qualify_root {
            format!("{}:{}", event.page.root, event.page.path)
        } else {
            event.page.path.to_string()
        };
        let frame = format!("intent: write id {} -> {target}\n", event.page_id);
        require_healthy(self.stream.publish(frame.as_bytes()), "command event")
    }
}

#[derive(Debug)]
pub struct JsonCommandEventSink {
    stream: CommandStream,
}

impl JsonCommandEventSink {
    pub fn new(stream: CommandStream) -> Self {
        Self { stream }
    }
}

impl CommandEventSink for JsonCommandEventSink {
    fn publish(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
        // hazard 3: Kotlin's JSON object retains insertion order; serde_json has preserve_order.
        let mut value = serde_json::Map::new();
        value.insert("type".into(), "write_intent".into());
        value.insert("pageId".into(), event.page_id.clone().into());
        value.insert("root".into(), event.page.root.value().into());
        value.insert("path".into(), event.page.path.value().into());
        let frame = format!("{}\n", serde_json::Value::Object(value));
        require_healthy(self.stream.publish(frame.as_bytes()), "command event")
    }
}

// hazard 11: Kotlin throws on unhealthy output. AdoptCommand.kt:246-249 wraps event failures,
// then :276-279 refuses the write with exit 1. Do not erase this capability error into Internal.
// AdminCommand.kt:86-97 contains result failures as exit 1; a failing error diagnostic propagates.
fn require_healthy(healthy: bool, channel: &'static str) -> Result<(), CommandOutputError> {
    if healthy {
        Ok(())
    } else {
        Err(CommandOutputError::PublicationFailed { channel })
    }
}

#[derive(Debug)]
pub enum CommandOutputError {
    InvalidMode,
    PublicationFailed { channel: &'static str },
    InvalidUtf8(std::str::Utf8Error),
    Sink(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for CommandOutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidMode => f.write_str("plainbase.commandEvents must be plain or json"),
            Self::PublicationFailed { channel } => write!(f, "failed to publish {channel}"),
            Self::InvalidUtf8(error) => error.fmt(f),
            Self::Sink(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl Error for CommandOutputError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidUtf8(error) => Some(error),
            Self::Sink(error) => Some(error.as_ref()),
            Self::InvalidMode | Self::PublicationFailed { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::{content::TreePath, root::RootName};
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Bytes(Arc<Mutex<Vec<u8>>>);

    impl Write for Bytes {
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(frame);
            Ok(frame.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Bytes {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    // Captures injected streams without changing JVM-style process globals or thread-local state.
    struct CommandOutputFixture {
        output: StreamCommandOutput,
        stdout: Bytes,
        stderr: Bytes,
    }

    impl CommandOutputFixture {
        fn new(event_sink: impl CommandEventSink + 'static) -> Self {
            let stdout = Bytes::default();
            let stderr = Bytes::default();
            Self {
                output: StreamCommandOutput::new(
                    CommandStream::new(stdout.clone()),
                    CommandStream::new(stderr.clone()),
                    event_sink,
                ),
                stdout,
                stderr,
            }
        }
    }

    fn fixture() -> serde_json::Value {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/command-output/cases.json"
        )))
        .unwrap()
    }

    fn intent(case: &serde_json::Value, qualify_root: bool) -> WriteIntent {
        WriteIntent {
            page_id: case["pageId"].as_str().unwrap().into(),
            page: RootedPath {
                root: RootName::require(case["root"].as_str().unwrap()).unwrap(),
                path: TreePath::require(case["path"].as_str().unwrap()).unwrap(),
            },
            qualify_root,
        }
    }

    #[test]
    fn result_and_error_preserve_their_exact_channels_and_newline_contract() {
        let io = CommandOutputFixture::new(|_: &WriteIntent| Ok(()));
        io.output.result("first", false).unwrap();
        io.output.result(" second", true).unwrap();
        io.output.error("refused").unwrap();
        assert_eq!(io.stdout.text(), "first second\n");
        assert_eq!(io.stderr.text(), "refused\n");
    }

    #[test]
    fn plain_intent_retains_the_legacy_transcript_and_supports_an_unqualified_single_root() {
        let cases = fixture();
        let stream = Bytes::default();
        PlainCommandEventSink::new(CommandStream::new(stream.clone()))
            .publish(&intent(&cases[0], false))
            .unwrap();
        assert_eq!(stream.text(), cases[0]["plain"].as_str().unwrap());
    }

    #[test]
    fn container_intent_is_one_typed_json_line_on_its_dedicated_stream() {
        let cases = fixture();
        let stream = Bytes::default();
        JsonCommandEventSink::new(CommandStream::new(stream.clone()))
            .publish(&intent(&cases[0], true))
            .unwrap();
        let line = stream.text();
        assert_eq!(line.chars().filter(|c| *c == '\n').count(), 1);
        let event: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(event["type"], "write_intent");
        assert_eq!(event["pageId"], cases[0]["pageId"]);
        assert_eq!(event["root"], "notes");
        assert_eq!(event["path"], "guides/start.md");
        assert!(!line.contains("token"));
        assert!(!line.contains("secret"));
    }

    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_checked_intent_stream_fails_closed() {
        let failure = PlainCommandEventSink::new(CommandStream::new(Broken))
            .publish(&intent(&fixture()[0], true))
            .unwrap_err();
        assert!(matches!(
            failure,
            CommandOutputError::PublicationFailed {
                channel: "command event"
            }
        ));
    }

    #[test]
    fn event_frames_preserve_exact_field_order_qualification_and_json_escaping() {
        let cases = fixture();
        let cases = cases.as_array().unwrap();
        assert_eq!(cases.len(), 2);
        for case in cases {
            let plain = Bytes::default();
            PlainCommandEventSink::new(CommandStream::new(plain.clone()))
                .publish(&intent(case, case["qualifyRoot"].as_bool().unwrap()))
                .unwrap();
            assert_eq!(plain.text(), case["plain"].as_str().unwrap());
            let json = Bytes::default();
            JsonCommandEventSink::new(CommandStream::new(json.clone()))
                .publish(&intent(case, true))
                .unwrap();
            assert_eq!(json.text(), case["json"].as_str().unwrap());
        }
    }

    #[test]
    fn text_results_errors_and_json_events_fail_with_their_channel() {
        let output = StreamCommandOutput::new(
            CommandStream::new(Broken),
            CommandStream::new(Broken),
            JsonCommandEventSink::new(CommandStream::new(Broken)),
        );
        assert_eq!(
            output.result("", true).unwrap_err().to_string(),
            "failed to publish command result"
        );
        assert_eq!(
            output.error("").unwrap_err().to_string(),
            "failed to publish command error"
        );
        assert_eq!(
            output
                .intent(&intent(&fixture()[0], true))
                .unwrap_err()
                .to_string(),
            "failed to publish command event"
        );
        assert!(!output.encoded_result(b"frame\n"));
    }

    #[test]
    fn encoded_capability_preserves_bytes_and_text_only_decorators_keep_authority() {
        let io = CommandOutputFixture::new(|_: &WriteIntent| Ok(()));
        let frame = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/command-output/byte-frame.txt"
        ));
        assert!(publish_encoded_result(&io.output, frame.as_bytes()).unwrap());
        assert_eq!(io.stdout.text(), frame);
        struct Decorator<'a> {
            delegate: &'a dyn CommandOutput,
            captured: Bytes,
        }
        impl CommandOutput for Decorator<'_> {
            fn result(&self, text: &str, newline: bool) -> Result<(), CommandOutputError> {
                assert!(!newline);
                self.captured
                    .0
                    .lock()
                    .unwrap()
                    .extend_from_slice(text.as_bytes());
                Ok(())
            }
            fn error(&self, text: &str) -> Result<(), CommandOutputError> {
                self.delegate.error(text)
            }
            fn intent(&self, event: &WriteIntent) -> Result<(), CommandOutputError> {
                self.delegate.intent(event)
            }
        }
        let decorator = Decorator {
            delegate: &io.output,
            captured: Bytes::default(),
        };
        assert!(publish_encoded_result(&decorator, frame.as_bytes()).unwrap());
        assert_eq!(decorator.captured.text(), frame);
        assert_eq!(io.stdout.text(), frame);
        assert!(matches!(
            publish_encoded_result(&decorator, &[0xff]),
            Err(CommandOutputError::InvalidUtf8(_))
        ));
        assert_eq!(decorator.captured.text(), frame);
        assert!(publish_encoded_result(&io.output, &[0xff]).unwrap());
    }

    #[test]
    fn mode_is_explicit_and_invalid_modes_keep_the_kotlin_message() {
        assert!(system_command_output("plain").is_ok());
        assert!(system_command_output("json").is_ok());
        for mode in ["", "JSON", " plain", "other"] {
            let Err(error) = system_command_output(mode) else {
                panic!("accepted {mode}")
            };
            assert_eq!(
                error.to_string(),
                "plainbase.commandEvents must be plain or json"
            );
        }
    }

    #[test]
    fn plain_events_share_stdout_and_json_events_take_stderr() {
        let cases = fixture();
        let case = &cases[0];
        let event = intent(case, case["qualifyRoot"].as_bool().unwrap());
        for (mode, expected_stdout, expected_stderr) in [
            ("plain", case["plain"].as_str().unwrap(), ""),
            ("json", "", case["json"].as_str().unwrap()),
        ] {
            let stdout = Bytes::default();
            let stderr = Bytes::default();
            routed_command_output(
                mode,
                CommandStream::new(stdout.clone()),
                CommandStream::new(stderr.clone()),
            )
            .unwrap()
            .intent(&event)
            .unwrap();
            assert_eq!(stdout.text(), expected_stdout, "{mode}");
            assert_eq!(stderr.text(), expected_stderr, "{mode}");
        }
    }

    #[test]
    fn injected_event_failure_keeps_its_source_and_escapes_the_facade() {
        let io = CommandOutputFixture::new(|_: &WriteIntent| {
            Err(CommandOutputError::Sink(Box::new(io::Error::other(
                "journal unavailable",
            ))))
        });
        let error = io.output.intent(&intent(&fixture()[0], true)).unwrap_err();
        assert_eq!(error.to_string(), "journal unavailable");
        assert_eq!(error.source().unwrap().to_string(), "journal unavailable");
        assert!(io.stdout.text().is_empty());
        assert!(io.stderr.text().is_empty());
    }
}
