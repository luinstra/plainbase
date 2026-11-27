//! Platform calls for process setup and output.

use std::io;
use std::mem::MaybeUninit;

/// Unbuffered process output that reports descriptor errors to its caller.
pub enum StandardOutput {
    Stdout,
    Stderr,
}

impl io::Write for StandardOutput {
    #[expect(unsafe_code, reason = "Rust's standard output writers suppress EBADF")]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let fd = match self {
            Self::Stdout => libc::STDOUT_FILENO,
            Self::Stderr => libc::STDERR_FILENO,
        };
        // The slice is readable for the requested length. The kernel checks the descriptor.
        let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if written < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Converts Unix seconds to the process's local hour, minute and second.
#[expect(unsafe_code, reason = "libc supplies the process time zone")]
pub fn local_hms(unix_seconds: libc::time_t) -> Option<(i32, i32, i32)> {
    let mut local = MaybeUninit::<libc::tm>::uninit();
    // The timestamp is readable and localtime_r writes into caller-owned storage.
    if unsafe { libc::localtime_r(&unix_seconds, local.as_mut_ptr()) }.is_null() {
        return None;
    }
    // A non-null result means localtime_r initialized the output.
    let local = unsafe { local.assume_init() };
    Some((local.tm_hour, local.tm_min, local.tm_sec))
}

/// Queries the current disposition without changing the handler installed by the parent process.
#[expect(
    unsafe_code,
    reason = "libc exposes the read-only signal-disposition query"
)]
pub fn signal_is_ignored(signal: i32) -> io::Result<bool> {
    let mut action = MaybeUninit::<libc::sigaction>::uninit();
    // The null new-action pointer requests a query only, and the old-action pointer is writable.
    if unsafe { libc::sigaction(signal, std::ptr::null(), action.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // A successful query initialized the action, and its handler field is safe to compare as a value.
    Ok(unsafe { action.assume_init() }.sa_sigaction == libc::SIG_IGN)
}
