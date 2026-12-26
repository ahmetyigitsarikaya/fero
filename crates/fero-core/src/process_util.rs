//! Central hidden subprocess helpers ensuring zero flashing console windows on Windows
//! (`CREATE_NO_WINDOW = 0x0800_0000`) and verbatim `\\?\` path stripping.

use std::path::Path;

/// Windows creation flag that suppresses console window popups for child processes.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// RAII wrapper around a Windows Job Object configured with
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (`0x0000_2000`).
///
/// When this handle is dropped (either via `terminal_stop` or when Fero exits),
/// the Windows kernel guarantees termination of every process in the job tree.
#[cfg(windows)]
#[derive(Debug)]
pub struct WindowsJobObject {
    handle: *mut std::ffi::c_void,
}

// SAFETY: A Win32 kernel Job Object `HANDLE` is process-wide and thread-safe to
// send/share across threads; `CloseHandle` is invoked exactly once in `Drop`
// via `&mut self`.
#[cfg(windows)]
unsafe impl Send for WindowsJobObject {}
#[cfg(windows)]
unsafe impl Sync for WindowsJobObject {}

#[cfg(windows)]
impl Drop for WindowsJobObject {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `self.handle` was returned by `CreateJobObjectW`, is non-null,
            // and has not been closed yet because `Drop` runs at most once.
            unsafe {
                win32::CloseHandle(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;

    pub type Handle = *mut c_void;
    pub type Bool = i32;

    pub const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    pub const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    pub const PROCESS_SET_QUOTA: u32 = 0x0100;
    pub const PROCESS_TERMINATE: u32 = 0x0001;

    #[repr(C)]
    #[derive(Default)]
    pub struct IoCounters {
        pub read_operation_count: u64,
        pub write_operation_count: u64,
        pub other_operation_count: u64,
        pub read_transfer_count: u64,
        pub write_transfer_count: u64,
        pub other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct JobObjectBasicLimitInformation {
        pub per_process_user_time_limit: i64,
        pub per_job_user_time_limit: i64,
        pub limit_flags: u32,
        pub minimum_working_set_size: usize,
        pub maximum_working_set_size: usize,
        pub active_process_limit: u32,
        pub affinity: usize,
        pub priority_class: u32,
        pub scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct JobObjectExtendedLimitInformation {
        pub basic_limit_information: JobObjectBasicLimitInformation,
        pub io_info: IoCounters,
        pub process_memory_limit: usize,
        pub job_memory_limit: usize,
        pub peak_process_memory_used: usize,
        pub peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> Handle;
        pub fn SetInformationJobObject(
            h_job: Handle,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> Bool;
        pub fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> Bool;
        pub fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: Bool,
            dw_process_id: u32,
        ) -> Handle;
        pub fn CloseHandle(h_object: Handle) -> Bool;
    }
}

#[cfg(windows)]
impl WindowsJobObject {
    /// Create an anonymous Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    pub fn new_kill_on_close() -> Option<Self> {
        // SAFETY: Passing null security attributes and null name creates a private
        // anonymous Job Object; null return is checked immediately.
        let handle = unsafe { win32::CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let job = Self { handle };

        let mut info = win32::JobObjectExtendedLimitInformation::default();
        info.basic_limit_information.limit_flags = win32::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let info_size = std::mem::size_of::<win32::JobObjectExtendedLimitInformation>() as u32;
        // SAFETY: `job.handle` is a valid non-null Job Object handle, `info` is a
        // properly aligned `#[repr(C)]` `JobObjectExtendedLimitInformation` struct,
        // and `info_size` matches its exact byte size.
        let ok = unsafe {
            win32::SetInformationJobObject(
                job.handle,
                win32::JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const win32::JobObjectExtendedLimitInformation).cast(),
                info_size,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(job)
    }

    /// Assign an open Win32 process handle (`PROCESS_SET_QUOTA | PROCESS_TERMINATE`) to this job.
    fn assign_process_handle(&self, process_handle: win32::Handle) -> bool {
        if self.handle.is_null() || process_handle.is_null() {
            return false;
        }
        // SAFETY: Both `self.handle` (Job Object) and `process_handle` (Process) are
        // valid non-null Win32 handles.
        unsafe { win32::AssignProcessToJobObject(self.handle, process_handle) != 0 }
    }
}

/// Non-Windows no-op parity type for `WindowsJobObject`.
#[cfg(not(windows))]
#[derive(Debug)]
pub struct WindowsJobObject;

/// Create a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object and assign `pid` to it.
///
/// Returns `None` on non-Windows platforms or if the OS rejects job assignment.
pub fn assign_pid_to_job(pid: u32) -> Option<WindowsJobObject> {
    #[cfg(windows)]
    {
        let job = WindowsJobObject::new_kill_on_close()?;
        // SAFETY: `OpenProcess` with `PROCESS_SET_QUOTA | PROCESS_TERMINATE` requests
        // the exact access rights required by `AssignProcessToJobObject`; the returned
        // handle is checked for null and closed immediately afterwards.
        let proc_handle = unsafe {
            win32::OpenProcess(win32::PROCESS_SET_QUOTA | win32::PROCESS_TERMINATE, 0, pid)
        };
        if proc_handle.is_null() {
            return None;
        }
        let assigned = job.assign_process_handle(proc_handle);
        // SAFETY: `proc_handle` is non-null and owned exclusively by this scope.
        unsafe {
            win32::CloseHandle(proc_handle);
        }
        if assigned {
            Some(job)
        } else {
            None
        }
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        None
    }
}

/// Create a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object and assign `child` to it.
///
/// Returns `None` on non-Windows platforms or if the OS rejects job assignment.
pub fn assign_child_to_job(child: &tokio::process::Child) -> Option<WindowsJobObject> {
    #[cfg(windows)]
    {
        if let Some(raw_handle) = child.raw_handle() {
            let job = WindowsJobObject::new_kill_on_close()?;
            if job.assign_process_handle(raw_handle) {
                return Some(job);
            }
        }
        child.id().and_then(assign_pid_to_job)
    }
    #[cfg(not(windows))]
    {
        let _ = child;
        None
    }
}

/// Configure a `std::process::Command` to run completely hidden on Windows.
pub fn configure_hidden_std_command(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Configure a `tokio::process::Command` to run completely hidden on Windows.
pub fn configure_hidden_tokio_command(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Set a clean (non-verbatim) working directory on a `std::process::Command`.
pub fn set_clean_current_dir_std(cmd: &mut std::process::Command, dir: &Path) {
    cmd.current_dir(crate::tools::strip_windows_verbatim_prefix(dir));
}

/// Set a clean (non-verbatim) working directory on a `tokio::process::Command`.
pub fn set_clean_current_dir_tokio(cmd: &mut tokio::process::Command, dir: &Path) {
    cmd.current_dir(crate::tools::strip_windows_verbatim_prefix(dir));
}

/// Terminate an entire process tree cleanly without flashing any console window.
pub async fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
        configure_hidden_tokio_command(&mut cmd);
        cmd.stdout(std::process::Stdio::null());
        cmd.stderr(std::process::Stdio::null());
        let _ = cmd.status().await;
    }
    #[cfg(unix)]
    {
        let mut term = tokio::process::Command::new("kill");
        term.args(["-TERM", &format!("-{pid}")]);
        term.stdout(std::process::Stdio::null());
        term.stderr(std::process::Stdio::null());
        let _ = term.status().await;
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        let mut kill = tokio::process::Command::new("kill");
        kill.args(["-KILL", &format!("-{pid}")]);
        kill.stdout(std::process::Stdio::null());
        kill.stderr(std::process::Stdio::null());
        let _ = kill.status().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configure_hidden_helpers_compile_and_run_cleanly() {
        let mut std_cmd = std::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" });
        configure_hidden_std_command(&mut std_cmd);
        let mut tokio_cmd = tokio::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" });
        configure_hidden_tokio_command(&mut tokio_cmd);
        #[cfg(windows)]
        assert_eq!(CREATE_NO_WINDOW, 0x0800_0000);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_job_object_kills_child_tree_on_drop() {
        let mut cmd = tokio::process::Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 30",
        ]);
        configure_hidden_tokio_command(&mut cmd);
        let mut child = cmd.spawn().unwrap();
        let pid = child.id().unwrap();
        let job = assign_child_to_job(&child).expect("expected WindowsJobObject");
        let started = std::time::Instant::now();
        // Dropping `job` closes the Job Object handle and must terminate the 30s sleep immediately.
        drop(job);
        let _status = tokio::time::timeout(std::time::Duration::from_secs(5), child.wait())
            .await
            .expect("child should exit immediately after job drop")
            .unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "killed child pid {pid} should exit immediately instead of sleeping 30s"
        );
    }
}
