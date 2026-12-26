use super::{
    ProcessBackend, ProcessControl, ProcessSpec, ProcessWait, SpawnedProcess, WslProcessSpec,
};
use crate::dev::{WindowsShell, WslShell};
use base64::Engine as _;
use std::ffi::{c_void, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAGS, HANDLE_FLAG_INHERIT, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Console::{
    AttachConsole, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleWindow, CTRL_BREAK_EVENT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, INFINITE,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

static CONSOLE_STOP_LOCK: Mutex<()> = Mutex::new(());

pub struct WindowsBackend;

impl ProcessBackend for WindowsBackend {
    fn spawn(&self, spec: &ProcessSpec) -> Result<SpawnedProcess, String> {
        spawn_windows(spec)
    }

    fn spawn_wsl(&self, spec: &WslProcessSpec) -> Result<SpawnedProcess, String> {
        spawn_wsl_process(spec)
    }
}

struct WinHandle(HANDLE);

unsafe impl Send for WinHandle {}
unsafe impl Sync for WinHandle {}

impl WinHandle {
    fn new(raw: HANDLE) -> Result<Self, String> {
        if raw.is_null() {
            Err(format!(
                "Windows API 未返回有效句柄：{}",
                io::Error::last_os_error()
            ))
        } else {
            Ok(Self(raw))
        }
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn into_raw(self) -> HANDLE {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

impl Drop for WinHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

struct ProcThreadAttributeList {
    buffer: Vec<usize>,
}

impl ProcThreadAttributeList {
    fn new(handles: &[HANDLE]) -> Result<Self, String> {
        let mut size = 0usize;
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        }
        let error = io::Error::last_os_error();
        if size == 0 {
            return Err(format!("InitializeProcThreadAttributeList 失败：{error}"));
        }
        let words = size.div_ceil(std::mem::size_of::<usize>());
        let mut buffer = vec![0usize; words];
        let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(format!(
                "InitializeProcThreadAttributeList 初始化失败：{}",
                io::Error::last_os_error()
            ));
        }
        let mut result = Self { buffer };
        let list = result.ptr();
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr() as *const c_void,
                std::mem::size_of_val(handles),
                null_mut(),
                null(),
            )
        };
        if ok == 0 {
            return Err(format!(
                "UpdateProcThreadAttribute 失败：{}",
                io::Error::last_os_error()
            ));
        }
        Ok(result)
    }

    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        unsafe {
            DeleteProcThreadAttributeList(self.ptr());
        }
    }
}

struct WindowsControl {
    job: Arc<WinHandle>,
    pid: u32,
}

impl ProcessControl for WindowsControl {
    fn request_stop(&self) -> Result<bool, String> {
        Ok(try_console_break(self.pid))
    }

    fn terminate(&self) -> Result<(), String> {
        let ok = unsafe { TerminateJobObject(self.job.raw(), 1) };
        if ok == 0 {
            Err(format!(
                "TerminateJobObject 失败：{}",
                io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }
}

fn try_console_break(pid: u32) -> bool {
    let _guard = CONSOLE_STOP_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !unsafe { GetConsoleWindow() }.is_null() {
        return false;
    }
    if unsafe { AttachConsole(pid) } == 0 {
        return false;
    }
    let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) } != 0;
    unsafe {
        FreeConsole();
    }
    sent
}

struct WindowsWait {
    process: WinHandle,
    job: Arc<WinHandle>,
    pid: u32,
}

impl ProcessWait for WindowsWait {
    fn wait(self: Box<Self>) -> Result<i32, String> {
        let waited = unsafe { WaitForSingleObject(self.process.raw(), INFINITE) };
        if waited != WAIT_OBJECT_0 {
            let error = io::Error::last_os_error();
            unsafe {
                TerminateJobObject(self.job.raw(), 1);
            }
            return Err(format!(
                "等待任务进程结束失败（PID: {}）：{error}",
                self.pid
            ));
        }
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(self.process.raw(), &mut code) };
        let error = (ok == 0).then(io::Error::last_os_error);
        // The root process exiting does not prove that every descendant in the
        // job has exited (T0 W1). Close the owned tree after observing the root.
        unsafe {
            TerminateJobObject(self.job.raw(), 1);
        }
        match error {
            Some(error) => Err(format!(
                "读取任务进程退出码失败（PID: {}）：{error}",
                self.pid
            )),
            None => Ok(code as i32),
        }
    }
}

fn spawn_windows(spec: &ProcessSpec) -> Result<SpawnedProcess, String> {
    let launch = build_launch(spec)?;
    let mut sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };

    let (stdin_read, stdin_write) = create_pipe(&mut sa, "标准输入")?;
    let (stdout_read, stdout_write) = create_pipe(&mut sa, "标准输出")?;
    let (stderr_read, stderr_write) = create_pipe(&mut sa, "标准错误")?;
    set_non_inheritable(&stdin_write)?;
    set_non_inheritable(&stdout_read)?;
    set_non_inheritable(&stderr_read)?;

    let inherited_handles = [stdin_read.raw(), stdout_write.raw(), stderr_write.raw()];
    let mut attributes = ProcThreadAttributeList::new(&inherited_handles)?;

    let job = WinHandle::new(unsafe { CreateJobObjectW(null(), null()) })?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let configured = unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if configured == 0 {
        return Err(format!(
            "SetInformationJobObject 失败：{}",
            io::Error::last_os_error()
        ));
    }

    let mut command_line: Vec<u16> = launch
        .command_line
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let application: Option<Vec<u16>> = launch.application.as_ref().map(|path| {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    });
    let working_dir: Vec<u16> = OsStr::new(&spec.working_dir)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let environment = build_environment_block(&spec.path_prepend);
    let mut creation_flags = CREATE_SUSPENDED
        | CREATE_NO_WINDOW
        | CREATE_NEW_PROCESS_GROUP
        | EXTENDED_STARTUPINFO_PRESENT;
    if environment.is_some() {
        creation_flags |= CREATE_UNICODE_ENVIRONMENT;
    }

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
    startup.StartupInfo.wShowWindow = 0;
    startup.StartupInfo.hStdInput = stdin_read.raw();
    startup.StartupInfo.hStdOutput = stdout_write.raw();
    startup.StartupInfo.hStdError = stderr_write.raw();
    startup.lpAttributeList = attributes.ptr();

    let mut info = PROCESS_INFORMATION::default();
    let created = unsafe {
        CreateProcessW(
            application.as_ref().map_or(null(), |path| path.as_ptr()),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            creation_flags,
            environment
                .as_ref()
                .map_or(null(), |block| block.as_ptr() as *const c_void),
            working_dir.as_ptr(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    if created == 0 {
        return Err(format!(
            "CreateProcessW 失败：{}",
            io::Error::last_os_error()
        ));
    }
    let process = WinHandle::new(info.hProcess)?;
    let thread = match WinHandle::new(info.hThread) {
        Ok(thread) => thread,
        Err(error) => {
            unsafe {
                TerminateProcess(process.raw(), 1);
            }
            return Err(error);
        }
    };
    drop(stdin_read);
    drop(stdin_write);
    drop(stdout_write);
    drop(stderr_write);

    let assigned = unsafe { AssignProcessToJobObject(job.raw(), process.raw()) };
    if assigned == 0 {
        let error = io::Error::last_os_error();
        unsafe {
            TerminateProcess(process.raw(), 1);
        }
        return Err(format!("AssignProcessToJobObject 失败：{error}"));
    }
    let resumed = unsafe { ResumeThread(thread.raw()) };
    if resumed == u32::MAX {
        let error = io::Error::last_os_error();
        unsafe {
            TerminateJobObject(job.raw(), 1);
        }
        return Err(format!("ResumeThread 失败：{error}"));
    }
    drop(thread);

    let job = Arc::new(job);
    let stdout = unsafe { File::from_raw_handle(stdout_read.into_raw() as RawHandle) };
    let stderr = unsafe { File::from_raw_handle(stderr_read.into_raw() as RawHandle) };
    let pid = info.dwProcessId;
    let control = Arc::new(WindowsControl {
        job: job.clone(),
        pid,
    }) as Arc<dyn ProcessControl>;
    let wait = Box::new(WindowsWait { process, job, pid }) as Box<dyn ProcessWait>;
    Ok(SpawnedProcess {
        pid,
        stdout: Some(Box::new(stdout)),
        stderr: Some(Box::new(stderr)),
        control,
        wait,
    })
}

fn create_pipe(
    sa: &mut SECURITY_ATTRIBUTES,
    label: &str,
) -> Result<(WinHandle, WinHandle), String> {
    let mut read: HANDLE = null_mut();
    let mut write: HANDLE = null_mut();
    let ok = unsafe { CreatePipe(&mut read, &mut write, sa, 0) };
    if ok == 0 {
        return Err(format!(
            "创建{label}管道失败：{}",
            io::Error::last_os_error()
        ));
    }
    Ok((WinHandle::new(read)?, WinHandle::new(write)?))
}

fn set_non_inheritable(handle: &WinHandle) -> Result<(), String> {
    let ok = unsafe {
        windows_sys::Win32::Foundation::SetHandleInformation(
            handle.raw(),
            HANDLE_FLAG_INHERIT,
            0 as HANDLE_FLAGS,
        )
    };
    if ok == 0 {
        Err(format!(
            "SetHandleInformation 失败：{}",
            io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

struct LaunchCommand {
    application: Option<PathBuf>,
    command_line: String,
}

fn build_launch(spec: &ProcessSpec) -> Result<LaunchCommand, String> {
    match spec.shell {
        WindowsShell::Powershell => Ok(powershell_launch(&spec.program, &spec.args)),
        WindowsShell::Cmd => Ok(cmd_launch(&spec.program, &spec.args)),
        WindowsShell::Direct => {
            let resolved = resolve_program(&spec.program, &spec.working_dir, &spec.path_prepend)
                .ok_or_else(|| {
                    format!(
                        "未找到可执行程序「{}」；请在任务中填写完整路径或确认 PATH",
                        spec.program
                    )
                })?;
            let extension = resolved
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let program = resolved.to_string_lossy().to_string();
            match extension.as_str() {
                "ps1" => Ok(powershell_launch(&program, &spec.args)),
                "cmd" | "bat" => Ok(cmd_launch(&program, &spec.args)),
                _ => Ok(direct_launch(resolved, &spec.args)),
            }
        }
    }
}

fn direct_launch(executable: PathBuf, args: &[String]) -> LaunchCommand {
    let mut parts = vec![quote_windows_arg(&executable.to_string_lossy())];
    parts.extend(args.iter().map(|arg| quote_windows_arg(arg)));
    LaunchCommand {
        application: Some(executable),
        command_line: parts.join(" "),
    }
}

fn cmd_launch(program: &str, args: &[String]) -> LaunchCommand {
    let cmd = system_exe("System32\\cmd.exe").unwrap_or_else(|| PathBuf::from("cmd.exe"));
    let mut inner = vec![cmd_quote_token(program)];
    inner.extend(args.iter().map(|arg| cmd_quote_token(arg)));
    let command_line = format!(
        "{} /d /s /c \"{}\"",
        quote_windows_arg(&cmd.to_string_lossy()),
        inner.join(" ")
    );
    LaunchCommand {
        application: cmd.is_file().then_some(cmd),
        command_line,
    }
}

fn powershell_launch(program: &str, args: &[String]) -> LaunchCommand {
    let powershell = system_exe("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
        .unwrap_or_else(|| PathBuf::from("powershell.exe"));
    let mut script = format!("& {}", ps_quote(program));
    for arg in args {
        script.push(' ');
        script.push_str(&ps_quote(arg));
    }
    script.push_str("; exit $LASTEXITCODE");
    let mut utf16 = Vec::with_capacity(script.len());
    for unit in script.encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    let mut parts = vec![quote_windows_arg(&powershell.to_string_lossy())];
    for arg in [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
        &encoded,
    ] {
        parts.push(quote_windows_arg(arg));
    }
    LaunchCommand {
        application: powershell.is_file().then_some(powershell),
        command_line: parts.join(" "),
    }
}

fn system_exe(relative: &str) -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = PathBuf::from(root).join(relative);
    path.is_file().then_some(path)
}

fn build_environment_block(path_prepend: &[PathBuf]) -> Option<Vec<u16>> {
    if path_prepend.is_empty() {
        return None;
    }
    let prefix = path_prepend
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(";");
    let mut entries: Vec<(String, OsString)> = Vec::new();
    let mut found_path = false;
    for (key, value) in std::env::vars_os() {
        let key_text = key.to_string_lossy().into_owned();
        if key_text.eq_ignore_ascii_case("PATH") {
            found_path = true;
            let current = value.to_string_lossy();
            let combined = if current.is_empty() {
                prefix.clone()
            } else {
                format!("{prefix};{current}")
            };
            entries.push(("PATH".into(), OsString::from(combined)));
        } else if !key_text.is_empty() && !key_text.contains('=') && !key_text.contains('\0') {
            entries.push((key_text, value));
        }
    }
    if !found_path {
        entries.push(("PATH".into(), OsString::from(prefix)));
    }
    entries.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in entries {
        block.extend(key.encode_utf16());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Some(block)
}

fn resolve_program(program: &str, working_dir: &str, path_prepend: &[PathBuf]) -> Option<PathBuf> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    let path = Path::new(program);
    let extensions = path_extensions();
    let has_separator = program.contains('\\') || program.contains('/');
    if has_separator {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            Path::new(working_dir).join(path)
        };
        return resolve_program_candidate(&candidate, path.extension().is_none(), &extensions);
    }
    for directory in path_prepend {
        if let Some(resolved) =
            resolve_program_candidate(&directory.join(program), true, &extensions)
        {
            return Some(resolved);
        }
    }
    let working_candidate = Path::new(working_dir).join(program);
    if let Some(resolved) = resolve_program_candidate(&working_candidate, true, &extensions) {
        return Some(resolved);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path_var) {
            if let Some(resolved) =
                resolve_program_candidate(&directory.join(program), true, &extensions)
            {
                return Some(resolved);
            }
        }
    }
    None
}

fn resolve_program_candidate(
    candidate: &Path,
    try_extensions: bool,
    extensions: &[String],
) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    if try_extensions {
        for extension in extensions {
            let mut with_extension = candidate.to_path_buf();
            with_extension.set_extension(extension.trim_start_matches('.'));
            if with_extension.is_file() {
                return Some(with_extension);
            }
        }
    }
    None
}

fn path_extensions() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let mut extensions: Vec<String> = raw
        .split(';')
        .filter_map(|extension| {
            let extension = extension.trim().trim_start_matches('.');
            (!extension.is_empty()).then(|| extension.to_ascii_lowercase())
        })
        .collect();
    if extensions.is_empty() {
        extensions = [".COM", ".EXE", ".BAT", ".CMD"]
            .into_iter()
            .map(|extension| extension.trim_start_matches('.').to_ascii_lowercase())
            .collect();
    }
    extensions
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn cmd_quote_token(value: &str) -> String {
    if value.is_empty() {
        return "\"\"".into();
    }
    let escaped = value.replace('"', "\\\"");
    if value
        .chars()
        .any(|ch| ch.is_whitespace() || "\"&|<>()^".contains(ch))
    {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}

fn quote_windows_arg(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".into();
    }
    if !arg.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return arg.to_string();
    }
    let mut result = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                result.push_str(&"\\".repeat(backslashes * 2 + 1));
                result.push('"');
                backslashes = 0;
            }
            other => {
                result.push_str(&"\\".repeat(backslashes));
                result.push(other);
                backslashes = 0;
            }
        }
    }
    result.push_str(&"\\".repeat(backslashes * 2));
    result.push('"');
    result
}

const WSL_ANCHOR_SCRIPT: &str = r##"set -u
run_dir=$1
target=$2
node_bin=$3
local_bin=$4
shell_kind=$5
program=$6
shift 6
args=("$@")
umask 077
mkdir -p -- "$run_dir" 2>/dev/null || exit 24
trap '' TERM INT HUP
stat_line=$(cat "/proc/$$/stat" 2>/dev/null) || exit 25
rest=${stat_line##*) }
set -f
set -- $rest
pgid=${3:-}
sid=${4:-}
start=${20:-}
set +f
for value in "$pgid" "$sid" "$start"; do
  case "$value" in ""|*[!0-9]*) echo "WSL 任务进程身份字段无效" >&2; exit 25 ;; esac
done
boot=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null) || exit 25
[ -n "$boot" ] || exit 25
printf '%s\n' "$boot" "$$" "$pgid" "$sid" "$start" > "$run_dir/identity.tmp" || exit 25
mv -f -- "$run_dir/identity.tmp" "$run_dir/identity" || exit 25

cleanup_group() {
  local statfile line rest pid pgrp pids round
  set +f
  for round in 1 2 3 4 5 6 7 8 9 10; do
    pids=""
    for statfile in /proc/[0-9]*/stat; do
      [ -r "$statfile" ] || continue
      IFS= read -r line < "$statfile" 2>/dev/null || continue
      pid=${line%% *}
      rest=${line##*) }
      set -f
      set -- $rest
      pgrp=${3:-}
      set +f
      [ "$pgrp" = "$pgid" ] || continue
      [ "$pid" = "$$" ] && continue
      pids="$pids $pid"
    done
    [ -z "$pids" ] && break
    kill -s TERM -- $pids 2>/dev/null || true
    sleep 0.1
  done
  if [ -n "$pids" ]; then
    kill -s KILL -- $pids 2>/dev/null || true
  fi
}

finalize() {
  rc=$?
  trap - EXIT
  cleanup_group
  rm -rf -- "$run_dir"
  exit "$rc"
}
trap finalize EXIT

if [ -e "$run_dir/cancel" ]; then exit 23; fi

case "$target" in
  "~") target=$HOME ;;
  "~/"*) target="$HOME/${target#\~/}" ;;
esac
cd -- "$target" || exit 23

if [ "$node_bin" != "-" ]; then
  if [ -n "$local_bin" ]; then
    PATH="$local_bin:$node_bin:$PATH"
  else
    PATH="$node_bin:$PATH"
  fi
elif [ -n "$local_bin" ]; then
  PATH="$local_bin:$PATH"
fi
export PATH

case "$shell_kind" in
  zsh)
    shell_exe=/usr/bin/zsh
    [ -x "$shell_exe" ] || shell_exe=$(command -v zsh 2>/dev/null || true)
    runner=("$shell_exe" -f -c 'exec "$@"' --)
    ;;
  sh)
    shell_exe=/usr/bin/sh
    [ -x "$shell_exe" ] || shell_exe=$(command -v sh 2>/dev/null || true)
    runner=("$shell_exe" -c 'exec "$@"' --)
    ;;
  *)
    shell_exe=/usr/bin/bash
    [ -x "$shell_exe" ] || shell_exe=$(command -v bash 2>/dev/null || true)
    runner=("$shell_exe" --noprofile --norc -c 'exec "$@"' --)
    ;;
esac
if [ -z "$shell_exe" ] || [ ! -x "$shell_exe" ]; then
  echo "未找到 WSL 执行 Shell：$shell_kind" >&2
  exit 126
fi

(
  trap - TERM INT HUP
  exec "${runner[@]}" "$program" "${args[@]}"
) &
child=$!
wait "$child"
rc=$?
exit "$rc"
"##;

const WSL_STOP_SCRIPT: &str = r##"set -u
set -f
run_dir=$1
mode=$2
invalid_identity() {
  echo "WSL 任务进程身份文件无效" >&2
  exit 4
}
identity="$run_dir/identity"
if [ ! -f "$identity" ]; then
  case "$mode" in
    term) tries=40 ;;
    *) tries=100 ;;
  esac
  while [ ! -f "$identity" ] && [ "$tries" -gt 0 ]; do
    sleep 0.05
    tries=$((tries - 1))
  done
fi
if [ ! -f "$identity" ]; then
  mkdir -p -- "$run_dir" 2>/dev/null || true
  : > "$run_dir/cancel" 2>/dev/null || true
  exit 3
fi
{
  IFS= read -r boot
  IFS= read -r pid
  IFS= read -r pgid
  IFS= read -r sid
  IFS= read -r start
} < "$identity" || exit 4
[ -n "$boot" ] || invalid_identity
for value in "$pid" "$pgid" "$sid" "$start"; do
  case "$value" in
    ""|*[!0-9]*) invalid_identity ;;
  esac
done
current_boot=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null) || invalid_identity
[ "$boot" = "$current_boot" ] || exit 4

group_exists() {
  kill -0 -- "-$pgid" 2>/dev/null
}

leader_matches() {
  local line rest
  [ -r "/proc/$pid/stat" ] || return 1
  IFS= read -r line < "/proc/$pid/stat" 2>/dev/null || return 1
  rest=${line##*) }
  set -- $rest
  [ "${3:-}" = "$pgid" ] && [ "${4:-}" = "$sid" ] && [ "${20:-}" = "$start" ]
}

if ! leader_matches; then
  if group_exists; then
    echo "WSL 任务进程组身份不匹配，拒绝发送信号" >&2
    exit 4
  fi
  rm -rf -- "$run_dir"
  exit 0
fi

if [ "$mode" = "term" ]; then
  if kill -s TERM -- "-$pgid" 2>/dev/null; then
    exit 0
  fi
  if ! group_exists; then
    rm -rf -- "$run_dir"
    exit 0
  fi
  echo "无法向 WSL 任务进程组发送 TERM" >&2
  exit 1
fi

kill -s KILL -- "-$pgid" 2>/dev/null || true
tries=60
while group_exists && [ "$tries" -gt 0 ]; do
  kill -s KILL -- "-$pgid" 2>/dev/null || true
  sleep 0.05
  tries=$((tries - 1))
done
if group_exists; then
  echo "WSL 任务进程组在强制终止后仍然存在" >&2
  exit 1
fi
rm -rf -- "$run_dir"
exit 0
"##;

fn windows_system_directory() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn wsl_executable() -> PathBuf {
    let candidate = windows_system_directory().join(r"System32\wsl.exe");
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from("wsl.exe")
    }
}

fn run_wsl_stop_script(
    distro: &str,
    script: &str,
    tag: &str,
    arguments: &[&str],
) -> Result<(i32, Vec<u8>, Vec<u8>), String> {
    let mut command = std::process::Command::new(wsl_executable());
    command
        .arg("-d")
        .arg(distro)
        .arg("--exec")
        .arg("/usr/bin/bash")
        .arg("--noprofile")
        .arg("--norc")
        .arg("-c")
        .arg(script)
        .arg(tag);
    for argument in arguments {
        command.arg(argument);
    }
    command.current_dir(windows_system_directory());
    let output = command
        .output()
        .map_err(|error| format!("无法启动 wsl.exe：{error}"))?;
    Ok((
        output.status.code().unwrap_or(-1),
        output.stdout,
        output.stderr,
    ))
}

fn stderr_snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    let mut snippet: String = text.chars().take(400).collect();
    if text.chars().count() > 400 {
        snippet.push('…');
    }
    snippet
}

struct WslProcessControl {
    distro: String,
    run_dir: String,
    inner: Arc<dyn ProcessControl>,
}

impl ProcessControl for WslProcessControl {
    fn request_stop(&self) -> Result<bool, String> {
        let (code, _stdout, stderr) = run_wsl_stop_script(
            &self.distro,
            WSL_STOP_SCRIPT,
            "backswitch-stop",
            &[&self.run_dir, "term"],
        )?;
        match code {
            0 => Ok(true),
            3 => Ok(false),
            other => Err(format!(
                "WSL 正常停止请求失败（退出码 {other}）：{}",
                stderr_snippet(&stderr)
            )),
        }
    }

    fn terminate(&self) -> Result<(), String> {
        let result = run_wsl_stop_script(
            &self.distro,
            WSL_STOP_SCRIPT,
            "backswitch-stop",
            &[&self.run_dir, "kill"],
        );
        match result {
            Ok((0, _stdout, _stderr)) => {
                let _ = self.inner.terminate();
                Ok(())
            }
            Ok((3, _stdout, _stderr)) => {
                let _ = self.inner.terminate();
                Ok(())
            }
            Ok((code, _stdout, stderr)) => {
                let _ = self.inner.terminate();
                Err(format!(
                    "WSL 强制终止任务失败（退出码 {code}）：{}",
                    stderr_snippet(&stderr)
                ))
            }
            Err(error) => {
                let _ = self.inner.terminate();
                Err(error)
            }
        }
    }
}

struct WslProcessWait {
    inner: Box<dyn ProcessWait>,
}

impl ProcessWait for WslProcessWait {
    fn wait(self: Box<Self>) -> Result<i32, String> {
        self.inner.wait()
    }
}

fn spawn_wsl_process(spec: &WslProcessSpec) -> Result<SpawnedProcess, String> {
    match crate::dev_daemon::spawn_wsl(spec) {
        Ok(spawned) => return Ok(spawned),
        Err(crate::dev_daemon::DaemonSpawnError::Unavailable(error)) => {
            if std::env::var("BACKSWITCH_REQUIRE_DAEMON").as_deref() == Ok("1") {
                return Err(format!("WSL dev-helper daemon 不可用：{error}"));
            }
        }
        Err(crate::dev_daemon::DaemonSpawnError::Failed(error)) => return Err(error),
    }
    spawn_wsl_process_direct(spec)
}

fn spawn_wsl_process_direct(spec: &WslProcessSpec) -> Result<SpawnedProcess, String> {
    let run_dir = format!("/tmp/backswitch-dev-{}", uuid::Uuid::new_v4());
    let shell_name = match spec.shell {
        WslShell::Bash => "bash",
        WslShell::Zsh => "zsh",
        WslShell::Sh => "sh",
    };
    let node_bin = spec.node_bin_dir.as_deref().unwrap_or("-");
    let local_bin = spec.local_bin_dir.as_deref().unwrap_or("");
    let mut arguments: Vec<String> = vec![
        "-d".into(),
        spec.distro.clone(),
        "--exec".into(),
        "/usr/bin/setsid".into(),
        "--wait".into(),
        "/usr/bin/bash".into(),
        "--noprofile".into(),
        "--norc".into(),
        "-c".into(),
        WSL_ANCHOR_SCRIPT.into(),
        "backswitch-anchor".into(),
        run_dir.clone(),
        spec.working_dir.clone(),
        node_bin.into(),
        local_bin.into(),
        shell_name.into(),
        spec.program.clone(),
    ];
    arguments.extend(spec.args.iter().cloned());
    let inner = spawn_windows(&ProcessSpec {
        program: wsl_executable().to_string_lossy().into_owned(),
        args: arguments,
        working_dir: windows_system_directory().to_string_lossy().into_owned(),
        shell: WindowsShell::Direct,
        path_prepend: Vec::new(),
    })?;
    let control = Arc::new(WslProcessControl {
        distro: spec.distro.clone(),
        run_dir: run_dir.clone(),
        inner: inner.control,
    }) as Arc<dyn ProcessControl>;
    let wait = Box::new(WslProcessWait { inner: inner.wait }) as Box<dyn ProcessWait>;
    Ok(SpawnedProcess {
        pid: inner.pid,
        stdout: inner.stdout,
        stderr: inner.stderr,
        control,
        wait,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{DevProject, DevTask, NodeVersionPolicy};
    use std::io::Read;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    fn temp_working_dir() -> String {
        std::env::temp_dir().to_string_lossy().into_owned()
    }

    #[test]
    fn powershell_wrapper_captures_output_and_exit_code() {
        let mut spawned = WindowsBackend
            .spawn(&ProcessSpec {
                program: "cmd.exe".into(),
                args: vec![
                    "/d".into(),
                    "/c".into(),
                    "echo hello & echo err 1>&2 & exit /b 7".into(),
                ],
                working_dir: temp_working_dir(),
                shell: WindowsShell::Powershell,
                path_prepend: Vec::new(),
            })
            .unwrap();
        let mut stdout = String::new();
        if let Some(mut reader) = spawned.stdout.take() {
            reader.read_to_string(&mut stdout).unwrap();
        }
        let mut stderr = String::new();
        if let Some(mut reader) = spawned.stderr.take() {
            reader.read_to_string(&mut stderr).unwrap();
        }
        let code = spawned.wait.wait().unwrap();
        assert_eq!(code, 7, "stdout={stdout:?} stderr={stderr:?}");
        assert!(stdout.to_ascii_lowercase().contains("hello"));
        assert!(stderr.to_ascii_lowercase().contains("err"));
    }

    #[test]
    fn direct_launcher_runs_resolved_executable() {
        let powershell = system_exe("System32\\WindowsPowerShell\\v1.0\\powershell.exe")
            .expect("Windows PowerShell should exist on the build host");
        let mut spawned = WindowsBackend
            .spawn(&ProcessSpec {
                program: powershell.to_string_lossy().into_owned(),
                args: vec![
                    "-NoLogo".into(),
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    "Write-Output 'direct-ok'; exit 3".into(),
                ],
                working_dir: temp_working_dir(),
                shell: WindowsShell::Direct,
                path_prepend: Vec::new(),
            })
            .unwrap();
        let mut stdout = String::new();
        if let Some(mut reader) = spawned.stdout.take() {
            reader.read_to_string(&mut stdout).unwrap();
        }
        let code = spawned.wait.wait().unwrap();
        assert_eq!(code, 3, "stdout={stdout:?}");
        assert!(stdout.contains("direct-ok"));
    }

    #[test]
    fn job_termination_stops_persistent_process_tree() {
        let mut spawned = WindowsBackend
            .spawn(&ProcessSpec {
                program: "cmd.exe".into(),
                args: vec!["/d".into(), "/c".into(), "ping -n 30 127.0.0.1 >nul".into()],
                working_dir: temp_working_dir(),
                shell: WindowsShell::Powershell,
                path_prepend: Vec::new(),
            })
            .unwrap();
        let control = spawned.control;
        let wait = spawned.wait;
        std::thread::sleep(Duration::from_millis(350));
        let (sender, receiver) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let _ = sender.send(wait.wait());
        });
        let _ = spawned.stdout.take();
        let _ = spawned.stderr.take();
        control.terminate().unwrap();
        let result = receiver
            .recv_timeout(Duration::from_secs(8))
            .expect("等待超时：TerminateJobObject 后进程树未退出");
        handle.join().unwrap();
        assert!(result.is_ok(), "wait failed: {result:?}");
    }

    #[tokio::test]
    async fn runtime_runs_real_windows_one_off_task_and_captures_logs() {
        use crate::dev::{DevProject, DevTarget, DevTask, NodeVersionPolicy};
        use crate::dev_runtime::{DevRunPhase, DevRuntime};
        let runtime = DevRuntime::new(crate::events::EventHub::new(), Arc::new(WindowsBackend));
        let task = DevTask {
            id: "task-t2".into(),
            name: "输出测试".into(),
            persistent: false,
            target: DevTarget::Windows {
                working_dir: temp_working_dir(),
                shell: WindowsShell::Powershell,
                program: "cmd.exe".into(),
                args: vec!["/d".into(), "/c".into(), "echo runtime-ok".into()],
            },
            node_version: NodeVersionPolicy::Auto,
            package_manager: crate::dev::PackageManagerPolicy::Auto,
        };
        let project = DevProject {
            id: "project-t2".into(),
            name: "Windows 集成测试".into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: NodeVersionPolicy::Auto,
            default_task_id: task.id.clone(),
            tasks: vec![task.clone()],
        };
        let started = runtime.start(&project, &task).await.unwrap();
        assert_eq!(started.phase, DevRunPhase::Running);

        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        loop {
            let snapshots = runtime.list().await;
            let snapshot = snapshots
                .iter()
                .find(|snapshot| snapshot.project_id == project.id && snapshot.task_id == task.id)
                .expect("run snapshot");
            match snapshot.phase {
                DevRunPhase::Completed => break,
                DevRunPhase::Failed => panic!("task failed: {}", snapshot.message),
                _ if std::time::Instant::now() >= deadline => {
                    panic!("timed out waiting for one-off task: {}", snapshot.message)
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        loop {
            let logs = runtime.logs(&project.id, &task.id);
            if logs
                .lines
                .iter()
                .any(|line| line.text.contains("runtime-ok"))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for captured output: {logs:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn wsl_test_run(
        distro: &str,
        script: &str,
        tag: &str,
        arguments: &[&str],
    ) -> Result<(i32, String, String), String> {
        let mut command = Command::new(wsl_executable());
        command
            .arg("-d")
            .arg(distro)
            .arg("--exec")
            .arg("/usr/bin/bash")
            .arg("--noprofile")
            .arg("--norc")
            .arg("-c")
            .arg(script)
            .arg(tag);
        for argument in arguments {
            command.arg(argument);
        }
        command.current_dir(windows_system_directory());
        let output = command.output().map_err(|error| error.to_string())?;
        Ok((
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ))
    }

    fn wsl_create_fixture(
        distro: &str,
        root: &str,
        name: &str,
        port: u16,
        nvmrc: Option<&str>,
        node_version: Option<&str>,
        package_manager: Option<&str>,
        ignore_term: bool,
    ) -> Result<String, String> {
        let script = r#"set -eu
root=$1
name=$2
port=$3
nvmrc=$4
nodever=$5
pkgmgr=$6
ignore_term=$7
dir="$root/$name"
mkdir -p -- "$root"
rm -rf -- "$dir"
mkdir -p -- "$dir"
[ "$nvmrc" = "-" ] || printf '%s\n' "$nvmrc" > "$dir/.nvmrc"
[ "$nodever" = "-" ] || printf '%s\n' "$nodever" > "$dir/.node-version"
pm_field=""
if [ "$pkgmgr" = "pnpm" ]; then
  printf "lockfileVersion: '9.0'\n" > "$dir/pnpm-lock.yaml"
  pm_field=',"packageManager":"pnpm@11.22.0"'
fi
if [ "$ignore_term" = "1" ]; then
cat > "$dir/server.js" <<'JS'
const http = require('http');
const port = Number(process.argv[2]);
const server = http.createServer((req, res) => {
  console.log('REQ ' + req.url + ' version=' + process.version);
  res.writeHead(200, {'content-type': 'text/plain'});
  res.end('version=' + process.version + '\n');
});
process.on('SIGTERM', () => {
  console.log('IGNORED_TERM version=' + process.version);
});
server.listen(port, '0.0.0.0', () => console.log('READY version=' + process.version + ' port=' + port));
JS
else
cat > "$dir/server.js" <<'JS'
const http = require('http');
const port = Number(process.argv[2]);
const server = http.createServer((req, res) => {
  console.log('REQ ' + req.url + ' version=' + process.version);
  res.writeHead(200, {'content-type': 'text/plain'});
  res.end('version=' + process.version + '\n');
});
process.on('SIGTERM', () => {
  console.log('GOTTERM version=' + process.version);
  process.exit(0);
});
server.listen(port, '0.0.0.0', () => console.log('READY version=' + process.version + ' port=' + port));
JS
fi
cat > "$dir/package.json" <<JSON
{"name":"$name","private":true,"scripts":{"start":"node server.js $port"}$pm_field}
JSON
printf '%s\n' "$dir"
"#;
        let port_text = port.to_string();
        let (code, stdout, stderr) = wsl_test_run(
            distro,
            script,
            "backswitch-test-fixture",
            &[
                root,
                name,
                &port_text,
                nvmrc.unwrap_or("-"),
                node_version.unwrap_or("-"),
                package_manager.unwrap_or("-"),
                if ignore_term { "1" } else { "0" },
            ],
        )?;
        if code != 0 {
            return Err(format!(
                "WSL fixture setup failed ({code}): {}{}",
                stdout, stderr
            ));
        }
        Ok(stdout.trim().to_string())
    }

    fn wsl_remove_fixture(distro: &str, root: &str, name: &str) {
        let _ = wsl_test_run(
            distro,
            "rm -rf -- \"$1\"",
            "backswitch-test-cleanup",
            &[&format!("{root}/{name}")],
        );
    }

    fn wsl_curl_path(distro: &str, port: u16, path: &str) -> Result<String, String> {
        let script = "set -eu\ncurl -fsS --max-time 2 \"http://127.0.0.1:$1$2\"";
        let port_text = port.to_string();
        let (code, stdout, stderr) =
            wsl_test_run(distro, script, "backswitch-test-curl", &[&port_text, path])?;
        if code == 0 {
            Ok(stdout)
        } else {
            Err(format!("curl exit {code}: {stderr}"))
        }
    }

    fn wsl_curl(distro: &str, port: u16) -> Result<String, String> {
        wsl_curl_path(distro, port, "/")
    }

    fn wsl_default_node_snapshot(distro: &str) -> Result<String, String> {
        let script = r#"set -eu
export NVM_DIR="$HOME/.nvm"
. "$NVM_DIR/nvm.sh" --no-use >/dev/null 2>&1
printf '%s|%s\n' "$(nvm version default)" "$(nvm which default)"
"#;
        let (code, stdout, stderr) = wsl_test_run(distro, script, "backswitch-test-default", &[])?;
        if code == 0 {
            Ok(stdout.trim().to_string())
        } else {
            Err(format!("default node query exit {code}: {stderr}"))
        }
    }

    fn pick_free_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn version_task(
        id: &str,
        target: crate::dev::DevTarget,
        persistent: bool,
        _program: &str,
        _args: Vec<&str>,
        node_policy: NodeVersionPolicy,
        package_manager: crate::dev::PackageManagerPolicy,
    ) -> DevTask {
        DevTask {
            id: id.into(),
            name: format!("task-{id}"),
            persistent,
            target,
            node_version: node_policy,
            package_manager,
        }
    }

    fn project_for(id: &str, node_version: NodeVersionPolicy, task: &DevTask) -> DevProject {
        DevProject {
            id: id.into(),
            name: format!("project-{id}"),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version,
            default_task_id: task.id.clone(),
            tasks: vec![task.clone()],
        }
    }

    async fn wait_logs_contain(
        runtime: &crate::dev_runtime::DevRuntime,
        project_id: &str,
        task_id: &str,
        needle: &str,
        seconds: u64,
    ) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
        loop {
            let text = runtime
                .logs(project_id, task_id)
                .lines
                .into_iter()
                .map(|line| line.text)
                .collect::<Vec<_>>()
                .join("\n");
            if text.contains(needle) {
                return text;
            }
            if std::time::Instant::now() >= deadline {
                panic!("timed out waiting for log {needle:?}; logs:\n{text}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn wait_http_contains(distro: &str, port: u16, needle: &str, seconds: u64) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Ok(body) = wsl_curl(distro, port) {
                if body.contains(needle) {
                    return body;
                }
            }
            if std::time::Instant::now() >= deadline {
                panic!("timed out waiting for HTTP {port} to contain {needle:?}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[tokio::test]
    #[ignore = "requires local nvm-windows with an installed default Node.js"]
    async fn t4_windows_npm_routes_selected_node_version_and_reports_missing_version() {
        use crate::dev::{DevTarget, NodeVersionPolicy, PackageManagerPolicy, WindowsShell};
        use crate::dev_runtime::{DevRunPhase, DevRuntime};
        use crate::events::EventHub;

        let output = match Command::new("nvm.exe")
            .args(["default", "--json"])
            .current_dir(windows_system_directory())
            .output()
        {
            Ok(output) => output,
            Err(_) => return,
        };
        if !output.status.success() {
            return;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let start = text.find('{');
        let end = text.rfind('}');
        let Some(version) = start
            .zip(end)
            .and_then(|(start, end)| {
                serde_json::from_str::<serde_json::Value>(&text[start..=end]).ok()
            })
            .and_then(|value| {
                value
                    .get("default")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
            })
        else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("backswitch-t4-win-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(".node-version"), format!("{version}\n")).unwrap();
        std::fs::write(
            dir.join("version.js"),
            "console.log('WINVER=' + process.version + ' NPM=' + (process.env.npm_config_user_agent || ''));\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"win-fixture","private":true,"scripts":{"start":"node version.js"}}"#,
        )
        .unwrap();
        let working_dir = dir.to_string_lossy().into_owned();
        let task = version_task(
            "win-node",
            DevTarget::Windows {
                working_dir: working_dir.clone(),
                shell: WindowsShell::Direct,
                program: "npm".into(),
                args: vec!["run".into(), "start".into()],
            },
            false,
            "npm",
            vec!["run", "start"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let project = project_for("win", NodeVersionPolicy::Auto, &task);
        let runtime = DevRuntime::new(EventHub::new(), Arc::new(WindowsBackend));
        let started = runtime.start(&project, &task).await.unwrap();
        assert_eq!(started.phase, DevRunPhase::Running);
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            let snapshots = runtime.list().await;
            let snapshot = snapshots
                .iter()
                .find(|snapshot| snapshot.project_id == project.id && snapshot.task_id == task.id)
                .unwrap();
            match snapshot.phase {
                DevRunPhase::Completed => break,
                DevRunPhase::Failed => panic!("task failed: {}", snapshot.message),
                _ if std::time::Instant::now() >= deadline => {
                    panic!("timed out: {}", snapshot.message)
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let logs = runtime.logs(&project.id, &task.id);
        let text = logs
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(&format!("Node.js v{version}")), "{text}");
        assert!(text.contains("npm "), "{text}");
        assert!(text.contains(&format!("WINVER=v{version}")), "{text}");
        assert!(
            text.contains("npm_config_user_agent") || text.contains("npm/"),
            "{text}"
        );

        let missing_dir =
            std::env::temp_dir().join(format!("backswitch-t4-missing-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&missing_dir).unwrap();
        std::fs::write(missing_dir.join(".node-version"), "99.99.99\n").unwrap();
        let missing_task = version_task(
            "win-missing",
            DevTarget::Windows {
                working_dir: missing_dir.to_string_lossy().into_owned(),
                shell: WindowsShell::Direct,
                program: "node".into(),
                args: vec!["--version".into()],
            },
            false,
            "node",
            vec!["--version"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let missing_project = project_for("win-missing", NodeVersionPolicy::Auto, &missing_task);
        let error = runtime
            .start(&missing_project, &missing_task)
            .await
            .unwrap_err();
        assert!(
            error.contains("未安装") || error.contains("工具链预检失败"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&missing_dir);
        let _ = std::fs::remove_dir_all(&dir);

        if crate::dev_tools::pnpm_available_for_test() {
            let pnpm_dir =
                std::env::temp_dir().join(format!("backswitch-t4-pnpm-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&pnpm_dir).unwrap();
            std::fs::write(pnpm_dir.join(".node-version"), format!("{version}\n")).unwrap();
            std::fs::write(
                pnpm_dir.join("package.json"),
                r#"{"name":"win-pnpm-fixture","private":true}"#,
            )
            .unwrap();
            let pnpm_task = version_task(
                "win-pnpm",
                DevTarget::Windows {
                    working_dir: pnpm_dir.to_string_lossy().into_owned(),
                    shell: WindowsShell::Direct,
                    program: "pnpm".into(),
                    args: vec!["--version".into()],
                },
                false,
                "pnpm",
                vec!["--version"],
                NodeVersionPolicy::Inherit,
                PackageManagerPolicy::Auto,
            );
            let pnpm_project = project_for("win-pnpm", NodeVersionPolicy::Auto, &pnpm_task);
            let pnpm_runtime = DevRuntime::new(EventHub::new(), Arc::new(WindowsBackend));
            let pnpm_started = pnpm_runtime.start(&pnpm_project, &pnpm_task).await.unwrap();
            assert_eq!(pnpm_started.phase, DevRunPhase::Running);
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            loop {
                let snapshots = pnpm_runtime.list().await;
                let snapshot = snapshots
                    .iter()
                    .find(|snapshot| {
                        snapshot.project_id == pnpm_project.id && snapshot.task_id == pnpm_task.id
                    })
                    .unwrap();
                match snapshot.phase {
                    DevRunPhase::Completed => break,
                    DevRunPhase::Failed => panic!("pnpm task failed: {}", snapshot.message),
                    _ if std::time::Instant::now() >= deadline => {
                        panic!("pnpm timed out: {}", snapshot.message)
                    }
                    _ => {}
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let logs = pnpm_runtime.logs(&pnpm_project.id, &pnpm_task.id);
            let text = logs
                .lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(text.contains(&format!("Node.js v{version}")), "{text}");
            assert!(text.contains("pnpm "), "{text}");
            let _ = std::fs::remove_dir_all(&pnpm_dir);
        }
    }

    #[tokio::test]
    #[ignore = "requires BACKSWITCH_TEST_WSL_DISTRO and BACKSWITCH_TEST_WSL_ROOT pointing to a WSL test directory"]
    async fn t4_wsl_parallel_versions_package_managers_http_and_default_unchanged() {
        use crate::dev::{DevTarget, NodeVersionPolicy, PackageManagerPolicy, WslShell};
        use crate::dev_runtime::{DevRunPhase, DevRuntime};
        use crate::events::EventHub;

        let Ok(distro) = std::env::var("BACKSWITCH_TEST_WSL_DISTRO") else {
            return;
        };
        let Ok(root) = std::env::var("BACKSWITCH_TEST_WSL_ROOT") else {
            return;
        };
        let root = root.trim().trim_end_matches('/').to_string();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let old_name = format!("old-{suffix}");
        let new_name = format!("new-{suffix}");
        let old_port = pick_free_port();
        let new_port = pick_free_port();
        let old_dir = wsl_create_fixture(
            &distro,
            &root,
            &old_name,
            old_port,
            Some("16.20.2"),
            Some("24.19.0"),
            None,
            false,
        )
        .unwrap();
        let new_dir = wsl_create_fixture(
            &distro,
            &root,
            &new_name,
            new_port,
            None,
            Some("24.19.0"),
            Some("pnpm"),
            false,
        )
        .unwrap();
        let default_before = wsl_default_node_snapshot(&distro).unwrap();
        let old_task = version_task(
            "old-web",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: old_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "npm".into(),
                args: vec!["start".into()],
            },
            true,
            "npm",
            vec!["start"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let old_project = project_for("old-web", NodeVersionPolicy::Auto, &old_task);
        let new_task = version_task(
            "new-web",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: new_dir.clone(),
                shell: WslShell::Zsh,
                nvm_dir: None,
                program: "pnpm".into(),
                args: vec!["start".into()],
            },
            true,
            "pnpm",
            vec!["start"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let new_project = project_for("new-web", NodeVersionPolicy::Auto, &new_task);
        let runtime = DevRuntime::new(EventHub::new(), Arc::new(WindowsBackend));
        let old_started = runtime.start(&old_project, &old_task).await.unwrap();
        let new_started = runtime.start(&new_project, &new_task).await.unwrap();
        assert_eq!(old_started.phase, DevRunPhase::Running);
        assert_eq!(new_started.phase, DevRunPhase::Running);

        let old_logs = wait_logs_contain(
            &runtime,
            &old_project.id,
            &old_task.id,
            "READY version=v16.20.2",
            15,
        )
        .await;
        assert!(old_logs.contains("Node.js v16.20.2"), "{old_logs}");
        assert!(old_logs.contains("npm 8."), "{old_logs}");
        let new_logs = wait_logs_contain(
            &runtime,
            &new_project.id,
            &new_task.id,
            "READY version=v24.19.0",
            15,
        )
        .await;
        assert!(new_logs.contains("Node.js v24.19.0"), "{new_logs}");
        assert!(new_logs.contains("pnpm 11."), "{new_logs}");
        let old_body = wait_http_contains(&distro, old_port, "version=v16.20.2", 8).await;
        let new_body = wait_http_contains(&distro, new_port, "version=v24.19.0", 8).await;
        assert!(old_body.contains("version=v16.20.2"), "{old_body}");
        assert!(new_body.contains("version=v24.19.0"), "{new_body}");
        let default_during = wsl_default_node_snapshot(&distro).unwrap();
        assert_eq!(default_before, default_during);

        let old_stopped = runtime.stop(&old_project.id, &old_task.id).await.unwrap();
        let new_stopped = runtime.stop(&new_project.id, &new_task.id).await.unwrap();
        assert_eq!(old_stopped.phase, DevRunPhase::Stopped);
        assert_eq!(new_stopped.phase, DevRunPhase::Stopped);
        let default_after = wsl_default_node_snapshot(&distro).unwrap();
        assert_eq!(default_before, default_after);
        let old_after = wait_logs_contain(
            &runtime,
            &old_project.id,
            &old_task.id,
            "GOTTERM version=v16.20.2",
            3,
        )
        .await;
        assert!(old_after.contains("已停止"), "{old_after}");
        let new_after = wait_logs_contain(
            &runtime,
            &new_project.id,
            &new_task.id,
            "GOTTERM version=v24.19.0",
            3,
        )
        .await;
        assert!(new_after.contains("已停止"), "{new_after}");

        // Missing package manager in a selected older Node.js environment.
        let pm_name = format!("pm-missing-{suffix}");
        let pm_dir = wsl_create_fixture(
            &distro,
            &root,
            &pm_name,
            pick_free_port(),
            Some("16.14.0"),
            None,
            None,
            false,
        )
        .unwrap();
        let pm_task = version_task(
            "pm-missing",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: pm_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "pnpm".into(),
                args: vec!["start".into()],
            },
            true,
            "pnpm",
            vec!["start"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let pm_project = project_for("pm-missing", NodeVersionPolicy::Auto, &pm_task);
        let pm_error = runtime.start(&pm_project, &pm_task).await.unwrap_err();
        assert!(
            pm_error.contains("未提供包管理器 pnpm") || pm_error.contains("工具链预检失败"),
            "{pm_error}"
        );

        // Missing Node.js version.
        let missing_name = format!("node-missing-{suffix}");
        let missing_dir = wsl_create_fixture(
            &distro,
            &root,
            &missing_name,
            pick_free_port(),
            Some("99.99.99"),
            None,
            None,
            false,
        )
        .unwrap();
        let missing_task = version_task(
            "wsl-missing",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: missing_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec!["--version".into()],
            },
            false,
            "node",
            vec!["--version"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let missing_project = project_for("wsl-missing", NodeVersionPolicy::Auto, &missing_task);
        let missing_error = runtime
            .start(&missing_project, &missing_task)
            .await
            .unwrap_err();
        assert!(
            missing_error.contains("未安装") || missing_error.contains("工具链预检失败"),
            "{missing_error}"
        );

        // Non-existent working directory must fail preflight, not rely on wsl --cd's exit code.
        let missing_workdir = format!("{root}/no-such-{suffix}");
        let bad_task = version_task(
            "wsl-bad-dir",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: missing_workdir,
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec!["--version".into()],
            },
            false,
            "node",
            vec!["--version"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let bad_project = project_for("wsl-bad-dir", NodeVersionPolicy::Auto, &bad_task);
        let bad_error = runtime.start(&bad_project, &bad_task).await.unwrap_err();
        assert!(
            bad_error.contains("工作目录") || bad_error.contains("预检失败"),
            "{bad_error}"
        );

        wsl_remove_fixture(&distro, &root, &old_name);
        wsl_remove_fixture(&distro, &root, &new_name);
        wsl_remove_fixture(&distro, &root, &pm_name);
        wsl_remove_fixture(&distro, &root, &missing_name);
    }

    async fn wait_port_closed(distro: &str, port: u16, seconds: u64) {
        let deadline = std::time::Instant::now() + Duration::from_secs(seconds);
        loop {
            if wsl_curl(distro, port).is_err() {
                return;
            }
            if std::time::Instant::now() >= deadline {
                panic!("port {port} is still serving after stop");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    #[tokio::test]
    #[ignore = "requires BACKSWITCH_TEST_WSL_DISTRO and BACKSWITCH_TEST_WSL_ROOT pointing to a WSL test directory"]
    async fn t4_wsl_immediate_stop_and_forced_termination_leave_no_server() {
        use crate::dev::{DevTarget, NodeVersionPolicy, PackageManagerPolicy, WslShell};
        use crate::dev_runtime::{DevRunPhase, DevRuntime};
        use crate::events::EventHub;

        let Ok(distro) = std::env::var("BACKSWITCH_TEST_WSL_DISTRO") else {
            return;
        };
        let Ok(root) = std::env::var("BACKSWITCH_TEST_WSL_ROOT") else {
            return;
        };
        let root = root.trim().trim_end_matches('/').to_string();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let runtime = DevRuntime::new(EventHub::new(), Arc::new(WindowsBackend));

        let stop_name = format!("stop-{suffix}");
        let stop_port = pick_free_port();
        let stop_dir = wsl_create_fixture(
            &distro,
            &root,
            &stop_name,
            stop_port,
            None,
            Some("24.19.0"),
            None,
            false,
        )
        .unwrap();
        let stop_task = version_task(
            "immediate-stop",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: stop_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec!["server.js".into(), stop_port.to_string()],
            },
            true,
            "node",
            vec!["server.js"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let stop_project = project_for("immediate-stop", NodeVersionPolicy::Auto, &stop_task);
        runtime.start(&stop_project, &stop_task).await.unwrap();
        let stopped = runtime.stop(&stop_project.id, &stop_task.id).await.unwrap();
        assert_eq!(stopped.phase, DevRunPhase::Stopped);
        wait_port_closed(&distro, stop_port, 2).await;
        let logs = runtime.logs(&stop_project.id, &stop_task.id);
        let text = logs
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("已停止"), "{text}");
        wsl_remove_fixture(&distro, &root, &stop_name);

        let forced_name = format!("forced-{suffix}");
        let forced_port = pick_free_port();
        let forced_dir = wsl_create_fixture(
            &distro,
            &root,
            &forced_name,
            forced_port,
            None,
            Some("24.19.0"),
            None,
            true,
        )
        .unwrap();
        let forced_task = version_task(
            "forced-stop",
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: forced_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec!["server.js".into(), forced_port.to_string()],
            },
            true,
            "node",
            vec!["server.js"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let forced_project = project_for("forced-stop", NodeVersionPolicy::Auto, &forced_task);
        runtime.start(&forced_project, &forced_task).await.unwrap();
        wait_logs_contain(
            &runtime,
            &forced_project.id,
            &forced_task.id,
            "READY version=v24.19.0",
            15,
        )
        .await;
        let forced_stopped = runtime
            .stop(&forced_project.id, &forced_task.id)
            .await
            .unwrap();
        assert_eq!(forced_stopped.phase, DevRunPhase::Stopped);
        let logs = wait_logs_contain(
            &runtime,
            &forced_project.id,
            &forced_task.id,
            "IGNORED_TERM version=v24.19.0",
            3,
        )
        .await;
        assert!(logs.contains("已停止"), "{logs}");
        wait_port_closed(&distro, forced_port, 2).await;
        wsl_remove_fixture(&distro, &root, &forced_name);
    }

    #[tokio::test]
    #[ignore = "requires BACKSWITCH_TEST_WSL_DISTRO, BACKSWITCH_TEST_WSL_ROOT and daemon helper"]
    async fn t4_wsl_daemon_reconnect_replays_missed_logs_and_keeps_task() {
        use crate::dev::{DevTarget, NodeVersionPolicy, PackageManagerPolicy, WslShell};
        use crate::dev_runtime::{DevRunPhase, DevRuntime};
        use crate::events::EventHub;

        let Ok(distro) = std::env::var("BACKSWITCH_TEST_WSL_DISTRO") else {
            return;
        };
        let Ok(root) = std::env::var("BACKSWITCH_TEST_WSL_ROOT") else {
            return;
        };
        let root = root.trim().trim_end_matches('/').to_string();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let name = format!("reconnect-{suffix}");
        let project_id = format!("reconnect-{suffix}");
        let task_id = format!("server-{suffix}");
        let port = pick_free_port();
        let dir = wsl_create_fixture(
            &distro,
            &root,
            &name,
            port,
            None,
            Some("24.19.0"),
            None,
            false,
        )
        .unwrap();
        let task = version_task(
            &task_id,
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec!["server.js".into(), port.to_string()],
            },
            true,
            "node",
            vec!["server.js"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let project = project_for(&project_id, NodeVersionPolicy::Auto, &task);
        let runtime = DevRuntime::new(EventHub::new(), Arc::new(WindowsBackend));
        runtime.start(&project, &task).await.unwrap();
        wait_logs_contain(
            &runtime,
            &project_id,
            &task_id,
            "READY version=v24.19.0",
            15,
        )
        .await;

        wsl_curl_path(&distro, port, "/before").unwrap();
        wait_logs_contain(&runtime, &project_id, &task_id, "REQ /before", 5).await;

        crate::dev_daemon::set_reconnect_paused_for_test(true);
        assert!(crate::dev_daemon::drop_bridge_for_test(&distro));
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            if crate::dev_daemon::is_connected_for_test(&distro) == Some(false) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "daemon client did not observe bridge drop"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // The daemon keeps serving while BackSwitch's bridge is gone. This request
        // is logged only on the WSL side and must be replayed when we reconnect.
        let during = wsl_curl_path(&distro, port, "/during").unwrap();
        assert!(during.contains("version=v24.19.0"), "{during}");
        let before_reconnect = runtime
            .logs(&project_id, &task_id)
            .lines
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !before_reconnect.contains("REQ /during"),
            "{before_reconnect}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;

        crate::dev_daemon::set_reconnect_paused_for_test(false);
        let replayed = wait_logs_contain(&runtime, &project_id, &task_id, "REQ /during", 10).await;
        assert!(replayed.contains("REQ /before"), "{replayed}");

        // The bridge is live again; new output should arrive without another attach.
        let after = wsl_curl_path(&distro, port, "/after").unwrap();
        assert!(after.contains("version=v24.19.0"), "{after}");
        wait_logs_contain(&runtime, &project_id, &task_id, "REQ /after", 5).await;

        let stopped = runtime.stop(&project_id, &task_id).await.unwrap();
        assert_eq!(stopped.phase, DevRunPhase::Stopped);
        wait_port_closed(&distro, port, 2).await;

        let oneoff_id = format!("oneoff-{suffix}");
        let oneoff_task = version_task(
            &format!("oneoff-task-{suffix}"),
            DevTarget::Wsl {
                distro: distro.clone(),
                working_dir: dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "node".into(),
                args: vec![
                    "-e".into(),
                    "console.log('ONEOFF ' + process.version)".into(),
                ],
            },
            false,
            "node",
            vec!["-e"],
            NodeVersionPolicy::Inherit,
            PackageManagerPolicy::Auto,
        );
        let oneoff_project = project_for(&oneoff_id, NodeVersionPolicy::Auto, &oneoff_task);
        runtime.start(&oneoff_project, &oneoff_task).await.unwrap();
        wait_logs_contain(&runtime, &oneoff_id, &oneoff_task.id, "ONEOFF v24.19.0", 8).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        loop {
            let snapshots = runtime.list().await;
            let snapshot = snapshots
                .iter()
                .find(|snapshot| {
                    snapshot.project_id == oneoff_id && snapshot.task_id == oneoff_task.id
                })
                .unwrap();
            match snapshot.phase {
                DevRunPhase::Completed => break,
                DevRunPhase::Failed => panic!("one-off failed: {}", snapshot.message),
                _ if std::time::Instant::now() >= deadline => {
                    panic!("one-off timeout: {}", snapshot.message)
                }
                _ => {}
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        wsl_remove_fixture(&distro, &root, &name);
    }
}
