//! Platform calls for process setup, output and allocator maintenance.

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

/// Asks the platform allocator to return free memory to the OS after a large workload.
#[cfg_attr(
    any(target_os = "macos", all(target_os = "linux", target_env = "gnu")),
    expect(unsafe_code, reason = "allocator maintenance uses platform C APIs")
)]
pub fn release_free_memory() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(
                zone: *mut libc::malloc_zone_t,
                goal: libc::size_t,
            ) -> libc::size_t;
        }
        // SAFETY: A null zone selects all zones, and a zero goal requests maximal relief.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: The glibc allocator accepts a zero pad and trims only free memory.
        unsafe { libc::malloc_trim(0) };
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn release_free_memory_returns() {
        super::release_free_memory();
    }
}
