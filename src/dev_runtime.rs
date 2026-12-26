use crate::dev::{DevProject, DevTask, WindowsShell, WslShell};
use crate::dev_tools::{PreparedLaunch, PreparedLaunchKind};
use crate::events::{AppEvent, EventHub};
use chrono::{DateTime, Utc};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_LOG_LINES: usize = 2000;
const MAX_LOG_BYTES: usize = 2 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 16 * 1024;
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(2);
const FORCED_STOP_TIMEOUT: Duration = Duration::from_secs(8);
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevRunPhase {
    Stopped,
    Starting,
    Running,
    Stopping,
    Completed,
    Failed,
}

impl DevRunPhase {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stopped => "未启动",
            Self::Starting => "正在启动",
            Self::Running => "运行中",
            Self::Stopping => "正在停止",
            Self::Completed => "已完成",
            Self::Failed => "失败",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevTaskSnapshot {
    pub project_id: String,
    pub task_id: String,
    pub run_id: u64,
    pub phase: DevRunPhase,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub message: String,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

impl DevTaskSnapshot {
    pub fn idle(project_id: &str, task_id: &str) -> Self {
        Self {
            project_id: project_id.to_string(),
            task_id: task_id.to_string(),
            run_id: 0,
            phase: DevRunPhase::Stopped,
            pid: None,
            exit_code: None,
            message: "尚未启动".into(),
            started_at: None,
            finished_at: None,
        }
    }
}

pub fn format_exit_code(code: i32) -> String {
    if code < 0 {
        format!("0x{:08X}", code as u32)
    } else {
        code.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevLogStream {
    Stdout,
    Stderr,
    System,
}

impl DevLogStream {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stdout => "out",
            Self::Stderr => "err",
            Self::System => "sys",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DevLogLine {
    pub seq: u64,
    pub run_id: u64,
    pub at: DateTime<Utc>,
    pub stream: DevLogStream,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct DevTaskLogView {
    pub project_id: String,
    pub task_id: String,
    pub lines: Vec<DevLogLine>,
    pub dropped: usize,
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DevTaskKey {
    pub project_id: String,
    pub task_id: String,
}

impl DevTaskKey {
    pub fn new(project_id: &str, task_id: &str) -> Self {
        Self {
            project_id: project_id.to_string(),
            task_id: task_id.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProcessSpec {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: String,
    pub shell: WindowsShell,
    pub path_prepend: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct WslProcessSpec {
    pub project_id: String,
    pub task_id: String,
    pub distro: String,
    pub working_dir: String,
    pub shell: WslShell,
    pub node_bin_dir: Option<String>,
    pub local_bin_dir: Option<String>,
    pub program: String,
    pub args: Vec<String>,
}

pub type ProcessOutput = Box<dyn Read + Send + 'static>;

pub struct SpawnedProcess {
    pub pid: u32,
    pub stdout: Option<ProcessOutput>,
    pub stderr: Option<ProcessOutput>,
    pub control: Arc<dyn ProcessControl>,
    pub wait: Box<dyn ProcessWait>,
}

pub trait ProcessBackend: Send + Sync {
    fn spawn(&self, spec: &ProcessSpec) -> Result<SpawnedProcess, String>;

    fn spawn_wsl(&self, spec: &WslProcessSpec) -> Result<SpawnedProcess, String> {
        let _ = spec;
        Err("当前平台的开发任务执行后端不支持 WSL 任务".into())
    }
}

pub trait LaunchPreparer: Send + Sync {
    fn prepare(&self, project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String>;
}

struct DefaultPreparer;

impl LaunchPreparer for DefaultPreparer {
    fn prepare(&self, project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String> {
        crate::dev_tools::prepare_launch(project, task)
    }
}

pub trait ProcessControl: Send + Sync {
    /// Returns true when a cooperative stop request was delivered. `false`
    /// means the caller should terminate the owned job directly.
    fn request_stop(&self) -> Result<bool, String>;
    fn terminate(&self) -> Result<(), String>;
}

pub trait ProcessWait: Send {
    fn wait(self: Box<Self>) -> Result<i32, String>;
}

#[cfg(windows)]
#[path = "dev_runtime_windows.rs"]
mod windows;

#[cfg(windows)]
pub fn default_backend() -> Arc<dyn ProcessBackend> {
    Arc::new(windows::WindowsBackend)
}

#[cfg(not(windows))]
pub fn default_backend() -> Arc<dyn ProcessBackend> {
    Arc::new(UnsupportedBackend)
}

#[cfg(not(windows))]
struct UnsupportedBackend;

#[cfg(not(windows))]
impl ProcessBackend for UnsupportedBackend {
    fn spawn(&self, _spec: &ProcessSpec) -> Result<SpawnedProcess, String> {
        Err("当前平台尚未接入开发服务执行器；Windows 本机任务请在 Windows 版本中运行".into())
    }
}

struct RuntimeEntry {
    snapshot: DevTaskSnapshot,
    control: Option<Arc<dyn ProcessControl>>,
    stop_requested: bool,
}

struct LogJournal {
    tasks: HashMap<DevTaskKey, TaskLogBuffer>,
    version: u64,
}

impl Default for LogJournal {
    fn default() -> Self {
        Self {
            tasks: HashMap::new(),
            version: 0,
        }
    }
}

#[derive(Default)]
struct TaskLogBuffer {
    lines: VecDeque<DevLogLine>,
    next_seq: u64,
    dropped: usize,
    bytes: usize,
}

struct RuntimeInner {
    tasks: tokio::sync::Mutex<HashMap<DevTaskKey, RuntimeEntry>>,
    logs: Mutex<LogJournal>,
    events: EventHub,
    backend: Arc<dyn ProcessBackend>,
    preparer: Arc<dyn LaunchPreparer>,
    next_run: AtomicU64,
    log_notice_pending: AtomicBool,
}

#[derive(Clone)]
pub struct DevRuntime {
    inner: Arc<RuntimeInner>,
}

impl DevRuntime {
    pub fn new(events: EventHub, backend: Arc<dyn ProcessBackend>) -> Self {
        Self::with_preparer(events, backend, Arc::new(DefaultPreparer))
    }

    pub fn with_preparer(
        events: EventHub,
        backend: Arc<dyn ProcessBackend>,
        preparer: Arc<dyn LaunchPreparer>,
    ) -> Self {
        Self {
            inner: Arc::new(RuntimeInner {
                tasks: tokio::sync::Mutex::new(HashMap::new()),
                logs: Mutex::new(LogJournal::default()),
                events,
                backend,
                preparer,
                next_run: AtomicU64::new(0),
                log_notice_pending: AtomicBool::new(false),
            }),
        }
    }

    pub fn default_runtime(events: EventHub) -> Self {
        Self::new(events, default_backend())
    }

    pub fn ack_log_notice(&self) {
        self.inner
            .log_notice_pending
            .store(false, Ordering::Release);
    }

    fn emit_task(&self, key: &DevTaskKey) {
        self.inner.events.emit(AppEvent::DevTaskChanged {
            project_id: key.project_id.clone(),
            task_id: key.task_id.clone(),
        });
    }

    pub async fn start(
        &self,
        project: &DevProject,
        task: &DevTask,
    ) -> Result<DevTaskSnapshot, String> {
        crate::dev::validate_task(task)?;
        let preparer = self.inner.preparer.clone();
        let prepare_project = project.clone();
        let prepare_task = task.clone();
        let prepared =
            tokio::task::spawn_blocking(move || preparer.prepare(&prepare_project, &prepare_task))
                .await
                .map_err(|error| format!("工具链预检后台线程异常：{error}"))?
                .map_err(|error| format!("工具链预检失败：{error}"))?;
        let key = DevTaskKey::new(&project.id, &task.id);
        let (run_id, _snapshot) = {
            let mut tasks = self.inner.tasks.lock().await;
            if let Some(entry) = tasks.get(&key) {
                if entry.snapshot.phase.is_active() {
                    return Err(format!(
                        "任务「{}」正在运行{}",
                        task.name,
                        entry
                            .snapshot
                            .pid
                            .map(|pid| format!("（PID: {pid}）"))
                            .unwrap_or_default()
                    ));
                }
            }
            let run_id = self.inner.next_run.fetch_add(1, Ordering::Relaxed) + 1;
            let snapshot = DevTaskSnapshot {
                project_id: project.id.clone(),
                task_id: task.id.clone(),
                run_id,
                phase: DevRunPhase::Starting,
                pid: None,
                exit_code: None,
                message: "正在启动…".into(),
                started_at: Some(Utc::now()),
                finished_at: None,
            };
            tasks.insert(
                key.clone(),
                RuntimeEntry {
                    snapshot: snapshot.clone(),
                    control: None,
                    stop_requested: false,
                },
            );
            (run_id, snapshot)
        };
        self.push_log(
            &key,
            run_id,
            DevLogStream::System,
            format!("准备启动任务「{}」", task.name),
            false,
        );
        self.push_log(
            &key,
            run_id,
            DevLogStream::System,
            format!("工具链预检：{}", prepared.summary),
            false,
        );
        self.emit_task(&key);

        let backend = self.inner.backend.clone();
        let launch_kind = prepared.kind;
        let spawn_result = tokio::task::spawn_blocking(move || match launch_kind {
            PreparedLaunchKind::Windows(spec) => backend.spawn(&spec),
            PreparedLaunchKind::Wsl(spec) => backend.spawn_wsl(&spec),
        })
        .await;
        let spawned = match spawn_result {
            Ok(Ok(spawned)) => spawned,
            other => {
                let message = match other {
                    Ok(Err(error)) => error,
                    Err(error) => format!("启动任务的后台线程异常：{error}"),
                    Ok(Ok(_)) => unreachable!(),
                };
                let mut tasks = self.inner.tasks.lock().await;
                if let Some(entry) = tasks.get_mut(&key) {
                    if entry.snapshot.run_id == run_id {
                        entry.snapshot.phase = DevRunPhase::Failed;
                        entry.snapshot.message = message.clone();
                        entry.snapshot.finished_at = Some(Utc::now());
                        entry.control = None;
                        entry.stop_requested = false;
                    }
                }
                drop(tasks);
                self.push_log(
                    &key,
                    run_id,
                    DevLogStream::System,
                    format!("启动失败：{message}"),
                    false,
                );
                self.emit_task(&key);
                return Err(message);
            }
        };

        let SpawnedProcess {
            pid,
            stdout,
            stderr,
            control,
            wait,
        } = spawned;
        for (stream, reader) in [
            (DevLogStream::Stdout, stdout),
            (DevLogStream::Stderr, stderr),
        ] {
            if let Some(reader) = reader {
                let runtime = self.clone();
                let key = key.clone();
                tokio::task::spawn_blocking(move || {
                    read_process_output(reader, stream, &runtime, &key, run_id);
                });
            }
        }

        let (snapshot_after, stopping_while_starting) = {
            let mut tasks = self.inner.tasks.lock().await;
            let Some(entry) = tasks.get_mut(&key) else {
                return Err("任务记录在启动期间丢失".into());
            };
            if entry.snapshot.run_id != run_id {
                return Err("任务已被新的运行替换".into());
            }
            let stopping = entry.stop_requested || entry.snapshot.phase == DevRunPhase::Stopping;
            entry.control = Some(control.clone());
            if !stopping {
                entry.snapshot.phase = DevRunPhase::Running;
                entry.snapshot.pid = Some(pid);
                entry.snapshot.message = format!("运行中 · PID {pid}");
            }
            (entry.snapshot.clone(), stopping)
        };

        if stopping_while_starting {
            self.push_log(
                &key,
                run_id,
                DevLogStream::System,
                format!("进程已启动（PID {pid}），但已收到停止请求，正在终止"),
                false,
            );
            let control = control.clone();
            let _ = tokio::task::spawn_blocking(move || control.terminate()).await;
        } else {
            self.push_log(
                &key,
                run_id,
                DevLogStream::System,
                format!("任务已启动 · PID {pid}"),
                false,
            );
        }
        self.emit_task(&key);

        let runtime = self.clone();
        let wait_key = key.clone();
        let persistent = task.persistent;
        tokio::spawn(async move {
            let result = tokio::task::spawn_blocking(move || wait.wait()).await;
            runtime
                .finish_run(wait_key, run_id, persistent, result)
                .await;
        });

        Ok(snapshot_after)
    }

    async fn finish_run(
        &self,
        key: DevTaskKey,
        run_id: u64,
        persistent: bool,
        joined: Result<Result<i32, String>, tokio::task::JoinError>,
    ) {
        let wait_result = match joined {
            Ok(result) => result,
            Err(error) => Err(format!("等待进程结束的后台线程异常：{error}")),
        };
        {
            let mut tasks = self.inner.tasks.lock().await;
            let Some(entry) = tasks.get_mut(&key) else {
                return;
            };
            if entry.snapshot.run_id != run_id {
                return;
            }
            let was_stopping =
                entry.stop_requested || entry.snapshot.phase == DevRunPhase::Stopping;
            let (phase, message, exit_code) = match wait_result {
                Ok(code) if was_stopping => {
                    (DevRunPhase::Stopped, "已停止".to_string(), Some(code))
                }
                Ok(code) if !persistent && code == 0 => {
                    (DevRunPhase::Completed, "执行完成".to_string(), Some(code))
                }
                Ok(code) if !persistent => (
                    DevRunPhase::Failed,
                    format!("执行失败（退出码 {}）", format_exit_code(code)),
                    Some(code),
                ),
                Ok(code) => (
                    DevRunPhase::Failed,
                    format!("进程已退出（退出码 {}）", format_exit_code(code)),
                    Some(code),
                ),
                Err(error) => (DevRunPhase::Failed, error, None),
            };
            entry.snapshot.phase = phase;
            entry.snapshot.message = message.clone();
            entry.snapshot.exit_code = exit_code;
            entry.snapshot.finished_at = Some(Utc::now());
            entry.control = None;
            entry.stop_requested = false;
            let log_text = if was_stopping && exit_code.is_some() && !message.contains("退出码")
            {
                format!(
                    "{message}（退出码 {}）",
                    format_exit_code(exit_code.unwrap_or_default())
                )
            } else {
                message
            };
            // Keep the final log line visible before the terminal state becomes
            // observable to stop() and the caller.
            self.push_log(&key, run_id, DevLogStream::System, log_text, false);
        }
        self.emit_task(&key);
    }

    pub async fn stop(&self, project_id: &str, task_id: &str) -> Result<DevTaskSnapshot, String> {
        let key = DevTaskKey::new(project_id, task_id);
        let (run_id, control, snapshot) = {
            let mut tasks = self.inner.tasks.lock().await;
            let Some(entry) = tasks.get_mut(&key) else {
                return Ok(DevTaskSnapshot::idle(project_id, task_id));
            };
            if !entry.snapshot.phase.is_active() {
                return Ok(entry.snapshot.clone());
            }
            if entry.snapshot.phase == DevRunPhase::Stopping || entry.stop_requested {
                return Ok(entry.snapshot.clone());
            }
            entry.stop_requested = true;
            entry.snapshot.phase = DevRunPhase::Stopping;
            entry.snapshot.message = "正在停止…".into();
            (
                entry.snapshot.run_id,
                entry.control.clone(),
                entry.snapshot.clone(),
            )
        };
        self.push_log(
            &key,
            run_id,
            DevLogStream::System,
            "正在停止任务".into(),
            false,
        );
        self.emit_task(&key);

        let Some(control) = control else {
            // The start operation will observe stop_requested and terminate the
            // freshly spawned process as soon as it has a job handle.
            return Ok(snapshot);
        };
        let graceful = tokio::task::spawn_blocking(move || control.request_stop()).await;
        let signalled = match graceful {
            Ok(Ok(signalled)) => signalled,
            Ok(Err(error)) => {
                self.push_log(
                    &key,
                    run_id,
                    DevLogStream::System,
                    format!("请求正常停止失败，将直接终止任务：{error}"),
                    false,
                );
                false
            }
            Err(error) => {
                self.push_log(
                    &key,
                    run_id,
                    DevLogStream::System,
                    format!("请求停止的后台线程异常：{error}"),
                    false,
                );
                false
            }
        };
        if signalled
            && self
                .wait_for_inactive(&key, run_id, GRACEFUL_STOP_TIMEOUT)
                .await
        {
            return self.snapshot_or_idle(&key, project_id, task_id).await;
        }

        let Some(terminate_control) = self.control_for(&key, run_id).await else {
            if self.wait_for_inactive(&key, run_id, Duration::ZERO).await {
                return self.snapshot_or_idle(&key, project_id, task_id).await;
            }
            return Err("任务控制句柄不可用，无法确认停止".into());
        };
        let terminate_result =
            tokio::task::spawn_blocking(move || terminate_control.terminate()).await;
        match terminate_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                self.push_log(
                    &key,
                    run_id,
                    DevLogStream::System,
                    format!("终止任务进程树失败：{error}"),
                    false,
                );
                if self
                    .wait_for_inactive(&key, run_id, Duration::from_millis(200))
                    .await
                {
                    return self.snapshot_or_idle(&key, project_id, task_id).await;
                }
                return Err(format!("停止任务失败：{error}"));
            }
            Err(error) => {
                return Err(format!("终止任务的后台线程异常：{error}"));
            }
        }
        if self
            .wait_for_inactive(&key, run_id, FORCED_STOP_TIMEOUT)
            .await
        {
            self.snapshot_or_idle(&key, project_id, task_id).await
        } else {
            Err("等待任务退出超时，尚未确认进程已结束".into())
        }
    }

    pub async fn restart(
        &self,
        project: &DevProject,
        task: &DevTask,
    ) -> Result<DevTaskSnapshot, String> {
        let key = DevTaskKey::new(&project.id, &task.id);
        let stopped = self.stop(&project.id, &task.id).await?;
        if stopped.phase.is_active() {
            if !self
                .wait_for_inactive(&key, stopped.run_id, FORCED_STOP_TIMEOUT)
                .await
            {
                return Err("等待任务停止超时，无法重启".into());
            }
        }
        self.start(project, task).await
    }

    async fn control_for(&self, key: &DevTaskKey, run_id: u64) -> Option<Arc<dyn ProcessControl>> {
        let tasks = self.inner.tasks.lock().await;
        tasks
            .get(key)
            .filter(|entry| entry.snapshot.run_id == run_id && entry.snapshot.phase.is_active())
            .and_then(|entry| entry.control.clone())
    }

    async fn wait_for_inactive(&self, key: &DevTaskKey, run_id: u64, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let inactive = {
                let tasks = self.inner.tasks.lock().await;
                tasks.get(key).is_none_or(|entry| {
                    entry.snapshot.run_id != run_id || !entry.snapshot.phase.is_active()
                })
            };
            if inactive {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(STOP_POLL_INTERVAL).await;
        }
    }

    async fn snapshot_or_idle(
        &self,
        key: &DevTaskKey,
        project_id: &str,
        task_id: &str,
    ) -> Result<DevTaskSnapshot, String> {
        let tasks = self.inner.tasks.lock().await;
        Ok(tasks
            .get(key)
            .map(|entry| entry.snapshot.clone())
            .unwrap_or_else(|| DevTaskSnapshot::idle(project_id, task_id)))
    }

    pub async fn stop_project(&self, project_id: &str) -> Result<(), String> {
        let keys: Vec<DevTaskKey> = {
            let tasks = self.inner.tasks.lock().await;
            tasks
                .iter()
                .filter(|(key, entry)| {
                    key.project_id == project_id && entry.snapshot.phase.is_active()
                })
                .map(|(key, _)| key.clone())
                .collect()
        };
        self.stop_keys(keys).await
    }

    pub async fn stop_all(&self) -> Result<(), String> {
        let keys: Vec<DevTaskKey> = {
            let tasks = self.inner.tasks.lock().await;
            tasks
                .iter()
                .filter(|(_, entry)| entry.snapshot.phase.is_active())
                .map(|(key, _)| key.clone())
                .collect()
        };
        self.stop_keys(keys).await
    }

    async fn stop_keys(&self, keys: Vec<DevTaskKey>) -> Result<(), String> {
        if keys.is_empty() {
            return Ok(());
        }
        let mut set = tokio::task::JoinSet::new();
        for key in keys {
            let runtime = self.clone();
            set.spawn(async move {
                let result = runtime.stop(&key.project_id, &key.task_id).await;
                (key, result)
            });
        }
        let mut errors = Vec::new();
        while let Some(result) = set.join_next().await {
            match result {
                Ok((_, Ok(_))) => {}
                Ok((key, Err(error))) => {
                    errors.push(format!("{}/{}: {error}", key.project_id, key.task_id));
                }
                Err(error) => errors.push(format!("等待停止任务的后台线程异常：{error}")),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }

    pub async fn list(&self) -> Vec<DevTaskSnapshot> {
        let tasks = self.inner.tasks.lock().await;
        let mut snapshots: Vec<_> = tasks.values().map(|entry| entry.snapshot.clone()).collect();
        snapshots.sort_by(|a, b| {
            a.project_id
                .cmp(&b.project_id)
                .then_with(|| a.task_id.cmp(&b.task_id))
        });
        snapshots
    }

    fn push_log(
        &self,
        key: &DevTaskKey,
        run_id: u64,
        stream: DevLogStream,
        text: String,
        truncated: bool,
    ) {
        let mut journal = self.inner.logs.lock().unwrap_or_else(|e| e.into_inner());
        journal.version = journal.version.wrapping_add(1);
        let buffer = journal.tasks.entry(key.clone()).or_default();
        let seq = buffer.next_seq;
        buffer.next_seq = buffer.next_seq.wrapping_add(1);
        let bytes = text.len() + std::mem::size_of::<DevLogLine>();
        buffer.bytes = buffer.bytes.saturating_add(bytes);
        buffer.lines.push_back(DevLogLine {
            seq,
            run_id,
            at: Utc::now(),
            stream,
            text,
            truncated,
        });
        while buffer.lines.len() > MAX_LOG_LINES || buffer.bytes > MAX_LOG_BYTES {
            let Some(removed) = buffer.lines.pop_front() else {
                break;
            };
            let removed_bytes = removed.text.len() + std::mem::size_of::<DevLogLine>();
            buffer.bytes = buffer.bytes.saturating_sub(removed_bytes);
            buffer.dropped += 1;
        }
        drop(journal);
        if !self.inner.log_notice_pending.swap(true, Ordering::AcqRel) {
            self.inner.events.emit(AppEvent::DevLogsChanged);
        }
    }

    pub fn logs(&self, project_id: &str, task_id: &str) -> DevTaskLogView {
        let key = DevTaskKey::new(project_id, task_id);
        let journal = self.inner.logs.lock().unwrap_or_else(|e| e.into_inner());
        let buffer = journal.tasks.get(&key);
        DevTaskLogView {
            project_id: project_id.to_string(),
            task_id: task_id.to_string(),
            lines: buffer
                .map(|buffer| buffer.lines.iter().cloned().collect())
                .unwrap_or_default(),
            dropped: buffer.map(|buffer| buffer.dropped).unwrap_or(0),
            version: journal.version,
        }
    }

    pub fn clear_logs(&self, project_id: &str, task_id: &str) {
        let key = DevTaskKey::new(project_id, task_id);
        let mut journal = self.inner.logs.lock().unwrap_or_else(|e| e.into_inner());
        journal.version = journal.version.wrapping_add(1);
        if let Some(buffer) = journal.tasks.get_mut(&key) {
            buffer.lines.clear();
            buffer.bytes = 0;
            buffer.dropped = 0;
            buffer.next_seq = 0;
        }
        drop(journal);
        if !self.inner.log_notice_pending.swap(true, Ordering::AcqRel) {
            self.inner.events.emit(AppEvent::DevLogsChanged);
        }
    }
}

fn read_process_output(
    mut reader: ProcessOutput,
    stream: DevLogStream,
    runtime: &DevRuntime,
    key: &DevTaskKey,
    run_id: u64,
) {
    let mut line = Vec::new();
    let mut truncated = false;
    let mut chunk = [0u8; 8192];
    loop {
        let count = match reader.read(&mut chunk) {
            Ok(0) => {
                if !line.is_empty() || truncated {
                    emit_output_line(runtime, key, run_id, stream, &line, truncated);
                }
                return;
            }
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                runtime.push_log(
                    key,
                    run_id,
                    DevLogStream::System,
                    format!("读取任务输出失败：{error}"),
                    false,
                );
                return;
            }
        };
        let mut start = 0;
        for (index, byte) in chunk[..count].iter().enumerate() {
            if *byte == b'\n' {
                append_capped(&mut line, &chunk[start..index], &mut truncated);
                emit_output_line(runtime, key, run_id, stream, &line, truncated);
                line.clear();
                truncated = false;
                start = index + 1;
            }
        }
        if start < count {
            append_capped(&mut line, &chunk[start..count], &mut truncated);
        }
    }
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

fn emit_output_line(
    runtime: &DevRuntime,
    key: &DevTaskKey,
    run_id: u64,
    stream: DevLogStream,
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
    let text = sanitize_terminal_text(line);
    if text.is_empty() {
        return;
    }
    runtime.push_log(key, run_id, stream, text, truncated);
}

fn sanitize_terminal_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\t' => out.push_str("    "),
            other if !other.is_control() => out.push(other),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{
        DevProject, DevProjectDraft, DevTarget, DevTask, NodeVersionPolicy, PackageManagerPolicy,
    };
    use crate::events::EventHub;
    use std::sync::{Condvar, Mutex};
    use std::time::Instant;

    struct FakeShared {
        state: Mutex<FakeState>,
        condvar: Condvar,
    }

    struct FakeState {
        exited: bool,
        exit_code: i32,
        started: usize,
        terminated: bool,
    }

    struct FakeControl {
        shared: Arc<FakeShared>,
        graceful_available: bool,
    }

    impl ProcessControl for FakeControl {
        fn request_stop(&self) -> Result<bool, String> {
            Ok(self.graceful_available)
        }

        fn terminate(&self) -> Result<(), String> {
            let mut state = self.shared.state.lock().unwrap();
            state.terminated = true;
            if !state.exited {
                state.exited = true;
                state.exit_code = 1;
                self.shared.condvar.notify_all();
            }
            Ok(())
        }
    }

    struct FakeWait {
        shared: Arc<FakeShared>,
    }

    impl ProcessWait for FakeWait {
        fn wait(self: Box<Self>) -> Result<i32, String> {
            let mut state = self.shared.state.lock().unwrap();
            while !state.exited {
                state = self.shared.condvar.wait(state).unwrap();
            }
            Ok(state.exit_code)
        }
    }

    struct FakeBackend {
        shared: Arc<FakeShared>,
        stdout: String,
        stderr: String,
        immediate_exit: Option<i32>,
        graceful: bool,
    }

    impl ProcessBackend for FakeBackend {
        fn spawn(&self, _spec: &ProcessSpec) -> Result<SpawnedProcess, String> {
            {
                let mut state = self.shared.state.lock().unwrap();
                state.started += 1;
                if let Some(code) = self.immediate_exit {
                    state.exited = true;
                    state.exit_code = code;
                }
            }
            Ok(SpawnedProcess {
                pid: 4242,
                stdout: Some(Box::new(std::io::Cursor::new(
                    self.stdout.clone().into_bytes(),
                ))),
                stderr: Some(Box::new(std::io::Cursor::new(
                    self.stderr.clone().into_bytes(),
                ))),
                control: Arc::new(FakeControl {
                    shared: self.shared.clone(),
                    graceful_available: self.graceful,
                }),
                wait: Box::new(FakeWait {
                    shared: self.shared.clone(),
                }),
            })
        }
    }

    fn project_and_task(persistent: bool) -> (DevProject, DevTask) {
        let task = DevTask {
            id: "task-1".into(),
            name: "开发服务".into(),
            persistent,
            target: DevTarget::Windows {
                working_dir: "D:\\Projects\\demo".into(),
                shell: WindowsShell::Powershell,
                program: "node".into(),
                args: vec!["server.js".into()],
            },
            node_version: NodeVersionPolicy::Auto,
            package_manager: PackageManagerPolicy::Auto,
        };
        let draft = DevProjectDraft {
            name: "示例项目".into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: NodeVersionPolicy::Auto,
            default_task_id: task.id.clone(),
            tasks: vec![task.clone()],
        };
        let (_, project) =
            crate::dev::apply_create(&crate::dev::DevConfig::default(), draft).unwrap();
        (project, task)
    }

    struct FakePreparer;

    impl LaunchPreparer for FakePreparer {
        fn prepare(&self, _project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String> {
            match &task.target {
                DevTarget::Windows {
                    working_dir,
                    shell,
                    program,
                    args,
                } => Ok(PreparedLaunch {
                    kind: PreparedLaunchKind::Windows(ProcessSpec {
                        program: program.clone(),
                        args: args.clone(),
                        working_dir: working_dir.clone(),
                        shell: *shell,
                        path_prepend: Vec::new(),
                    }),
                    summary: "测试工具链预检".into(),
                }),
                DevTarget::Wsl { .. } => Err("测试未配置 WSL 预检".into()),
            }
        }
    }

    fn runtime(backend: FakeBackend) -> DevRuntime {
        DevRuntime::with_preparer(EventHub::new(), Arc::new(backend), Arc::new(FakePreparer))
    }

    async fn wait_phase(runtime: &DevRuntime, project_id: &str, task_id: &str, phase: DevRunPhase) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot =
                runtime.list().await.into_iter().find(|snapshot| {
                    snapshot.project_id == project_id && snapshot.task_id == task_id
                });
            if snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.phase == phase)
            {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {phase:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn starts_captures_logs_stops_and_restarts_persistent_task() {
        let shared = Arc::new(FakeShared {
            state: Mutex::new(FakeState {
                exited: false,
                exit_code: 0,
                started: 0,
                terminated: false,
            }),
            condvar: Condvar::new(),
        });
        let rt = runtime(FakeBackend {
            shared: shared.clone(),
            stdout: "ready line\n".into(),
            stderr: "error line\n".into(),
            immediate_exit: None,
            graceful: false,
        });
        let (project, task) = project_and_task(true);
        let started = rt.start(&project, &task).await.unwrap();
        assert_eq!(started.phase, DevRunPhase::Running);
        assert_eq!(started.pid, Some(4242));

        let stopped = rt.stop(&project.id, &task.id).await.unwrap();
        assert_eq!(stopped.phase, DevRunPhase::Stopped);
        assert_eq!(shared.state.lock().unwrap().started, 1);
        assert!(shared.state.lock().unwrap().terminated);

        let logs = rt.logs(&project.id, &task.id);
        assert!(logs.lines.iter().any(|line| line.text == "ready line"));
        assert!(logs.lines.iter().any(|line| line.text == "error line"));
        assert!(logs
            .lines
            .iter()
            .any(|line| line.text.starts_with("已停止")));

        let restarted = rt.restart(&project, &task).await.unwrap();
        assert_eq!(restarted.phase, DevRunPhase::Running);
        assert!(restarted.run_id > started.run_id);
        rt.stop_all().await.unwrap();
    }

    #[tokio::test]
    async fn one_off_exit_success_and_failure_are_classified() {
        let ok_shared = Arc::new(FakeShared {
            state: Mutex::new(FakeState {
                exited: false,
                exit_code: 0,
                started: 0,
                terminated: false,
            }),
            condvar: Condvar::new(),
        });
        let rt = runtime(FakeBackend {
            shared: ok_shared.clone(),
            stdout: String::new(),
            stderr: String::new(),
            immediate_exit: Some(0),
            graceful: false,
        });
        let (project, task) = project_and_task(false);
        rt.start(&project, &task).await.unwrap();
        wait_phase(&rt, &project.id, &task.id, DevRunPhase::Completed).await;
        let snapshot = &rt.list().await[0];
        assert_eq!(snapshot.exit_code, Some(0));

        let fail_shared = Arc::new(FakeShared {
            state: Mutex::new(FakeState {
                exited: false,
                exit_code: 0,
                started: 0,
                terminated: false,
            }),
            condvar: Condvar::new(),
        });
        let rt = runtime(FakeBackend {
            shared: fail_shared,
            stdout: String::new(),
            stderr: "boom\n".into(),
            immediate_exit: Some(7),
            graceful: false,
        });
        rt.start(&project, &task).await.unwrap();
        wait_phase(&rt, &project.id, &task.id, DevRunPhase::Failed).await;
        let snapshot = &rt.list().await[0];
        assert_eq!(snapshot.exit_code, Some(7));
        assert!(snapshot.message.contains("退出码 7"));
    }

    #[tokio::test]
    async fn graceful_stop_waits_for_exit_before_forced_termination() {
        struct GracefulControl {
            shared: Arc<FakeShared>,
        }
        impl ProcessControl for GracefulControl {
            fn request_stop(&self) -> Result<bool, String> {
                std::thread::sleep(Duration::from_millis(80));
                let mut state = self.shared.state.lock().unwrap();
                state.exited = true;
                state.exit_code = 0;
                self.shared.condvar.notify_all();
                Ok(true)
            }
            fn terminate(&self) -> Result<(), String> {
                self.shared.state.lock().unwrap().terminated = true;
                Ok(())
            }
        }
        let shared = Arc::new(FakeShared {
            state: Mutex::new(FakeState {
                exited: false,
                exit_code: 0,
                started: 0,
                terminated: false,
            }),
            condvar: Condvar::new(),
        });
        let backend = FakeBackend {
            shared: shared.clone(),
            stdout: String::new(),
            stderr: String::new(),
            immediate_exit: None,
            graceful: true,
        };
        let events = EventHub::new();
        let rt = DevRuntime::with_preparer(events, Arc::new(backend), Arc::new(FakePreparer));
        let (project, task) = project_and_task(true);
        rt.start(&project, &task).await.unwrap();
        // Replace control with the graceful implementation using the same shared state.
        {
            let mut tasks = rt.inner.tasks.lock().await;
            tasks
                .get_mut(&DevTaskKey::new(&project.id, &task.id))
                .unwrap()
                .control = Some(Arc::new(GracefulControl {
                shared: shared.clone(),
            }));
        }
        let stopped = rt.stop(&project.id, &task.id).await.unwrap();
        assert_eq!(stopped.phase, DevRunPhase::Stopped);
        assert!(!shared.state.lock().unwrap().terminated);
    }

    #[tokio::test]
    async fn duplicate_start_is_rejected_and_stop_all_stops_owned_tasks() {
        let shared = Arc::new(FakeShared {
            state: Mutex::new(FakeState {
                exited: false,
                exit_code: 0,
                started: 0,
                terminated: false,
            }),
            condvar: Condvar::new(),
        });
        let rt = runtime(FakeBackend {
            shared: shared.clone(),
            stdout: String::new(),
            stderr: String::new(),
            immediate_exit: None,
            graceful: false,
        });
        let (project, task) = project_and_task(true);
        rt.start(&project, &task).await.unwrap();
        assert!(rt.start(&project, &task).await.is_err());
        assert_eq!(shared.state.lock().unwrap().started, 1);

        rt.stop_all().await.unwrap();
        let snapshots = rt.list().await;
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0].phase, DevRunPhase::Stopped);
        let idle = rt.stop("missing-project", "missing-task").await.unwrap();
        assert_eq!(idle.phase, DevRunPhase::Stopped);
    }

    #[test]
    fn terminal_output_is_stripped_of_ansi_sequences_and_control_chars() {
        assert_eq!(
            sanitize_terminal_text(b"\x1b[31mred\x1b[0m\tplain\x07\x1b]0;title\x07"),
            "red    plain"
        );
        assert_eq!(
            sanitize_terminal_text("中文\x1b[1m输出".as_bytes()),
            "中文输出"
        );
    }
}
