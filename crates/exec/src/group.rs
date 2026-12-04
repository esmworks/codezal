//! A started program and every process it starts in turn, stopped as one.
//!
//! On Unix the program starts a new session (`setsid`), so it leads a process group that can be signalled as a
//! whole. On Windows it is put in a job object that ends its processes when the last handle to it closes, so
//! they also end when codezal itself is killed and its handles are closed by the system.

use tokio::process::{Child, Command};

pub struct ProcessGroup {
    /// The process group id on Unix, the process id on Windows; what the [`crate::Reaper`] is told.
    id: i32,
    #[cfg(windows)]
    job: Option<windows::Job>,
}

impl ProcessGroup {
    /// Sets `cmd` up so that what it starts can be stopped as one group. Call before spawning.
    pub fn prepare(cmd: &mut Command) {
        #[cfg(unix)]
        // SAFETY: setsid is async-signal-safe and touches only the child.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        // No console window of its own: commands run in the background of the agent, which may have none.
        // Suspended until it is in its job: Git for Windows' bash.exe starts the real bash at once, and a process
        // started before the assignment would stay outside the job.
        #[cfg(windows)]
        cmd.creation_flags(windows::CREATE_NO_WINDOW | windows::CREATE_SUSPENDED);
    }

    /// The group of a child started from a command [`prepare`](Self::prepare) set up. On Windows this also lets
    /// the child, started suspended, run.
    pub fn attach(child: &Child) -> ProcessGroup {
        let id = child.id().map(|p| p as i32).unwrap_or(0);
        #[cfg(windows)]
        return {
            let job = child.raw_handle().and_then(windows::Job::for_process);
            if job.is_none() && id > 0 {
                tracing::warn!(
                    "cannot put process {id} in a job object; processes it starts may outlive it"
                );
            }
            let group = ProcessGroup { id, job };
            if id > 0 && !windows::resume(id as u32) {
                // A child that cannot be resumed would hang until its timeout.
                tracing::warn!("cannot resume process {id}; stopping it");
                group.kill();
            }
            group
        };
        #[cfg(not(windows))]
        return ProcessGroup { id };
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    /// Whether any process of the group still runs.
    pub fn alive(&self) -> bool {
        #[cfg(unix)]
        // SAFETY: signal 0 only checks for existence.
        return self.id > 1 && unsafe { libc::killpg(self.id, 0) } == 0;
        #[cfg(windows)]
        return self.job.as_ref().is_some_and(windows::Job::active);
    }

    /// Asks the group to stop (SIGTERM). Windows has no such request for console programs, so there it is
    /// [`kill`](Self::kill).
    pub fn terminate(&self) {
        #[cfg(unix)]
        signal(self.id, libc::SIGTERM);
        #[cfg(windows)]
        self.kill();
    }

    /// Stops every process of the group at once.
    pub fn kill(&self) {
        #[cfg(unix)]
        signal(self.id, libc::SIGKILL);
        #[cfg(windows)]
        match &self.job {
            Some(job) => job.terminate(),
            None => windows::kill_tree(self.id),
        };
    }

    /// Lets what still runs in the group (a background job) go on until codezal exits. On Unix the reaper ends
    /// it then; on Windows the job's handle is kept open until the system closes it with the process.
    pub fn keep_until_exit(self) {
        #[cfg(windows)]
        std::mem::forget(self);
    }
}

/// Sends `sig` to the process group `pgid`. Errors (group already gone) are ignored.
#[cfg(unix)]
pub(crate) fn signal(pgid: i32, sig: i32) {
    if pgid > 1 {
        // SAFETY: plain syscall on a pid we created; a stale pgid only yields ESRCH.
        unsafe {
            libc::killpg(pgid, sig);
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::os::windows::io::RawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    pub const CREATE_SUSPENDED: u32 = 0x0000_0004;

    /// A job object that ends its processes when it is closed.
    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn for_process(process: RawHandle) -> Option<Job> {
            // SAFETY: plain Win32 calls on a new job and a process handle the caller holds; the job is closed
            // again on every failure.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = Job(job);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const c_void,
                    std::mem::size_of_val(&limits) as u32,
                ) != 0
                    && AssignProcessToJobObject(job.0, process as HANDLE) != 0;
                ok.then_some(job)
            }
        }

        pub fn active(&self) -> bool {
            // SAFETY: the struct is the size the call is told.
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                ) != 0
                    && info.ActiveProcesses > 0
            }
        }

        pub fn terminate(&self) {
            // SAFETY: plain Win32 call on a handle this value owns.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is owned by this value and closed once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Resumes the threads of a process started suspended (it has one). Whether all of them were.
    pub fn resume(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
        };
        use windows_sys::Win32::System::Threading::{
            OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
        };
        // SAFETY: plain Win32 calls; every handle opened here is closed here, and the entry is the size the
        // calls are told.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return false;
            }
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let (mut found, mut ok) = (false, true);
            let mut more = Thread32First(snapshot, &mut entry) != 0;
            while more {
                if entry.th32OwnerProcessID == pid {
                    found = true;
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if thread.is_null() {
                        ok = false;
                    } else {
                        ok &= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
                more = Thread32Next(snapshot, &mut entry) != 0;
            }
            CloseHandle(snapshot);
            found && ok
        }
    }

    /// Ends a process and its children without a job object, for when one could not be made.
    pub fn kill_tree(pid: i32) {
        use std::os::windows::process::CommandExt;
        if pid > 0 {
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    }
}
