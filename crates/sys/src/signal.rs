//! The stop signal mask inherited at process startup.

use std::io;

/// Unblocks SIGTERM, SIGINT and SIGHUP on this thread before it creates others.
pub fn unblock_stop_signals() -> io::Result<()> {
    #[expect(unsafe_code, reason = "libc exposes no safe sigset_t constructor")]
    // SAFETY: Linux sigset_t is integer storage, for which all-zero bytes are valid.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };

    #[expect(unsafe_code, reason = "libc initializes the empty signal set")]
    // SAFETY: set is writable and aligned for sigset_t.
    let result = unsafe { libc::sigemptyset(&raw mut set) };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }

    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        #[expect(unsafe_code, reason = "libc adds a stop signal to the signal set")]
        // SAFETY: set was initialized by sigemptyset and signal is a valid signal number.
        let result = unsafe { libc::sigaddset(&raw mut set, signal) };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
    }

    #[expect(unsafe_code, reason = "libc changes the calling thread's signal mask")]
    // SAFETY: set is initialized and a null old-set pointer skips saving the previous mask.
    let result =
        unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const set, std::ptr::null_mut()) };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}
