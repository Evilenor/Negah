//! Runs a decoder as its own, weaker process: low integrity (it can read but hardly write
//! anything), inside a job that caps its memory, forbids child processes and ends it with us.
use std::{ffi::c_void, fs::File, mem::size_of, os::windows::io::FromRawHandle, path::Path};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Security::{Authorization::ConvertStringSidToSidW, *},
        Storage::FileSystem::*,
        System::{JobObjects::*, Pipes::CreatePipe, SystemServices::SE_GROUP_INTEGRITY, Threading::*},
    },
};

/// What the child reads.
pub enum Input<'a> {
    /// A pipe we fill. Such work runs in the background.
    Feed,
    /// One file, opened read-only for this child alone: it can seek in it but never learns its path.
    #[allow(dead_code)] // the preview handler only feeds
    File(&'a Path),
}

pub struct Child {
    process: HANDLE,
    job: HANDLE,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
}

// Process and job handles may be used from any thread.
unsafe impl Send for Child {}
unsafe impl Sync for Child {}

impl Child {
    /// True once it has ended.
    pub fn wait(&self, ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.process, ms) == WAIT_OBJECT_0 }
    }

    /// The preview handler judges by the picture instead.
    #[allow(dead_code)]
    pub fn succeeded(&self) -> bool {
        let mut code = 1;
        unsafe { GetExitCodeProcess(self.process, &mut code).is_ok() && code == 0 }
    }

    pub fn kill(&self) {
        unsafe {
            let _ = TerminateJobObject(self.job, 1);
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            // Closing the job ends whatever is still running in it.
            let _ = CloseHandle(self.job);
            let _ = CloseHandle(self.process);
        }
    }
}

struct Owned(HANDLE);
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// A copy of our own token with its integrity lowered.
unsafe fn low_token() -> Option<Owned> {
    let mut own = Owned(HANDLE::default());
    OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT, &mut own.0).ok()?;
    let mut low = Owned(HANDLE::default());
    DuplicateTokenEx(own.0, TOKEN_ACCESS_MASK(0), None, SecurityImpersonation, TokenPrimary, &mut low.0).ok()?;
    let mut sid = PSID::default();
    ConvertStringSidToSidW(w!("S-1-16-4096"), &mut sid).ok()?;
    let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid, Attributes: SE_GROUP_INTEGRITY as u32 } };
    let set = SetTokenInformation(low.0, TokenIntegrityLevel, &label as *const _ as _, size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid));
    let _ = LocalFree(HLOCAL(sid.0));
    set.ok()?;
    Some(low)
}

/// (our end, the child's end). Only the child's end can be inherited.
unsafe fn pipe(child_reads: bool) -> Option<(Owned, Owned)> {
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: TRUE, ..Default::default() };
    let (mut read, mut write) = (Owned(HANDLE::default()), Owned(HANDLE::default()));
    CreatePipe(&mut read.0, &mut write.0, Some(&inherit), 1 << 16).ok()?;
    let (ours, theirs) = if child_reads { (write, read) } else { (read, write) };
    SetHandleInformation(ours.0, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)).ok()?;
    Some((ours, theirs))
}

unsafe fn nowhere() -> Option<Owned> {
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: TRUE, ..Default::default() };
    CreateFileW(w!("NUL"), (GENERIC_READ | GENERIC_WRITE).0, FILE_SHARE_READ | FILE_SHARE_WRITE, Some(&inherit), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
        .ok()
        .map(Owned)
}

unsafe fn readable(path: &Path) -> Option<Owned> {
    let inherit = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, bInheritHandle: TRUE, ..Default::default() };
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    CreateFileW(&HSTRING::from(path.as_os_str()), GENERIC_READ.0, share, Some(&inherit), OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None)
        .ok()
        .map(Owned)
}

fn file(mut h: Owned) -> File {
    let raw = std::mem::take(&mut h.0);
    unsafe { File::from_raw_handle(raw.0 as _) }
}

/// Starts `exe` with its output on a pipe. `errors_too` puts what it says on that pipe as well.
pub fn spawn(exe: &Path, args: &[&str], input: Input, errors_too: bool, memory: usize) -> Option<Child> {
    unsafe {
        let null = nowhere()?;
        let (from_child, child_out) = pipe(false)?;
        let (to_child, child_in, priority) = match input {
            Input::Feed => pipe(true).map(|(a, b)| (Some(a), b, BELOW_NORMAL_PRIORITY_CLASS))?,
            Input::File(path) => (None, readable(path)?, NORMAL_PRIORITY_CLASS),
        };

        // Windows file names cannot hold quotes, so quoting every argument is enough.
        let quoted = |a: &str| format!("\"{a}{}\"", if a.ends_with('\\') { "\\" } else { "" });
        let line = std::iter::once(exe.to_string_lossy().into_owned()).chain(args.iter().map(|a| a.to_string()));
        let mut line: Vec<u16> = line.map(|a| quoted(&a)).collect::<Vec<_>>().join(" ").encode_utf16().chain([0]).collect();

        // Exactly these three handles are inherited and nothing else of ours.
        let input = child_in.0;
        let mut handles = vec![input, child_out.0, null.0];
        handles.dedup();
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(LPPROC_THREAD_ATTRIBUTE_LIST::default(), 1, 0, &mut size);
        let mut space = vec![0u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(space.as_mut_ptr() as _);
        InitializeProcThreadAttributeList(list, 1, 0, &mut size).ok()?;
        UpdateProcThreadAttribute(list, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, Some(handles.as_ptr() as *const c_void), std::mem::size_of_val(&handles[..]), None, None).ok()?;

        let mut si = STARTUPINFOEXW::default();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_FORCEOFFFEEDBACK;
        si.StartupInfo.hStdInput = input;
        si.StartupInfo.hStdOutput = child_out.0;
        si.StartupInfo.hStdError = if errors_too { child_out.0 } else { null.0 };
        si.lpAttributeList = list;

        let token = low_token()?;
        let system = std::env::var_os("SystemRoot").map(|r| HSTRING::from(Path::new(&r).join("System32").as_os_str()))?;
        let mut pi = PROCESS_INFORMATION::default();
        let started = CreateProcessAsUserW(
            token.0,
            &HSTRING::from(exe.as_os_str()),
            PWSTR(line.as_mut_ptr()),
            None,
            None,
            TRUE,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT | priority,
            None,
            &system,
            &si.StartupInfo,
            &mut pi,
        );
        DeleteProcThreadAttributeList(list);
        started.ok()?;
        let (process, thread) = (Owned(pi.hProcess), Owned(pi.hThread));

        let job = Owned(CreateJobObjectW(None, None).ok()?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = memory;
        let held = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, &limits as *const _ as _, size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32)
            .and_then(|_| AssignProcessToJobObject(job.0, process.0));
        if held.is_err() || ResumeThread(thread.0) == u32::MAX {
            let _ = TerminateProcess(process.0, 1);
            return None;
        }
        let (mut process, mut job) = (process, job);
        Some(Child {
            process: std::mem::take(&mut process.0),
            job: std::mem::take(&mut job.0),
            stdin: to_child.map(file),
            stdout: Some(file(from_child)),
        })
    }
}
