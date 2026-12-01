//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/PathsCommandOutput.kt`.

use std::fmt;
use std::io::Write;
use std::sync::{Arc, Mutex};

use plainbase_sys::StandardOutput;

/// A shared checked stream, retaining PrintStream's sticky error state across output facades.
#[derive(Clone)]
pub struct CommandStream(Arc<Mutex<StreamState>>);

impl fmt::Debug for CommandStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommandStream").finish_non_exhaustive()
    }
}

struct StreamState {
    writer: Box<dyn Write + Send>,
    failed: bool,
}

impl CommandStream {
    pub fn new(writer: impl Write + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(StreamState {
            writer: Box::new(writer),
            failed: false,
        })))
    }

    pub fn publish(&self, frame: &[u8]) -> bool {
        // Serialize access like the JVM stream; cloned facades share one lock and error flag.
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Match the JVM stream's suppression of I/O errors, retaining them for the health check.
        // Rust writers report ordinary adapter failures as io::Error; panics, like Kotlin Errors,
        // escape. Nothing in the Rust server interrupts threads, so there is no interruption arm.
        if state.writer.write_all(frame).is_err() {
            state.failed = true;
        }
        if state.writer.flush().is_err() {
            state.failed = true;
        }
        // checkError itself flushes, in addition to the explicit flush before the health check.
        if state.writer.flush().is_err() {
            state.failed = true;
        }
        !state.failed
    }
}

/// Exact checked bytes, independent of text charset and platform newline.
pub trait PathsByteOutput: Send + Sync {
    fn result(&self, frame: &[u8]) -> bool;
    fn error(&self, frame: &[u8]) -> bool;
}

#[derive(Debug)]
pub struct StreamPathsByteOutput {
    stdout: CommandStream,
    stderr: CommandStream,
}

impl StreamPathsByteOutput {
    pub fn new(stdout: CommandStream, stderr: CommandStream) -> Self {
        Self { stdout, stderr }
    }
}

impl PathsByteOutput for StreamPathsByteOutput {
    fn result(&self, frame: &[u8]) -> bool {
        self.stdout.publish(frame)
    }

    fn error(&self, frame: &[u8]) -> bool {
        self.stderr.publish(frame)
    }
}

pub fn system_paths_byte_output() -> StreamPathsByteOutput {
    StreamPathsByteOutput::new(
        CommandStream::new(StandardOutput::Stdout),
        CommandStream::new(StandardOutput::Stderr),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    struct Broken {
        lane: &'static str,
        writes: usize,
    }

    impl Write for Broken {
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            self.writes += 1;
            match self.lane {
                "write" => Err(io::Error::other("secret-write")),
                "runtime" => Err(io::Error::other("secret-runtime")),
                "flag" if self.writes == 1 => Err(io::Error::other("flag")),
                "fatal" => panic!("fatal"),
                _ => Ok(frame.len()),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.lane == "flush" {
                Err(io::Error::other("secret-flush"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn byte_sink_reports_swallowed_write_and_flush_ioexceptions_ordinary_exceptions_and_error_flags()
     {
        let frame = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-cli/tests/fixtures/command-output/byte-frame.txt"
        ));
        for lane in ["write", "flush", "runtime", "flag"] {
            let stream = CommandStream::new(Broken { lane, writes: 0 });
            let sink = StreamPathsByteOutput::new(stream.clone(), stream);
            assert!(!sink.result(frame.as_bytes()), "{lane}");
            assert!(!sink.error(frame.as_bytes()), "{lane}");
        }
        let stream = CommandStream::new(Broken {
            lane: "fatal",
            writes: 0,
        });
        let sink = StreamPathsByteOutput::new(stream.clone(), stream);
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sink.result(frame.as_bytes())
            }))
            .is_err()
        );
    }

    #[derive(Clone, Default)]
    struct Bytes(Arc<Mutex<Vec<u8>>>);

    impl Write for Bytes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn bytes_keep_unicode_and_the_supplied_single_lf_on_separate_channels() {
        let frame = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plainbase-cli/tests/fixtures/command-output/byte-frame.txt"
        ));
        assert_eq!(frame.chars().filter(|c| *c == '\n').count(), 1);
        let stdout = Bytes::default();
        let stderr = Bytes::default();
        let sink = StreamPathsByteOutput::new(
            CommandStream::new(stdout.clone()),
            CommandStream::new(stderr.clone()),
        );
        assert!(sink.result(frame.as_bytes()));
        assert!(stderr.0.lock().unwrap().is_empty());
        assert!(sink.error(frame.as_bytes()));
        assert_eq!(*stdout.0.lock().unwrap(), frame.as_bytes());
        assert_eq!(*stderr.0.lock().unwrap(), frame.as_bytes());
    }

    struct SecondFlushFails(usize);

    impl Write for SecondFlushFails {
        fn write(&mut self, frame: &[u8]) -> io::Result<usize> {
            Ok(frame.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0 += 1;
            if self.0 == 2 {
                Err(io::Error::other("buffered failure"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn explicit_flush_precedes_the_flushing_health_check() {
        assert!(!CommandStream::new(SecondFlushFails(0)).publish(b"frame"));
    }
}
