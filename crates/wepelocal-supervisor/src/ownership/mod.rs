//! Windows process ownership. Declare this module only on Windows.

use std::{
    ffi::{OsStr, OsString},
    fs::OpenOptions,
    io,
    mem::{MaybeUninit, size_of},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, WAIT_FAILED,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
            GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
            LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
            STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

const MAX_COMMAND_LINE: usize = 32_767; // UTF-16 code units, including the NUL.
const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;

/// Owns one launch and its job. Dropping it requests termination of all processes
/// still in that job without waiting for them. This is not a sandbox.
#[must_use = "dropping the owner terminates its job"]
pub struct OwnedProcess {
    _job: OwnedHandle,
    process: OwnedHandle,
    id: u32,
}

impl OwnedProcess {
    /// Launches a trusted native `.exe` from absolute `executable` and `cwd` paths.
    /// `args` excludes argv[0] and uses Microsoft CRT quoting, not shell syntax.
    /// No shell, PATH search, or script dispatch is used. The environment is
    /// inherited; no handles are explicitly inherited or stdio redirected.
    /// `no_console` requests `CREATE_NO_WINDOW` for console executables.
    /// If Windows cannot assign the job at creation, the launch fails.
    pub fn spawn(
        executable: &Path,
        cwd: &Path,
        args: &[OsString],
        no_console: bool,
    ) -> io::Result<Self> {
        Self::launch(executable, cwd, args, no_console, None, None)
    }

    /// Starts a job-owned child with a minimal environment and discarded output.
    pub fn spawn_private(
        executable: &Path,
        cwd: &Path,
        args: &[OsString],
        stdin: Option<&impl AsRawHandle>,
    ) -> io::Result<Self> {
        Self::spawn_with_runtime(executable, cwd, args, stdin, None)
    }

    pub(crate) fn spawn_with_runtime(
        executable: &Path,
        cwd: &Path,
        args: &[OsString],
        stdin: Option<&impl AsRawHandle>,
        php: Option<&Path>,
    ) -> io::Result<Self> {
        let windows = std::env::var_os("SystemRoot")
            .ok_or_else(|| invalid_input("SystemRoot unavailable"))?;
        let system32 = Path::new(&windows).join("System32");
        let path = std::env::join_paths(php.into_iter().chain([system32.as_path()]))
            .map_err(|_| invalid_input("invalid runtime PATH"))?;
        let environment = environment_block(&[
            ("Path", path.as_os_str()),
            ("SystemRoot", &windows),
            ("TEMP", cwd.as_os_str()),
            ("TMP", cwd.as_os_str()),
        ])?;
        let null = OpenOptions::new().read(true).write(true).open(r"\\.\NUL")?;
        let input = inheritable_copy(
            stdin.map_or_else(|| null.as_raw_handle(), AsRawHandle::as_raw_handle),
        )?;
        let output = inheritable_copy(null.as_raw_handle())?;
        Self::launch(
            executable,
            cwd,
            args,
            true,
            Some(&environment),
            Some((input.as_raw_handle(), output.as_raw_handle())),
        )
    }

    fn launch(
        executable: &Path,
        cwd: &Path,
        args: &[OsString],
        no_console: bool,
        environment: Option<&[u16]>,
        stdio: Option<(HANDLE, HANDLE)>,
    ) -> io::Result<Self> {
        if !executable
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid_input("executable must have an .exe extension"));
        }
        let application = wide_path(executable)?;
        let directory = wide_path(cwd)?;
        let mut command_line = command_line(&application[..application.len() - 1], args)?;

        let job = create_job()?;
        // Windows retains the address of this value until attributes is dropped.
        let job_list = [job.as_raw_handle()];
        let inherited = stdio.map(|(input, output)| [input, output]);
        let attributes = AttributeList::new(if inherited.is_some() { 2 } else { 1 })?;
        // SAFETY: The list is initialized, and the one-element array and its valid
        // job handle remain live until after the attribute list is deleted.
        if unsafe {
            UpdateProcThreadAttribute(
                attributes.ptr,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                job_list.as_ptr().cast(),
                size_of::<[HANDLE; 1]>(),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        if let Some(handles) = &inherited {
            // SAFETY: The referenced inheritable handles and array outlive CreateProcessW.
            if unsafe {
                UpdateProcThreadAttribute(
                    attributes.ptr,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    size_of::<[HANDLE; 2]>(),
                    null_mut(),
                    null(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.ptr;
        let mut info = PROCESS_INFORMATION::default();
        if let Some((input, output)) = stdio {
            startup.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = input;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = output;
        }
        let flags = EXTENDED_STARTUPINFO_PRESENT
            | if no_console { CREATE_NO_WINDOW } else { 0 }
            | if environment.is_some() {
                CREATE_UNICODE_ENVIRONMENT
            } else {
                0
            };
        // SAFETY: All strings are NUL-terminated and command_line is writable.
        // The startup pointer covers the entire extended struct and its list is
        // live. On success, info receives two handles owned by this caller.
        if unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                null(),
                null(),
                i32::from(inherited.is_some()),
                flags,
                environment.map_or(null(), |v| v.as_ptr().cast()),
                directory.as_ptr(),
                (&raw const startup).cast(),
                &mut info,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful CreateProcessW transferred both handles to us.
        let (process, thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(info.hProcess),
                OwnedHandle::from_raw_handle(info.hThread),
            )
        };
        drop(thread);
        drop(attributes);

        Ok(Self {
            _job: job,
            process,
            id: info.dwProcessId,
        })
    }

    /// Returns the initial child's PID for diagnostics, not for process control.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Polls the initial child, not the whole job. `None` means it has not exited.
    pub fn try_wait(&self) -> io::Result<Option<u32>> {
        wait_on_process(&self.process, 0)
    }

    /// Waits for the initial child and returns `None` on timeout. Nonzero
    /// sub-millisecond fractions round up; timeouts over `u32::MAX - 1`
    /// milliseconds are rejected rather than becoming an infinite wait.
    pub fn wait_timeout(&self, timeout: Duration) -> io::Result<Option<u32>> {
        let millis = u32::try_from(timeout.as_nanos().div_ceil(1_000_000))
            .ok()
            .filter(|&millis| millis != INFINITE)
            .ok_or_else(|| invalid_input("process wait timeout is too large"))?;
        wait_on_process(&self.process, millis)
    }
}

fn inheritable_copy(handle: HANDLE) -> io::Result<OwnedHandle> {
    let mut copy = null_mut();
    // SAFETY: Both process handles refer to this process; the caller owns the source.
    let process = unsafe { GetCurrentProcess() };
    if unsafe {
        DuplicateHandle(
            process,
            handle,
            process,
            &mut copy,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: DuplicateHandle returned a new owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(copy) })
}

fn environment_block(entries: &[(&str, &OsStr)]) -> io::Result<Vec<u16>> {
    let mut entries = entries.to_vec();
    entries.sort_by_key(|(key, _)| key.to_ascii_uppercase());
    let mut block = Vec::new();
    let mut previous = "";
    for (key, value) in entries {
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || key.eq_ignore_ascii_case(previous)
            || value.encode_wide().any(|c| c == 0)
        {
            return Err(invalid_input("invalid child environment"));
        }
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
        previous = key;
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: Null arguments request an unnamed, non-inheritable job.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new handle owned by this caller.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The info class, initialized input struct, and byte size match.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

struct AttributeList {
    ptr: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<MaybeUninit<usize>>,
}

impl AttributeList {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: A null list is the documented size query; bytes is writable.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) };
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || bytes == 0 {
            return Err(error);
        }

        let mut storage = vec![MaybeUninit::uninit(); bytes.div_ceil(size_of::<usize>())];
        let ptr = storage.as_mut_ptr().cast();
        // SAFETY: The backing allocation is word-aligned, is at least bytes long,
        // and will not move or reallocate before the list is deleted.
        if unsafe { InitializeProcThreadAttributeList(ptr, count, 0, &mut bytes) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            ptr,
            _storage: storage,
        })
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: Only initialized lists reach Drop; storage is still live.
        unsafe { DeleteProcThreadAttributeList(self.ptr) };
    }
}

fn wait_on_process(process: &OwnedHandle, millis: u32) -> io::Result<Option<u32>> {
    // SAFETY: The borrowed handle stays valid and refers to a process.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), millis) } {
        WAIT_TIMEOUT => Ok(None),
        WAIT_FAILED => Err(io::Error::last_os_error()),
        WAIT_OBJECT_0 => {
            let mut exit_code = 0;
            // SAFETY: The valid process is signaled and exit_code is writable.
            if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut exit_code) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(exit_code))
        }
        _ => Err(io::Error::other("unexpected process wait result")),
    }
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn wide_path(path: &Path) -> io::Result<Vec<u16>> {
    if !path.is_absolute() {
        return Err(invalid_input("executable and cwd must be absolute paths"));
    }
    let mut wide = Vec::new();
    for unit in path.as_os_str().encode_wide() {
        if unit == 0 || unit == QUOTE {
            return Err(invalid_input("paths cannot contain NUL or double quotes"));
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

fn command_line(program: &[u16], args: &[OsString]) -> io::Result<Vec<u16>> {
    // The CRT parses argv[0] differently: only its surrounding quotes matter.
    let mut line = vec![QUOTE];
    line.extend_from_slice(program);
    line.push(QUOTE);
    for arg in args {
        line.push(b' ' as u16);
        push_arg(&mut line, arg)?;
    }
    if line.len() >= MAX_COMMAND_LINE {
        return Err(invalid_input("Windows command line is too long"));
    }
    line.push(0);
    Ok(line)
}

fn push_arg(line: &mut Vec<u16>, arg: &OsStr) -> io::Result<()> {
    line.push(QUOTE);
    let mut backslashes = 0;
    for unit in arg.encode_wide() {
        match unit {
            0 => return Err(invalid_input("arguments cannot contain NUL")),
            BACKSLASH => backslashes += 1,
            QUOTE => {
                line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        line.push(unit);
        if line.len() >= MAX_COMMAND_LINE {
            return Err(invalid_input("Windows command line is too long"));
        }
    }
    // Escape trailing backslashes so they don't escape our closing quote.
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
    line.push(QUOTE);
    Ok(())
}

#[cfg(test)]
mod tests;
