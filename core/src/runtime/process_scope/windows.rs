//! Start a supervised process suspended so it cannot spawn outside its Job.

use anyhow::{Context, Result, bail, ensure};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
};
use tokio::process::{Child, Command};
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::{Diagnostics::ToolHelp::*, JobObjects::*, Threading::*},
};

fn checked(value: windows_sys::core::BOOL) -> Result<()> {
    if value == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

pub struct WindowsJob(OwnedHandle);

impl WindowsJob {
    pub async fn spawn(
        command: &mut Command,
        flags: u32,
        active_limit: Option<u32>,
    ) -> Result<(Self, Child)> {
        let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        ensure!(!raw.is_null(), "cannot create process job");
        let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Some(limit) = active_limit {
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            limits.BasicLimitInformation.ActiveProcessLimit = limit;
        }
        job.set_limits(&limits)?;
        let mut child = command
            .creation_flags(CREATE_SUSPENDED | flags)
            .kill_on_drop(true)
            .spawn()?;
        if let Err(error) = job.attach(&child) {
            let _ = child.kill().await;
            return Err(error);
        }
        Ok((job, child))
    }

    fn attach(&self, child: &Child) -> Result<()> {
        let handle = child
            .raw_handle()
            .context("child process handle required")?;
        unsafe {
            checked(AssignProcessToJobObject(self.0.as_raw_handle(), handle))?;
        }
        resume(child.id().context("child PID required")?)
    }

    pub(super) fn set_limits(&self, limits: &JOBOBJECT_EXTENDED_LIMIT_INFORMATION) -> Result<()> {
        unsafe {
            checked(SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                ptr::from_ref(limits).cast(),
                std::mem::size_of_val(limits) as u32,
            ))
        }
    }

    pub fn terminate(&self) -> Result<()> {
        unsafe { checked(TerminateJobObject(self.0.as_raw_handle(), 130)) }
    }
    pub async fn drain(&self) -> Result<()> {
        self.terminate()?;
        for _ in 0..250 {
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            unsafe {
                checked(QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    ptr::addr_of_mut!(info).cast(),
                    std::mem::size_of_val(&info) as u32,
                    ptr::null_mut(),
                ))?;
            }
            if info.ActiveProcesses == 0 {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        bail!("command descendants did not terminate")
    }
}

fn resume(pid: u32) -> Result<()> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        ensure!(
            snapshot != INVALID_HANDLE_VALUE,
            "cannot inspect suspended command"
        );
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = std::mem::zeroed::<THREADENTRY32>();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut valid = Thread32First(snapshot.as_raw_handle(), &mut entry);
        while valid != 0 {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                ensure!(!thread.is_null(), "cannot resume command");
                let thread = OwnedHandle::from_raw_handle(thread);
                ensure!(
                    ResumeThread(thread.as_raw_handle()) != u32::MAX,
                    "cannot resume command"
                );
                return Ok(());
            }
            valid = Thread32Next(snapshot.as_raw_handle(), &mut entry);
        }
    }
    bail!("suspended command thread not found")
}

#[tokio::test]
async fn windows_app_script_job_limits_and_stops_descendants() -> Result<()> {
    use std::{os::windows::process::CommandExt, process::Stdio, time::Duration};
    use tokio::io::{AsyncBufReadExt, BufReader};
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;

    // One fixed child, with a finite lifetime even if supervision fails.
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let mut cmd = Command::new(system.join("cmd.exe"));
    cmd.current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    cmd.as_std_mut().raw_arg(r#"/d /c WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -Command "[Console]::WriteLine($PID); Start-Sleep -Seconds 20""#);
    let (mut child, scope) = super::ProcessScope::spawn(&mut cmd, true, true).await?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    unsafe {
        checked(QueryInformationJobObject(
            scope.job.as_ref().unwrap().0.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::addr_of_mut!(limits).cast(),
            std::mem::size_of_val(&limits) as u32,
            ptr::null_mut(),
        ))?;
    }
    assert_ne!(
        limits.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        0
    );
    assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 32);
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let pid = tokio::time::timeout(Duration::from_secs(10), output.next_line())
        .await??
        .context("missing child PID")?
        .parse()?;
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    ensure!(!handle.is_null(), "child did not start");
    let process = unsafe { OwnedHandle::from_raw_handle(handle) };
    drop(scope);
    assert_eq!(
        unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) },
        WAIT_OBJECT_0
    );
    tokio::time::timeout(Duration::from_secs(5), child.wait()).await??;
    Ok(())
}

#[tokio::test]
async fn successful_app_hook_releases_job_limits() -> Result<()> {
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/d", "/c", "exit 0"]);
    let (mut child, mut scope) = super::ProcessScope::spawn(&mut cmd, false, true).await?;
    assert!(child.wait().await?.success());
    scope.finish(false)?;
    Ok(())
}

#[tokio::test]
async fn windows_app_script_host_preserves_output_exit_and_limits() -> Result<()> {
    use crate::runtime::{ProcessHost, ProcessRequest, RealHost};
    use std::time::Duration;
    let request = || ProcessRequest {
        program: "cmd.exe".into(),
        args: ["/d", "/c", "echo hello & exit 7"].map(String::from).into(),
        ..Default::default()
    };
    let result = RealHost.run_app_script(request()).await?;
    assert_eq!(result.exit_code, Some(7));
    assert!(result.stdout.starts_with(b"hello"));
    let overflow = RealHost
        .run_app_script(ProcessRequest {
            stdout_limit: Some(2),
            ..request()
        })
        .await
        .unwrap_err();
    assert!(overflow.to_string().contains("exceeded configured limit"));
    let timeout = RealHost
        .run_app_script(ProcessRequest {
            program: "powershell.exe".into(),
            args: [
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 3",
            ]
            .map(String::from)
            .into(),
            timeout: Some(Duration::from_millis(100)),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert!(timeout.to_string().contains("process timed out"));
    Ok(())
}
