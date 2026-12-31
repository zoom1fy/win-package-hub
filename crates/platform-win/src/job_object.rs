//! RAII wrapper around a Win32 Job Object configured with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
//!
//! The helper (T4.1) can put the processes it launches into a job object so
//! that installer children are terminated together with the job even if the
//! helper process disappears: closing the last handle to the job kills every
//! assigned process. In this spike the wrapper is used by tests to prove that
//! assignment and termination work without elevation.

use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

/// Errors returned by [`JobObject`] operations.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    /// `CreateJobObjectW` failed.
    #[error("failed to create job object: {0}")]
    Create(#[source] windows::core::Error),
    /// `SetInformationJobObject` failed while applying `KILL_ON_JOB_CLOSE`.
    #[error("failed to configure job object: {0}")]
    Configure(#[source] windows::core::Error),
    /// `AssignProcessToJobObject` failed.
    #[error("failed to assign process to job object: {0}")]
    Assign(#[source] windows::core::Error),
    /// `TerminateJobObject` failed.
    #[error("failed to terminate job object: {0}")]
    Terminate(#[source] windows::core::Error),
}

/// Owned Job Object handle.
///
/// The job is created with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: once the
/// last handle is closed (including in [`Drop`]), all processes still
/// assigned to the job are terminated. Call [`JobObject::terminate`] to kill
/// them explicitly while keeping the job usable.
#[derive(Debug)]
pub struct JobObject {
    handle: HANDLE,
}

// SAFETY: a job object handle is a kernel handle; Win32 job APIs accept it
// from any thread and synchronize internally.
unsafe impl Send for JobObject {}
unsafe impl Sync for JobObject {}

impl JobObject {
    /// Creates an anonymous job object with `KILL_ON_JOB_CLOSE` enabled.
    pub fn new() -> Result<Self, JobError> {
        // SAFETY: null attributes and a null name are valid for an anonymous job.
        let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(JobError::Create)?;

        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` is a valid, fully initialized extended-limit struct
        // and `handle` is a live job handle owned by this function.
        let configured = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if let Err(err) = configured {
            // Do not leak the handle when configuration fails.
            // SAFETY: `handle` is valid and not owned by anyone else yet.
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(JobError::Configure(err));
        }
        Ok(Self { handle })
    }

    /// Assigns an open process handle to the job.
    ///
    /// Accepts anything that exposes a raw Win32 handle, e.g.
    /// [`std::process::Child`] or
    /// [`crate::elevation::ElevatedProcess`]. The process keeps its handle
    /// ownership; the job only records membership. On Windows 8+ nested jobs
    /// are supported, so assigning a process that already belongs to another
    /// job (for example the test runner's) works.
    pub fn assign_process<P>(&self, process: &P) -> Result<(), JobError>
    where
        P: AsRawHandle + ?Sized,
    {
        let raw = process.as_raw_handle();
        // SAFETY: both handles are live; `self.handle` is owned by `self` and
        // `raw` was just obtained from a live `AsRawHandle` value.
        unsafe { AssignProcessToJobObject(self.handle, HANDLE(raw)) }.map_err(JobError::Assign)
    }

    /// Terminates all processes currently assigned to the job with
    /// `exit_code`.
    ///
    /// The job object stays open and can be reused; call
    /// [`JobObject::terminate`] again or drop the job to close it.
    pub fn terminate(&self, exit_code: u32) -> Result<(), JobError> {
        // SAFETY: `self.handle` is a live job handle owned by `self`.
        unsafe { TerminateJobObject(self.handle, exit_code) }.map_err(JobError::Terminate)
    }

    /// Waits until every process in the job has terminated or `timeout_ms`
    /// elapses. Returns `true` if the job is empty (all processes ended),
    /// `false` on timeout.
    ///
    /// Useful after [`JobObject::terminate`] in tests and for diagnostics.
    pub fn wait_for_empty(&self, timeout: Duration) -> io::Result<bool> {
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::JobObjects::{
            JobObjectBasicAccountingInformation, QueryInformationJobObject,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        };
        use windows::Win32::System::Threading::WaitForSingleObject;

        let millis = if timeout.as_millis() >= u128::from(u32::MAX) {
            u32::MAX - 1
        } else {
            timeout.as_millis() as u32
        };
        // SAFETY: `self.handle` is a live job handle; WaitForSingleObject is
        // documented to signal a job handle when its active process count
        // reaches zero.
        let wait = unsafe { WaitForSingleObject(self.handle, millis) };
        if wait == WAIT_OBJECT_0 {
            return Ok(true);
        }
        if wait == WAIT_TIMEOUT {
            // The job handle is only signaled when the active process count
            // is zero, but double-check via accounting in case a process was
            // assigned concurrently.
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            let mut returned = 0u32;
            // SAFETY: `info` is valid for writes of its own size.
            unsafe {
                QueryInformationJobObject(
                    Some(self.handle),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    Some(&mut returned),
                )
            }
            .map_err(io::Error::other)?;
            return Ok(info.ActiveProcesses == 0);
        }
        Err(io::Error::last_os_error())
    }
}

impl AsRawHandle for JobObject {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle.0
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // SAFETY: `self.handle` is owned by `self` and closed exactly once.
        // Closing the last handle triggers KILL_ON_JOB_CLOSE.
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    fn spawn_long_running_child() -> Child {
        // cmd.exe spawns ping.exe as a child: both must die with the job.
        Command::new("cmd.exe")
            .args(["/C", "ping -n 30 127.0.0.1 > nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to spawn cmd.exe")
    }

    fn wait_child(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait().expect("try_wait failed") {
                Some(status) => return Some(status),
                None if Instant::now() >= deadline => return None,
                None => sleep(Duration::from_millis(20)),
            }
        }
    }

    #[test]
    fn terminate_kills_assigned_process_and_its_children() {
        let job = JobObject::new().expect("create job");
        let mut child = spawn_long_running_child();
        job.assign_process(&child).expect("assign child");

        // The child must still be running before termination; otherwise the
        // test would pass vacuously.
        assert!(
            child.try_wait().expect("try_wait").is_none(),
            "cmd.exe exited before the job was terminated"
        );

        job.terminate(1).expect("terminate job");
        let status = wait_child(&mut child, Duration::from_secs(5))
            .expect("cmd.exe did not exit within 5 s after TerminateJobObject");
        assert_eq!(status.code(), Some(1));
        assert!(
            job.wait_for_empty(Duration::from_secs(5))
                .expect("wait_for_empty"),
            "job still reports active processes after termination"
        );
    }

    #[test]
    fn dropping_job_kills_assigned_process() {
        let job = JobObject::new().expect("create job");
        let mut child = spawn_long_running_child();
        job.assign_process(&child).expect("assign child");
        assert!(child.try_wait().expect("try_wait").is_none());

        drop(job);
        // The ping sleeps for ~29 seconds, so exiting within 5 s proves that
        // closing the last job handle killed the process. Windows terminates
        // job-killed processes with exit code 0, so only the fact of a timely
        // exit is asserted.
        let status = wait_child(&mut child, Duration::from_secs(5))
            .expect("cmd.exe survived dropping its job object");
        assert_eq!(status.code(), Some(0));
    }
}
