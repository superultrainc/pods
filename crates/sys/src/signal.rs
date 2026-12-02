//! The stop signal mask inherited at process startup.

use std::io;

/// Unblocks SIGTERM, SIGINT and SIGHUP on this thread before it creates others.
///
/// # Panics
///
/// Panics if libc refuses to construct or apply the stop signal set.
pub fn unblock_stop_signals() {
    #[expect(unsafe_code, reason = "libc exposes no safe sigset_t constructor")]
    // SAFETY: Linux sigset_t is integer storage, for which all-zero bytes are valid.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };

    #[expect(unsafe_code, reason = "libc initializes the empty signal set")]
    // SAFETY: set is writable and aligned for sigset_t.
    let result = unsafe { libc::sigemptyset(&raw mut set) };
    assert_eq!(result, 0, "sigemptyset: {}", io::Error::last_os_error());

    #[expect(unsafe_code, reason = "libc adds SIGTERM to the signal set")]
    // SAFETY: set was initialized by sigemptyset and SIGTERM is a valid signal.
    let result = unsafe { libc::sigaddset(&raw mut set, libc::SIGTERM) };
    assert_eq!(
        result,
        0,
        "sigaddset SIGTERM: {}",
        io::Error::last_os_error()
    );

    #[expect(unsafe_code, reason = "libc adds SIGINT to the signal set")]
    // SAFETY: set was initialized by sigemptyset and SIGINT is a valid signal.
    let result = unsafe { libc::sigaddset(&raw mut set, libc::SIGINT) };
    assert_eq!(
        result,
        0,
        "sigaddset SIGINT: {}",
        io::Error::last_os_error()
    );

    #[expect(unsafe_code, reason = "libc adds SIGHUP to the signal set")]
    // SAFETY: set was initialized by sigemptyset and SIGHUP is a valid signal.
    let result = unsafe { libc::sigaddset(&raw mut set, libc::SIGHUP) };
    assert_eq!(
        result,
        0,
        "sigaddset SIGHUP: {}",
        io::Error::last_os_error()
    );

    #[expect(unsafe_code, reason = "libc changes the calling thread's signal mask")]
    // SAFETY: set is initialized and a null old-set pointer skips saving the previous mask.
    let result =
        unsafe { libc::pthread_sigmask(libc::SIG_UNBLOCK, &raw const set, std::ptr::null_mut()) };
    assert_eq!(
        result,
        0,
        "pthread_sigmask SIG_UNBLOCK: {}",
        io::Error::from_raw_os_error(result)
    );
}
