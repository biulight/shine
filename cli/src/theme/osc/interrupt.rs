//! Scoped SIGINT notification for the synchronous OSC query.
use std::io::{self, PipeReader};
use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

const IDLE: i32 = -2;
const INTERRUPTED: i32 = -1;
// A nonnegative value owns the only writer. Closing it wakes select via EOF,
// even when SIGINT is delivered to a different Tokio thread.
static WRITER: AtomicI32 = AtomicI32::new(IDLE);

extern "C" fn notify(signal: libc::c_int) {
    // IDLE < INTERRUPTED < any descriptor: only the first notification claims the fd.
    let fd = WRITER.fetch_min(INTERRUPTED, SeqCst);
    if fd >= 0 {
        unsafe { libc::close(fd) };
    } else if fd == IDLE {
        // This handler was dispatched before teardown but ran after the old
        // disposition was restored. Redeliver instead of swallowing the signal.
        unsafe { libc::raise(signal) };
    }
}

pub(super) struct Interrupt {
    pub reader: PipeReader,
    previous: libc::sigaction,
}

impl Interrupt {
    pub fn listen() -> io::Result<Option<Self>> {
        // SAFETY: sigaction initializes previous; querying with a null action changes nothing.
        let mut previous = unsafe { std::mem::zeroed::<libc::sigaction>() };
        if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut previous) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if previous.sa_sigaction == libc::SIG_IGN {
            return Ok(None);
        }
        let (reader, writer) = io::pipe()?;
        let mut action = unsafe { std::mem::zeroed::<libc::sigaction>() };
        action.sa_sigaction = notify as *const () as _;
        unsafe {
            libc::sigemptyset(&mut action.sa_mask);
        }
        let fd = writer.into_raw_fd();
        if WRITER.compare_exchange(IDLE, fd, SeqCst, SeqCst).is_err() {
            drop(unsafe { OwnedFd::from_raw_fd(fd) });
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if unsafe { libc::sigaction(libc::SIGINT, &action, &mut previous) } != 0 {
            let error = io::Error::last_os_error();
            disarm();
            return Err(error);
        }
        Ok(Some(Self { reader, previous }))
    }
}

impl Drop for Interrupt {
    fn drop(&mut self) {
        // The TTY guard has already restored termios. Restore the disposition
        // before disarming so a late or repeated SIGINT retains its semantics.
        unsafe {
            libc::sigaction(libc::SIGINT, &self.previous, std::ptr::null_mut());
        }
        disarm();
    }
}

fn disarm() {
    let fd = WRITER.swap(IDLE, SeqCst);
    if fd == INTERRUPTED {
        unsafe { libc::raise(libc::SIGINT) };
    } else {
        // SAFETY: the handler did not claim this writer.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
    }
}
