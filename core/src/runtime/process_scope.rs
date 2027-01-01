//! Cancellation and terminal ownership for an isolated process group.

#[cfg(windows)]
pub(super) mod windows;

pub(super) struct ProcessScope {
    #[cfg(unix)]
    group: Option<u32>,
    #[cfg(unix)]
    terminal: Option<TerminalForeground>,
    #[cfg(windows)]
    job: Option<windows::WindowsJob>,
}

impl ProcessScope {
    pub(super) async fn spawn(
        command: &mut tokio::process::Command,
        _bounded: bool,
        _app_script: bool,
    ) -> anyhow::Result<(tokio::process::Child, Self)> {
        #[cfg(windows)]
        if _app_script {
            let (job, child) = windows::WindowsJob::spawn(command, 0, Some(32)).await?;
            return Ok((child, Self { job: Some(job) }));
        }
        let child = command.kill_on_drop(true).spawn()?;
        let scope = Self {
            #[cfg(unix)]
            group: if _bounded { child.id() } else { None },
            #[cfg(unix)]
            terminal: None,
            #[cfg(windows)]
            job: None,
        };
        Ok((child, scope))
    }

    pub(super) fn inherit_terminal(&mut self) -> std::io::Result<()> {
        #[cfg(unix)]
        if let Some(group) = self.group {
            self.terminal = TerminalForeground::transfer(group as libc::pid_t)?;
        }
        Ok(())
    }

    pub(super) fn finish(&mut self, _bounded: bool) -> anyhow::Result<()> {
        #[cfg(unix)]
        self.group.take();
        // Successful hooks/artifacts may launch background work. Generators
        // only produce bytes and must always release their entire tree.
        #[cfg(windows)]
        if let Some(job) = self.job.take()
            && !_bounded
        {
            job.set_limits(&Default::default())?;
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        #[cfg(windows)]
        self.job.take();
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            // Retain the group identity even after wait() reaps the direct child.
            // Descendants may still own pipes or perform effects.
            unsafe { libc::kill(-(group as libc::pid_t), libc::SIGKILL) };
        }
    }
}

impl Drop for ProcessScope {
    fn drop(&mut self) {
        self.stop();
        // TerminalForeground restores the original foreground group afterwards.
    }
}

#[cfg(unix)]
struct TerminalForeground {
    original: libc::pid_t,
}

#[cfg(unix)]
impl TerminalForeground {
    fn transfer(group: libc::pid_t) -> std::io::Result<Option<Self>> {
        // A pipe has no foreground group. Do not steal a terminal from another
        // foreground owner when Shine itself was started as a background job.
        let original = unsafe { libc::tcgetpgrp(libc::STDIN_FILENO) };
        if original < 0 || original != unsafe { libc::getpgrp() } {
            return Ok(None);
        }
        set_foreground(group)?;
        let guard = Self { original };
        // The child can race the handoff and stop on SIGTTIN before it completes.
        unsafe { libc::kill(-group, libc::SIGCONT) };
        Ok(Some(guard))
    }
}

#[cfg(unix)]
impl Drop for TerminalForeground {
    fn drop(&mut self) {
        let _ = set_foreground(self.original);
    }
}

#[cfg(unix)]
fn set_foreground(group: libc::pid_t) -> std::io::Result<()> {
    // tcsetpgrp while in the background normally sends SIGTTOU. Block it only
    // on this thread for the synchronous handoff, restoring the exact mask.
    unsafe {
        let mut blocked = std::mem::zeroed();
        let mut previous = std::mem::zeroed();
        libc::sigemptyset(&mut blocked);
        libc::sigaddset(&mut blocked, libc::SIGTTOU);
        let error = libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, &mut previous);
        if error != 0 {
            return Err(std::io::Error::from_raw_os_error(error));
        }
        let result = libc::tcsetpgrp(libc::STDIN_FILENO, group);
        let error = std::io::Error::last_os_error();
        libc::pthread_sigmask(libc::SIG_SETMASK, &previous, std::ptr::null_mut());
        if result == 0 { Ok(()) } else { Err(error) }
    }
}
