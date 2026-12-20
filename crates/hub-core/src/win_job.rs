//! Assign membership inside CreateProcessW. A supervisor killed at any
//! point cannot leave behind a suspended or unsupervised MCP process.
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_OBJECT_0},
    System::{
        JobObjects::*,
        SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW},
        Threading::*,
    },
};

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: the null security attributes make this unnamed job non-inheritable.
    let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: creation succeeded and transfers ownership.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the job and matching extended limit structure are live.
    if unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

pub fn supervise(command: Command) -> io::Result<i32> {
    let job = create_job()?;
    let child = spawn(&job, command, 0)?;
    let mut code = 0;
    // SAFETY: the process and job remain live for the wait and exit query.
    unsafe {
        if WaitForSingleObject(child.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
            || GetExitCodeProcess(child.as_raw_handle(), &mut code) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(code as i32)
}

fn duplicate(handle: HANDLE) -> io::Result<OwnedHandle> {
    let mut output = ptr::null_mut();
    // SAFETY: duplicate the live standard handle in this process. Ownership
    // of the inheritable copy transfers to us only on success.
    unsafe {
        let process = GetCurrentProcess();
        if DuplicateHandle(
            process,
            handle,
            process,
            &mut output,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(output))
    }
}

struct Attributes(Vec<usize>);
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: only initialized attribute lists become Attributes.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

fn spawn(job: &OwnedHandle, command: Command, flags: u32) -> io::Result<OwnedHandle> {
    let program = executable(&command)?;
    let application = terminated(program.as_os_str())?;
    let mut line = command_line(&command)?;
    let cwd = command
        .get_current_dir()
        .map(|p| terminated(p.as_os_str()))
        .transpose()?;
    let env = Environment::new(&command)?;
    let handles = [
        duplicate(io::stdin().as_raw_handle())?,
        duplicate(io::stdout().as_raw_handle())?,
        duplicate(io::stderr().as_raw_handle())?,
    ];
    let stdio = handles.each_ref().map(AsRawHandle::as_raw_handle);
    let jobs = [job.as_raw_handle()];
    let mut size = 0;
    // SAFETY: the first call sizes the aligned allocation. The attribute
    // values borrow the handle arrays until the list is deleted. Both arrays,
    // the handles and all terminated UTF-16 buffers outlive CreateProcessW.
    unsafe {
        InitializeProcThreadAttributeList(ptr::null_mut(), 2, 0, &mut size);
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 2, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _attributes = Attributes(storage);
        for (kind, values) in [
            (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_slice()),
            (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, stdio.as_slice()),
        ] {
            if UpdateProcThreadAttribute(
                list,
                0,
                kind as usize,
                values.as_ptr().cast(),
                size_of_val(values),
                ptr::null_mut(),
                ptr::null(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: stdio[0],
                hStdOutput: stdio[1],
                hStdError: stdio[2],
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut info = PROCESS_INFORMATION::default();
        if CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | flags,
            env.0.as_ptr().cast(),
            cwd.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
            &startup.StartupInfo,
            &mut info,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        // No other handle, in particular the job, was inherited.
        drop(OwnedHandle::from_raw_handle(info.hThread));
        Ok(OwnedHandle::from_raw_handle(info.hProcess))
    }
}

fn terminated(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut words = value.encode_wide().collect::<Vec<_>>();
    if words.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    words.push(0);
    Ok(words)
}

fn batch_error() -> io::Error {
    io::Error::other(
        "Windows MCP launch requires a native executable. A .cmd or .bat wrapper cannot be used. For JavaScript, use a trusted node.exe and pass the script path as a separate argument.",
    )
}

// Supply an explicit application name. Do not let Windows guess it from a
// command line containing spaces or search the working directory implicitly.
fn executable(command: &Command) -> io::Result<PathBuf> {
    let mut name = PathBuf::from(command.get_program());
    if name.as_os_str().to_string_lossy().contains('"') {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let bare = name.extension().is_none();
    if bare {
        name.set_extension("exe");
    }
    // Batch files require cmd's separate quoting language. Never pass CRT
    // argv escaping to an implicit shell.
    if name
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
    {
        return Err(batch_error());
    }
    if name.parent() != Some(Path::new("")) {
        return std::path::absolute(name);
    }
    let mut dirs = Vec::new();
    let path = command
        .get_envs()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"));
    if let Some((_, Some(paths))) = path {
        dirs.extend(env::split_paths(paths));
    }
    if let Some(parent) = env::current_exe()?.parent() {
        dirs.push(parent.to_owned());
    }
    for lookup in [GetSystemDirectoryW, GetWindowsDirectoryW] {
        let mut buf = vec![0u16; 32768];
        // SAFETY: buffer and its length in UTF-16 units match.
        let len = unsafe { lookup(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len > 0 && len < buf.len() {
            dirs.push(OsString::from_wide(&buf[..len]).into());
        }
    }
    if path.is_none() {
        if let Some(paths) = env::var_os("PATH") {
            dirs.extend(env::split_paths(&paths));
        }
    }
    // Check for wrappers only to diagnose a failed native lookup. A
    // wrapper earlier on PATH must never shadow a usable executable.
    let mut candidates = dirs
        .iter()
        .filter(|p| p.is_absolute())
        .map(|p| p.join(&name));
    if let Some(exe) = candidates.clone().find(|p| p.is_file()) {
        return Ok(exe);
    }
    if bare
        && candidates
            .any(|p| p.with_extension("cmd").is_file() || p.with_extension("bat").is_file())
    {
        return Err(batch_error());
    }
    Err(io::ErrorKind::NotFound.into())
}

// Standard Windows argv quoting. Double backslashes before a quote or the
// end of a quoted argument and escape literal quotes.
fn command_line(command: &Command) -> io::Result<Vec<u16>> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for word in std::iter::once(command.get_program()).chain(command.get_args()) {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(QUOTE);
        let mut slashes = 0;
        for unit in word.encode_wide() {
            if unit == 0 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            if unit == QUOTE {
                line.extend(std::iter::repeat_n(SLASH, slashes + 1));
            }
            slashes = if unit == SLASH { slashes + 1 } else { 0 };
            line.push(unit);
        }
        line.extend(std::iter::repeat_n(SLASH, slashes));
        line.push(QUOTE);
    }
    line.push(0);
    Ok(line)
}

struct Environment(Vec<u16>);
impl Environment {
    fn new(command: &Command) -> io::Result<Self> {
        let inherited = env::vars_os().collect::<Vec<_>>();
        let mut vars = BTreeMap::new();
        for (key, value) in &inherited {
            vars.insert(
                key.to_ascii_uppercase(),
                (key.as_os_str(), value.as_os_str()),
            );
        }
        for (key, value) in command.get_envs() {
            let name = key.to_ascii_uppercase();
            if let Some(value) = value {
                vars.insert(name, (key, value));
            } else {
                vars.remove(&name);
            }
        }
        let mut block = Self(Vec::with_capacity(
            2 + vars
                .values()
                .map(|(k, v)| k.len() + v.len() + 2)
                .sum::<usize>(),
        ));
        for (key, value) in vars.into_values() {
            if key.encode_wide().chain(value.encode_wide()).any(|c| c == 0) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            block.0.extend(key.encode_wide());
            block.0.push(b'=' as u16);
            block.0.extend(value.encode_wide());
            block.0.push(0);
        }
        if block.0.is_empty() {
            block.0.push(0);
        }
        block.0.push(0);
        Ok(block)
    }
}

impl Drop for Environment {
    fn drop(&mut self) {
        for unit in &mut self.0 {
            // SAFETY: the temporary environment block is exclusively owned.
            unsafe { ptr::write_volatile(unit, 0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warn_002_job_is_live_at_creation_before_the_child_can_run() {
        let job = create_job().unwrap();
        let child = spawn(
            &job,
            Command::new(env::current_exe().unwrap()),
            CREATE_SUSPENDED,
        )
        .unwrap();
        let mut assigned = 0;
        // SAFETY: both handles are live and the output is writable.
        let ok =
            unsafe { IsProcessInJob(child.as_raw_handle(), job.as_raw_handle(), &mut assigned) };
        drop(job);
        // SAFETY: the process handle survives the last job handle.
        let result = unsafe { WaitForSingleObject(child.as_raw_handle(), 5000) };
        if result != WAIT_OBJECT_0 {
            // SAFETY: clean up the test's own suspended process on failure.
            unsafe { TerminateProcess(child.as_raw_handle(), 1) };
        }
        assert_ne!(ok, 0);
        assert_ne!(assigned, 0);
        assert_eq!(result, WAIT_OBJECT_0);
    }
}
