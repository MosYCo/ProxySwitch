use backswitch_dev_protocol::{
    write_message, ClientMessage, LogRecord, LogStream, MessageReader, ProcessInfo, ProcessState,
    ResponseData, ServerMessage, SpawnRequest, PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::raw::{c_char, c_int};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_LINE_BYTES: usize = 16 * 1024;
const MAX_LOG_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LOG_LINES_PER_ATTACH: usize = 5000;
const DEFAULT_ATTACH_LIMIT: usize = 1000;
const DEFAULT_PTY_COLS: u16 = 120;
const DEFAULT_PTY_ROWS: u16 = 30;

mod sys {
    use std::os::raw::{c_char, c_int, c_ulong};

    extern "C" {
        pub fn setsid() -> c_int;
        pub fn kill(pid: c_int, sig: c_int) -> c_int;
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        pub fn posix_openpt(flags: c_int) -> c_int;
        pub fn grantpt(fd: c_int) -> c_int;
        pub fn unlockpt(fd: c_int) -> c_int;
        pub fn ptsname_r(fd: c_int, buf: *mut c_char, buflen: usize) -> c_int;
        pub fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        pub fn dup2(oldfd: c_int, newfd: c_int) -> c_int;
        pub fn close(fd: c_int) -> c_int;
    }

    pub const O_RDWR: c_int = 2;
    pub const O_NOCTTY: c_int = 0x100;
    pub const TIOCSCTTY: c_ulong = 0x540E;
    pub const TIOCSWINSZ: c_ulong = 0x5414;
    pub const SIGTERM: c_int = 15;
    pub const SIGKILL: c_int = 9;
    pub const ESRCH: i32 = 3;
    pub const EPERM: i32 = 1;
    pub const EIO: i32 = 5;
}

#[derive(Debug, Clone)]
struct Options {
    socket: PathBuf,
    log_root: PathBuf,
    idle_seconds: u64,
}

pub fn run_cli() -> Result<(), String> {
    let mut args = std::env::args();
    let _ = args.next();
    let Some(command) = args.next() else {
        return Err("用法：backswitch-dev-helper <daemon|bridge> --socket PATH --log-root PATH [--idle-seconds N]".into());
    };
    if matches!(command.as_str(), "--version" | "-V" | "version") {
        println!(
            "backswitch-dev-helper {} protocol {}",
            env!("CARGO_PKG_VERSION"),
            PROTOCOL_VERSION
        );
        return Ok(());
    }
    let options = parse_options(args)?;
    match command.as_str() {
        "daemon" => run_daemon(options),
        "bridge" => run_bridge(options),
        other => Err(format!("未知命令：{other}")),
    }
}

fn parse_options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut socket = None;
    let mut log_root = None;
    let mut idle_seconds = 900u64;
    let mut args = args.peekable();
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("参数 {flag} 缺少取值"))?;
        match flag.as_str() {
            "--socket" => socket = Some(PathBuf::from(value)),
            "--log-root" => log_root = Some(PathBuf::from(value)),
            "--idle-seconds" => {
                idle_seconds = value
                    .parse::<u64>()
                    .map_err(|_| format!("无法解析 --idle-seconds：{value}"))?;
            }
            other => return Err(format!("未知参数：{other}")),
        }
    }
    Ok(Options {
        socket: socket.ok_or_else(|| "缺少 --socket".to_string())?,
        log_root: log_root.ok_or_else(|| "缺少 --log-root".to_string())?,
        idle_seconds,
    })
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| format!("无法设置权限 {}：{error}", path.display()))
}

struct Broadcaster {
    next_id: AtomicU64,
    clients: Mutex<HashMap<u64, mpsc::Sender<ServerMessage>>>,
}

impl Broadcaster {
    fn new() -> Self {
        Self {
            next_id: AtomicU64::new(0),
            clients: Mutex::new(HashMap::new()),
        }
    }

    fn add(&self, sender: mpsc::Sender<ServerMessage>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        self.clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(id, sender);
        id
    }

    fn remove(&self, id: u64) {
        self.clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&id);
    }

    fn count(&self) -> usize {
        self.clients
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    fn broadcast(&self, message: &ServerMessage) {
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        clients.retain(|_, sender| sender.send(message.clone()).is_ok());
    }
}

struct Daemon {
    socket: PathBuf,
    log_root: PathBuf,
    idle_seconds: u64,
    broadcaster: Arc<Broadcaster>,
    sessions: Mutex<HashMap<(String, String), Arc<Session>>>,
    next_run: AtomicU64,
    shutdown: AtomicBool,
    last_activity: Mutex<Instant>,
}

impl Daemon {
    fn touch(&self) {
        *self
            .last_activity
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Instant::now();
    }

    fn last_activity_elapsed(&self) -> Duration {
        self.last_activity
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .elapsed()
    }

    fn request_shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.touch();
    }

    fn has_active_sessions(&self) -> bool {
        self.sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .any(|session| {
                session
                    .info
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .is_active()
            })
    }

    fn find_session(&self, project_id: &str, task_id: &str) -> Result<Arc<Session>, String> {
        validate_id(project_id, "项目标识")?;
        validate_id(task_id, "任务标识")?;
        self.sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&(project_id.to_string(), task_id.to_string()))
            .cloned()
            .ok_or_else(|| format!("任务 {project_id}/{task_id} 未由 daemon 运行"))
    }

    fn spawn(self: &Arc<Self>, request: SpawnRequest) -> Result<ProcessInfo, String> {
        validate_spawn_request(&request)?;
        let key = (request.project_id.clone(), request.task_id.clone());
        if let Some(existing) = self
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .cloned()
        {
            let info = existing.snapshot();
            if info.is_active() {
                return Err(format!(
                    "任务「{}/{}」正在运行（PID {}）",
                    request.project_id, request.task_id, info.pid
                ));
            }
        }

        let run_id = self.next_run.fetch_add(1, Ordering::Relaxed) + 1;
        let task_dir = self
            .log_root
            .join(&request.project_id)
            .join(&request.task_id);
        fs::create_dir_all(&task_dir)
            .map_err(|error| format!("无法创建日志目录 {}：{error}", task_dir.display()))?;
        let _ = set_mode(&task_dir, 0o700);
        let log_path = task_dir.join(format!("run-{run_id}.jsonl"));
        let log_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|error| format!("无法打开日志文件 {}：{error}", log_path.display()))?;
        let log_bytes = log_file.metadata().map(|meta| meta.len()).unwrap_or(0);

        let cols = request.cols.unwrap_or(DEFAULT_PTY_COLS).clamp(1, 1000);
        let rows = request.rows.unwrap_or(DEFAULT_PTY_ROWS).clamp(1, 1000);
        let mut command = build_shell_command(&request, request.use_pty)?;
        let (child, input, readers) = if request.use_pty {
            let (master, slave) = open_pty()?;
            set_winsize(master.as_raw_fd(), cols, rows)?;
            let master_reader = master
                .try_clone()
                .map_err(|error| format!("无法复制 PTY 主端：{error}"))?;
            let slave_fd = slave.as_raw_fd();
            command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            unsafe {
                command.pre_exec(move || {
                    if sys::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    for target in [0, 1, 2] {
                        if sys::dup2(slave_fd, target) < 0 {
                            return Err(io::Error::last_os_error());
                        }
                    }
                    if slave_fd > 2 {
                        sys::close(slave_fd);
                    }
                    if sys::ioctl(0, sys::TIOCSCTTY, 0 as c_int) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command
                .spawn()
                .map_err(|error| format!("无法启动 PTY 进程「{}」：{error}", request.program))?;
            drop(slave);
            let reader: Box<dyn Read + Send> = Box::new(master_reader);
            (
                child,
                InputState::Pty(Some(master)),
                vec![(reader, LogStream::Stdout, true)],
            )
        } else {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            unsafe {
                command.pre_exec(|| {
                    if sys::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let mut child = command
                .spawn()
                .map_err(|error| format!("无法启动进程「{}」：{error}", request.program))?;
            let stdin = child.stdin.take();
            let stdout: Box<dyn Read + Send> = child
                .stdout
                .take()
                .map(|value| Box::new(value) as Box<dyn Read + Send>)
                .ok_or_else(|| "无法获取子进程标准输出".to_string())?;
            let stderr: Box<dyn Read + Send> = child
                .stderr
                .take()
                .map(|value| Box::new(value) as Box<dyn Read + Send>)
                .ok_or_else(|| "无法获取子进程标准错误".to_string())?;
            (
                child,
                InputState::Pipes(stdin),
                vec![
                    (stdout, LogStream::Stdout, false),
                    (stderr, LogStream::Stderr, false),
                ],
            )
        };
        let pid = child.id();
        let started = now_unix_ms();
        let session = Arc::new(Session {
            project_id: request.project_id.clone(),
            task_id: request.task_id.clone(),
            run_id,
            info: Mutex::new(ProcessInfo {
                project_id: request.project_id.clone(),
                task_id: request.task_id.clone(),
                run_id,
                pid,
                state: ProcessState::Running,
                exit_code: None,
                started_unix_ms: started,
                finished_unix_ms: None,
                message: "运行中".into(),
                last_seq: 0,
                log_file: log_path.to_string_lossy().into_owned(),
            }),
            logs: Mutex::new(LogState {
                file: log_file,
                path: log_path.clone(),
                last_seq: 0,
                bytes: log_bytes,
            }),
            input: Mutex::new(input),
        });

        {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(existing) = sessions.get(&key) {
                if existing
                    .info
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .is_active()
                {
                    drop(sessions);
                    let _ = signal_group(pid, sys::SIGKILL);
                    return Err(format!(
                        "任务「{}/{}」已有运行实例",
                        request.project_id, request.task_id
                    ));
                }
            }
            sessions.insert(key, session.clone());
        }

        let mut reader_handles = Vec::new();
        for (reader, stream, eio_eof) in readers {
            let session = session.clone();
            let broadcaster = self.broadcaster.clone();
            reader_handles.push(thread::spawn(move || {
                read_process_stream(reader, stream, session, broadcaster, eio_eof);
            }));
        }
        let daemon = self.clone();
        let session_wait = session.clone();
        let broadcaster = self.broadcaster.clone();
        thread::spawn(move || {
            wait_process(
                child,
                pid,
                session_wait,
                reader_handles,
                broadcaster,
                daemon,
            );
        });
        self.touch();
        Ok(session.snapshot())
    }

    fn stop(
        &self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        force: bool,
    ) -> Result<ProcessInfo, String> {
        let session = self.find_session(project_id, task_id)?;
        if let Some(expected) = run_id {
            if session.run_id != expected {
                return Err(format!(
                    "运行编号不匹配：当前为 {}，请求为 {expected}",
                    session.run_id
                ));
            }
        }
        let (active, pid) = {
            let mut info = session
                .info
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if !info.is_active() {
                let mut snapshot = info.clone();
                drop(info);
                snapshot.last_seq = session
                    .logs
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .last_seq;
                return Ok(snapshot);
            }
            info.state = ProcessState::Stopping;
            info.message = if force {
                "正在强制终止".into()
            } else {
                "正在停止".into()
            };
            info.last_seq = session
                .logs
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .last_seq;
            (true, info.pid)
        };
        if active {
            let signal = if force { sys::SIGKILL } else { sys::SIGTERM };
            if let Err(error) = signal_group(pid, signal) {
                let mut info = session
                    .info
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                if info.state == ProcessState::Stopping {
                    info.state = ProcessState::Running;
                    info.message = "运行中".into();
                }
                return Err(error);
            }
        }
        let info = session.snapshot();
        self.broadcaster
            .broadcast(&ServerMessage::Process { info: info.clone() });
        self.touch();
        Ok(info)
    }

    fn write_stdin(
        &self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        data: &str,
    ) -> Result<(), String> {
        let session = self.find_session(project_id, task_id)?;
        if let Some(expected) = run_id {
            if session.run_id != expected {
                return Err("运行编号不匹配".into());
            }
        }
        session.write_stdin(data.as_bytes())
    }

    fn resize(
        &self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        cols: u16,
        rows: u16,
    ) -> Result<(), String> {
        let session = self.find_session(project_id, task_id)?;
        if let Some(expected) = run_id {
            if session.run_id != expected {
                return Err("运行编号不匹配".into());
            }
        }
        session.resize(cols.clamp(1, 1000), rows.clamp(1, 1000))
    }

    fn attach_logs(
        &self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        after_seq: u64,
        limit: Option<u32>,
    ) -> Result<(Option<ProcessInfo>, Vec<LogRecord>, u64, bool), String> {
        validate_id(project_id, "项目标识")?;
        validate_id(task_id, "任务标识")?;
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&(project_id.to_string(), task_id.to_string()))
            .cloned();
        let info = session.as_ref().map(|session| session.snapshot());
        let target_run = run_id.or_else(|| info.as_ref().map(|info| info.run_id));
        let task_dir = self.log_root.join(project_id).join(task_id);
        let path = match target_run {
            Some(target_run) => {
                let candidate = task_dir.join(format!("run-{target_run}.jsonl"));
                if candidate.is_file() {
                    Some(candidate)
                } else {
                    session
                        .as_ref()
                        .filter(|session| session.run_id == target_run)
                        .map(|session| PathBuf::from(session.snapshot().log_file))
                        .filter(|path| path.is_file())
                }
            }
            None => latest_run_file(&task_dir),
        };
        let info = info
            .filter(|_| target_run.is_some() && session.as_ref().map(|s| s.run_id) == target_run);
        let mut records = Vec::new();
        if let Some(path) = path {
            let active_session = session
                .as_ref()
                .filter(|session| Some(session.run_id) == target_run);
            if let Some(active_session) = active_session {
                let _logs = active_session
                    .logs
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                records = read_log_records(&path, after_seq)?;
            } else {
                records = read_log_records(&path, after_seq)?;
            }
        }
        let limit = limit
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_ATTACH_LIMIT)
            .clamp(1, MAX_LOG_LINES_PER_ATTACH);
        let has_more = records.len() > limit;
        if has_more {
            records.truncate(limit);
        }
        let next_seq = records.last().map(|record| record.seq).unwrap_or(after_seq);
        Ok((info, records, next_seq, has_more))
    }

    fn list(&self) -> Vec<ProcessInfo> {
        let mut processes: Vec<ProcessInfo> = self
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .map(|session| session.snapshot())
            .collect();
        processes.sort_by(|a, b| {
            a.project_id
                .cmp(&b.project_id)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        processes
    }

    fn force_stop_all(&self) {
        let sessions: Vec<Arc<Session>> = self
            .sessions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .values()
            .cloned()
            .collect();
        let mut active = Vec::new();
        for session in &sessions {
            let info = session
                .info
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if info.is_active() {
                let _ = signal_group(info.pid, sys::SIGKILL);
                active.push(session.clone());
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let any_active = active.iter().any(|session| {
                session
                    .info
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .is_active()
            });
            if !any_active {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

struct LogState {
    file: File,
    path: PathBuf,
    last_seq: u64,
    bytes: u64,
}

enum InputState {
    Pipes(Option<ChildStdin>),
    Pty(Option<File>),
}

struct Session {
    project_id: String,
    task_id: String,
    run_id: u64,
    info: Mutex<ProcessInfo>,
    logs: Mutex<LogState>,
    input: Mutex<InputState>,
}

impl Session {
    fn snapshot(&self) -> ProcessInfo {
        let mut info = self.info.lock().unwrap_or_else(|error| error.into_inner());
        info.last_seq = self
            .logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .last_seq;
        info.clone()
    }

    fn update_info(&self, update: impl FnOnce(&mut ProcessInfo)) -> ProcessInfo {
        let mut info = self.info.lock().unwrap_or_else(|error| error.into_inner());
        update(&mut info);
        info.last_seq = self
            .logs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .last_seq;
        info.clone()
    }

    fn push_log(
        &self,
        stream: LogStream,
        text: String,
        truncated: bool,
        broadcaster: &Broadcaster,
    ) {
        let mut logs = self.logs.lock().unwrap_or_else(|error| error.into_inner());
        logs.last_seq += 1;
        let record = LogRecord {
            project_id: self.project_id.clone(),
            task_id: self.task_id.clone(),
            seq: logs.last_seq,
            run_id: self.run_id,
            unix_ms: now_unix_ms(),
            stream,
            text,
            truncated,
        };
        if let Ok(encoded) = serde_json::to_vec(&record) {
            let record_bytes = encoded.len() as u64 + 1;
            if logs.bytes > 0 && logs.bytes.saturating_add(record_bytes) > MAX_LOG_FILE_BYTES {
                let rotated = rotated_log_path(&logs.path);
                if fs::rename(&logs.path, &rotated).is_ok() {
                    if let Ok(file) = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&logs.path)
                    {
                        logs.file = file;
                        logs.bytes = 0;
                    }
                }
            }
            if logs.file.write_all(&encoded).is_err() || logs.file.write_all(b"\n").is_err() {
                eprintln!("写入任务日志文件失败");
            } else {
                logs.bytes = logs.bytes.saturating_add(record_bytes);
            }
        }
        broadcaster.broadcast(&ServerMessage::Log { record });
    }

    fn write_stdin(&self, data: &[u8]) -> Result<(), String> {
        let mut input = self.input.lock().unwrap_or_else(|error| error.into_inner());
        match &mut *input {
            InputState::Pipes(Some(stdin)) => stdin
                .write_all(data)
                .and_then(|_| stdin.flush())
                .map_err(|error| format!("写入标准输入失败：{error}")),
            InputState::Pty(Some(master)) => master
                .write_all(data)
                .and_then(|_| master.flush())
                .map_err(|error| format!("写入 PTY 失败：{error}")),
            _ => Err("任务已结束或标准输入不可用".into()),
        }
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let input = self.input.lock().unwrap_or_else(|error| error.into_inner());
        match &*input {
            InputState::Pty(Some(master)) => set_winsize(master.as_raw_fd(), cols, rows),
            InputState::Pty(None) => Err("任务已结束或 PTY 不可用".into()),
            InputState::Pipes(_) => Err("仅 PTY 任务支持调整终端窗口大小".into()),
        }
    }

    fn close_input(&self) {
        let mut input = self.input.lock().unwrap_or_else(|error| error.into_inner());
        match &mut *input {
            InputState::Pipes(stdin) => *stdin = None,
            InputState::Pty(master) => *master = None,
        }
    }
}

fn validate_id(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!("{label}无效"));
    }
    Ok(())
}

fn validate_text(value: &str, max: usize, label: &str) -> Result<(), String> {
    if value.len() > max || value.contains('\0') {
        return Err(format!("{label}无效"));
    }
    Ok(())
}

fn validate_spawn_request(request: &SpawnRequest) -> Result<(), String> {
    validate_id(&request.project_id, "项目标识")?;
    validate_id(&request.task_id, "任务标识")?;
    validate_text(&request.working_dir, 1024, "工作目录")?;
    if request.working_dir.trim().is_empty() || request.working_dir.contains('\n') {
        return Err("工作目录不能为空或包含换行".into());
    }
    if !matches!(request.shell.as_str(), "bash" | "zsh" | "sh") {
        return Err(format!("不支持的 Shell：{}", request.shell));
    }
    validate_text(&request.program, 1024, "启动程序")?;
    if request.program.trim().is_empty() {
        return Err("启动程序不能为空".into());
    }
    if request.args.len() > 128 {
        return Err("启动参数过多".into());
    }
    for arg in &request.args {
        validate_text(arg, 1024, "启动参数")?;
        if arg.contains('\n') || arg.contains('\r') {
            return Err("启动参数不能包含换行".into());
        }
    }
    for path in [&request.node_bin_dir, &request.local_bin_dir]
        .into_iter()
        .flatten()
    {
        validate_text(path, 1024, "PATH 目录")?;
    }
    if request.env.len() > 128 {
        return Err("环境变量过多".into());
    }
    for (key, value) in &request.env {
        if key.is_empty()
            || key.len() > 128
            || key.contains('=')
            || key.contains('\0')
            || value.len() > 4096
            || value.contains('\0')
        {
            return Err("环境变量无效".into());
        }
    }
    Ok(())
}

fn expand_tilde(input: &str) -> Result<String, String> {
    if input == "~" || input.starts_with("~/") {
        let home = std::env::var("HOME").map_err(|_| "当前环境没有 HOME".to_string())?;
        if input == "~" {
            return Ok(home);
        }
        return Ok(format!(
            "{}/{}",
            home.trim_end_matches('/'),
            input.trim_start_matches("~/")
        ));
    }
    Ok(input.to_string())
}

fn build_shell_command(request: &SpawnRequest, use_pty: bool) -> Result<Command, String> {
    if !matches!(request.shell.as_str(), "bash" | "zsh" | "sh") {
        return Err(format!("不支持的 Shell：{}", request.shell));
    }
    let shell_exe = crate::resolve::shell_executable(&request.shell)
        .ok_or_else(|| format!("WSL 环境未找到 Shell：{}", request.shell))?;
    let mut command = Command::new(&shell_exe);
    match request.shell.as_str() {
        "bash" => {
            command.args(["--noprofile", "--norc", "-c", r#"exec "$@""#, "--"]);
        }
        "zsh" => {
            command.args(["-f", "-c", r#"exec "$@""#, "--"]);
        }
        _ => {
            command.args(["-c", r#"exec "$@""#, "--"]);
        }
    }
    command.arg(&request.program);
    for arg in &request.args {
        command.arg(arg);
    }
    let working_dir = expand_tilde(&request.working_dir)?;
    if !Path::new(&working_dir).is_dir() {
        return Err(format!("工作目录不存在或不是目录：{working_dir}"));
    }
    command.current_dir(&working_dir);

    let mut path_entries = Vec::new();
    if let Some(local_bin) = request
        .local_bin_dir
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        path_entries.push(PathBuf::from(local_bin));
    }
    if let Some(node_bin) = request
        .node_bin_dir
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        path_entries.push(PathBuf::from(node_bin));
    }
    if let Some(existing) = std::env::var_os("PATH") {
        path_entries.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(path_entries) {
        command.env("PATH", joined);
    }
    if use_pty {
        command.env("TERM", "xterm-256color");
    }
    for (key, value) in &request.env {
        command.env(key, value);
    }
    Ok(command)
}

#[repr(C)]
struct WinSize {
    ws_row: u16,
    ws_col: u16,
    ws_xpixel: u16,
    ws_ypixel: u16,
}

fn set_winsize(fd: RawFd, cols: u16, rows: u16) -> Result<(), String> {
    let size = WinSize {
        ws_row: rows.max(1),
        ws_col: cols.max(1),
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let result = unsafe { sys::ioctl(fd, sys::TIOCSWINSZ, &size as *const WinSize) };
    if result != 0 {
        return Err(format!(
            "设置 PTY 窗口大小失败：{}",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

fn open_pty() -> Result<(File, File), String> {
    let master_fd = unsafe { sys::posix_openpt(sys::O_RDWR | sys::O_NOCTTY) };
    if master_fd < 0 {
        return Err(format!("posix_openpt 失败：{}", io::Error::last_os_error()));
    }
    if unsafe { sys::grantpt(master_fd) } != 0 || unsafe { sys::unlockpt(master_fd) } != 0 {
        let error = io::Error::last_os_error();
        unsafe {
            sys::close(master_fd);
        }
        return Err(format!("初始化 PTY 失败：{error}"));
    }
    let mut name = vec![0 as c_char; 256];
    let rc = unsafe { sys::ptsname_r(master_fd, name.as_mut_ptr(), name.len()) };
    if rc != 0 {
        unsafe {
            sys::close(master_fd);
        }
        return Err(format!(
            "ptsname_r 失败：{}",
            io::Error::from_raw_os_error(rc)
        ));
    }
    let slave_path = unsafe { std::ffi::CStr::from_ptr(name.as_ptr()) }
        .to_str()
        .map_err(|_| "PTY 从端路径不是有效 UTF-8".to_string())?
        .to_string();
    let c_path = CString::new(slave_path.clone()).map_err(|_| "PTY 从端路径无效".to_string())?;
    let slave_fd = unsafe { sys::open(c_path.as_ptr(), sys::O_RDWR | sys::O_NOCTTY) };
    if slave_fd < 0 {
        let error = io::Error::last_os_error();
        unsafe {
            sys::close(master_fd);
        }
        return Err(format!("打开 PTY 从端 {slave_path} 失败：{error}"));
    }
    let master = unsafe { File::from_raw_fd(master_fd) };
    let slave = unsafe { File::from_raw_fd(slave_fd) };
    Ok((master, slave))
}

fn signal_group(pid: u32, signal: c_int) -> Result<(), String> {
    let result = unsafe { sys::kill(-(pid as c_int), signal) };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(sys::ESRCH) {
        return Ok(());
    }
    Err(format!("向进程组 {pid} 发送信号 {signal} 失败：{error}"))
}

fn append_capped(line: &mut Vec<u8>, data: &[u8], truncated: &mut bool) {
    if line.len() >= MAX_LINE_BYTES {
        if !data.is_empty() {
            *truncated = true;
        }
        return;
    }
    let room = MAX_LINE_BYTES - line.len();
    if data.len() > room {
        line.extend_from_slice(&data[..room]);
        *truncated = true;
    } else {
        line.extend_from_slice(data);
    }
}

fn read_process_stream(
    mut reader: Box<dyn Read + Send>,
    stream: LogStream,
    session: Arc<Session>,
    broadcaster: Arc<Broadcaster>,
    eio_eof: bool,
) {
    let mut line = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if eio_eof && error.raw_os_error() == Some(sys::EIO) => break,
            Err(_) => break,
        };
        let mut start = 0;
        for (index, byte) in chunk[..count].iter().enumerate() {
            if *byte == b'\n' {
                append_capped(&mut line, &chunk[start..index], &mut truncated);
                emit_daemon_line(&session, &broadcaster, stream, &line, truncated);
                line.clear();
                truncated = false;
                start = index + 1;
            }
        }
        if start < count {
            append_capped(&mut line, &chunk[start..count], &mut truncated);
        }
    }
    if !line.is_empty() || truncated {
        emit_daemon_line(&session, &broadcaster, stream, &line, truncated);
    }
}

fn emit_daemon_line(
    session: &Session,
    broadcaster: &Broadcaster,
    stream: LogStream,
    line: &[u8],
    truncated: bool,
) {
    let mut line = line;
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    if line.is_empty() {
        return;
    }
    let text = String::from_utf8_lossy(line).into_owned();
    if text.is_empty() {
        return;
    }
    session.push_log(stream, text, truncated, broadcaster);
}

fn wait_process(
    mut child: Child,
    pid: u32,
    session: Arc<Session>,
    readers: Vec<thread::JoinHandle<()>>,
    broadcaster: Arc<Broadcaster>,
    daemon: Arc<Daemon>,
) {
    let status = child.wait();
    let _ = signal_group(pid, sys::SIGKILL);
    session.close_input();
    let deadline = Instant::now() + Duration::from_millis(1000);
    while !readers.iter().all(|reader| reader.is_finished()) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    for reader in readers {
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
    let finished = now_unix_ms();
    let info = match status {
        Ok(status) => {
            let code = match status.code() {
                Some(code) => code,
                None => 128 + status.signal().unwrap_or(0),
            };
            session.update_info(|info| {
                info.state = ProcessState::Exited;
                info.exit_code = Some(code);
                info.finished_unix_ms = Some(finished);
                info.message = format!("进程已退出（退出码 {code}）");
            })
        }
        Err(error) => session.update_info(|info| {
            info.state = ProcessState::Failed;
            info.exit_code = None;
            info.finished_unix_ms = Some(finished);
            info.message = format!("等待进程失败：{error}");
        }),
    };
    broadcaster.broadcast(&ServerMessage::Process { info });
    daemon.touch();
}

fn rotated_log_path(path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path.with_extension("1");
    };
    path.with_file_name(format!("{}.1", name.to_string_lossy()))
}

fn read_log_records(path: &Path, after_seq: u64) -> Result<Vec<LogRecord>, String> {
    let mut records = Vec::new();
    for candidate in [rotated_log_path(path), path.to_path_buf()] {
        let file = match File::open(&candidate) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("无法读取日志文件 {}：{error}", candidate.display())),
        };
        for line in BufReader::new(file).lines() {
            let line = line.map_err(|error| format!("读取日志文件失败：{error}"))?;
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<LogRecord>(&line) {
                Ok(record) if record.seq > after_seq => records.push(record),
                Ok(_) => {}
                Err(error) => eprintln!("跳过无法解析的日志行：{error}"),
            }
        }
    }
    records.sort_by_key(|record| record.seq);
    records.dedup_by_key(|record| record.seq);
    Ok(records)
}

fn latest_run_file(task_dir: &Path) -> Option<PathBuf> {
    let mut latest: Option<(u64, PathBuf)> = None;
    let entries = fs::read_dir(task_dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_str()?;
        let Some(number) = name
            .strip_prefix("run-")
            .and_then(|value| value.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let Ok(run_id) = number.parse::<u64>() else {
            continue;
        };
        if latest.as_ref().is_none_or(|(current, _)| run_id > *current) {
            latest = Some((run_id, entry.path()));
        }
    }
    latest.map(|(_, path)| path)
}

fn send_result(
    sender: &mpsc::Sender<ServerMessage>,
    request_id: u64,
    result: Result<ResponseData, String>,
) {
    let message = match result {
        Ok(data) => ServerMessage::Response {
            request_id,
            data: Some(data),
            error: None,
        },
        Err(error) => ServerMessage::Response {
            request_id,
            data: None,
            error: Some(error),
        },
    };
    let _ = sender.send(message);
}

fn handle_client_message(
    daemon: &Arc<Daemon>,
    message: ClientMessage,
    sender: &mpsc::Sender<ServerMessage>,
) -> bool {
    match message {
        ClientMessage::Hello { protocol, .. } => {
            if protocol != PROTOCOL_VERSION {
                let _ = sender.send(ServerMessage::Response {
                    request_id: 0,
                    data: None,
                    error: Some(format!(
                        "协议版本不匹配：daemon 为 {PROTOCOL_VERSION}，客户端为 {protocol}"
                    )),
                });
                return false;
            }
        }
        ClientMessage::Resolve {
            request_id,
            request,
        } => {
            let result =
                crate::resolve::resolve_task(&request).map(|task| ResponseData::Resolved { task });
            send_result(sender, request_id, result);
        }
        ClientMessage::Spawn {
            request_id,
            request,
        } => {
            let result = daemon
                .spawn(request)
                .map(|info| ResponseData::Spawned { info });
            send_result(sender, request_id, result);
        }
        ClientMessage::Stop {
            request_id,
            project_id,
            task_id,
            run_id,
            force,
        } => {
            let result = daemon
                .stop(&project_id, &task_id, run_id, force)
                .map(|info| ResponseData::Stopped { info });
            send_result(sender, request_id, result);
        }
        ClientMessage::Stdin {
            request_id,
            project_id,
            task_id,
            run_id,
            data,
        } => {
            let result = daemon
                .write_stdin(&project_id, &task_id, run_id, &data)
                .map(|_| ResponseData::Ack);
            send_result(sender, request_id, result);
        }
        ClientMessage::Resize {
            request_id,
            project_id,
            task_id,
            run_id,
            cols,
            rows,
        } => {
            let result = daemon
                .resize(&project_id, &task_id, run_id, cols, rows)
                .map(|_| ResponseData::Ack);
            send_result(sender, request_id, result);
        }
        ClientMessage::AttachLogs {
            request_id,
            project_id,
            task_id,
            run_id,
            after_seq,
            limit,
        } => {
            let result = daemon
                .attach_logs(&project_id, &task_id, run_id, after_seq, limit)
                .map(|(info, records, next_seq, has_more)| ResponseData::Logs {
                    info,
                    records,
                    next_seq,
                    has_more,
                });
            send_result(sender, request_id, result);
        }
        ClientMessage::List { request_id } => {
            let result = Ok(ResponseData::Processes {
                processes: daemon.list(),
            });
            send_result(sender, request_id, result);
        }
        ClientMessage::Shutdown { request_id } => {
            send_result(sender, request_id, Ok(ResponseData::Shutdown));
            daemon.request_shutdown();
        }
    }
    true
}

fn handle_connection(daemon: Arc<Daemon>, stream: UnixStream) {
    daemon.touch();
    let write_stream = match stream.try_clone() {
        Ok(stream) => stream,
        Err(_) => return,
    };
    let read_stream = BufReader::new(stream);
    let (sender, receiver) = mpsc::channel::<ServerMessage>();
    let client_id = daemon.broadcaster.add(sender.clone());
    let _ = sender.send(ServerMessage::Hello {
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
    });
    thread::spawn(move || {
        let mut writer = write_stream;
        while let Ok(message) = receiver.recv() {
            if write_message(&mut writer, &message).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        let mut reader = MessageReader::new(read_stream);
        loop {
            match reader.read_message::<ClientMessage>() {
                Ok(Some(message)) => {
                    daemon.touch();
                    if !handle_client_message(&daemon, message, &sender) {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    eprintln!("读取客户端请求失败：{error}");
                    break;
                }
            }
        }
        daemon.broadcaster.remove(client_id);
        daemon.touch();
    });
}

fn run_daemon(options: Options) -> Result<(), String> {
    fs::create_dir_all(&options.log_root)
        .map_err(|error| format!("无法创建日志根目录：{error}"))?;
    let _ = set_mode(&options.log_root, 0o700);
    if let Some(parent) = options.socket.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("无法创建 socket 目录 {}：{error}", parent.display()))?;
        let _ = set_mode(parent, 0o700);
    }
    if options.socket.exists() {
        match UnixStream::connect(&options.socket) {
            Ok(_) => return Err("daemon 已在运行".into()),
            Err(_) => {
                let _ = fs::remove_file(&options.socket);
            }
        }
    }
    let listener = UnixListener::bind(&options.socket)
        .map_err(|error| format!("无法绑定 socket {}：{error}", options.socket.display()))?;
    let _ = set_mode(&options.socket, 0o600);
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("无法设置监听模式：{error}"))?;
    let daemon = Arc::new(Daemon {
        socket: options.socket.clone(),
        log_root: options.log_root.clone(),
        idle_seconds: options.idle_seconds,
        broadcaster: Arc::new(Broadcaster::new()),
        sessions: Mutex::new(HashMap::new()),
        next_run: AtomicU64::new(now_unix_ms().max(0) as u64),
        shutdown: AtomicBool::new(false),
        last_activity: Mutex::new(Instant::now()),
    });
    loop {
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    handle_connection(daemon.clone(), stream);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    eprintln!("接受连接失败：{error}");
                    break;
                }
            }
        }
        if daemon.shutdown.load(Ordering::Acquire) {
            break;
        }
        if daemon.idle_seconds > 0
            && daemon.broadcaster.count() == 0
            && !daemon.has_active_sessions()
            && daemon.last_activity_elapsed() >= Duration::from_secs(daemon.idle_seconds)
        {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    thread::sleep(Duration::from_millis(150));
    daemon.force_stop_all();
    let _ = fs::remove_file(&daemon.socket);
    Ok(())
}

fn run_bridge(options: Options) -> Result<(), String> {
    let mut stream = connect_or_start(&options)?;
    let mut write_stream = stream
        .try_clone()
        .map_err(|error| format!("无法复制 socket 句柄：{error}"))?;
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut buffer = [0u8; 16384];
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if write_stream.write_all(&buffer[..count]).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let _ = write_stream.shutdown(Shutdown::Write);
    });
    let stdout = io::stdout();
    let mut output = stdout.lock();
    let mut buffer = [0u8; 16384];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                if output.write_all(&buffer[..count]).is_err() {
                    break;
                }
                let _ = output.flush();
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    Ok(())
}

fn connect_or_start(options: &Options) -> Result<UnixStream, String> {
    if let Ok(stream) = UnixStream::connect(&options.socket) {
        return Ok(stream);
    }
    if let Some(parent) = options.socket.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("无法创建 socket 目录：{error}"))?;
        let _ = set_mode(parent, 0o700);
    }
    fs::create_dir_all(&options.log_root)
        .map_err(|error| format!("无法创建日志根目录：{error}"))?;
    let log_path = options.log_root.join("daemon.log");
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| format!("无法打开 daemon 日志：{error}"))?;
    let exe = std::env::current_exe().map_err(|error| format!("无法定位 helper：{error}"))?;
    let mut command = Command::new(exe);
    command
        .arg("daemon")
        .arg("--socket")
        .arg(&options.socket)
        .arg("--log-root")
        .arg(&options.log_root)
        .arg("--idle-seconds")
        .arg(options.idle_seconds.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            log_file.try_clone().map_err(|error| error.to_string())?,
        ))
        .stderr(Stdio::from(log_file));
    unsafe {
        command.pre_exec(|| {
            if sys::setsid() < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(sys::EPERM) {
                    return Err(error);
                }
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 daemon：{error}"))?;
    let mut exited = None;
    for _ in 0..100 {
        if let Ok(stream) = UnixStream::connect(&options.socket) {
            return Ok(stream);
        }
        if let Ok(Some(status)) = child.try_wait() {
            exited = Some(status.to_string());
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if let Ok(stream) = UnixStream::connect(&options.socket) {
        return Ok(stream);
    }
    if let Some(status) = exited {
        return Err(format!(
            "daemon 启动后退出（{status}），请查看 {}",
            log_path.display()
        ));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err(format!(
        "无法在 5 秒内连接 daemon（{}）",
        options.socket.display()
    ))
}
