use crate::dev::{DevProject, DevTarget, DevTask, WslShell};
use crate::dev_runtime::{
    ProcessControl, ProcessOutput, ProcessWait, SpawnedProcess, WslProcessSpec,
};
use backswitch_dev_protocol::{
    write_message, ClientMessage, LogRecord, LogStream, MessageReader, ProcessInfo, ResolveRequest,
    ResponseData, ServerMessage, SpawnRequest, PROTOCOL_VERSION,
};
use base64::Engine as _;
use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const BRIDGE_IDLE_SECONDS: u64 = 900;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[cfg(test)]
static TEST_RECONNECT_PAUSE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone)]
pub enum DaemonSpawnError {
    Unavailable(String),
    Failed(String),
}

#[derive(Debug, Clone)]
struct RequestError {
    transport: bool,
    message: String,
}

struct HelperBlob {
    bytes: &'static [u8],
    build_id: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/dev_helper_blob.rs"));

#[derive(Clone)]
struct HelperPayload {
    bytes: Vec<u8>,
    build_id: String,
}

#[derive(Debug, Clone)]
struct RemotePaths {
    helper_path: String,
    socket_path: String,
    log_root: String,
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn helper_payload() -> Result<HelperPayload, String> {
    static PAYLOAD: OnceLock<Result<HelperPayload, String>> = OnceLock::new();
    PAYLOAD
        .get_or_init(|| {
            if let Some(path) = std::env::var_os("BACKSWITCH_DEV_HELPER_PATH") {
                let bytes = fs::read(&path)
                    .map_err(|error| format!("无法读取 BACKSWITCH_DEV_HELPER_PATH：{error}"))?;
                if bytes.is_empty() {
                    return Err("BACKSWITCH_DEV_HELPER_PATH 指向的文件为空".into());
                }
                let build_id = format!("{}-{:016x}", env!("CARGO_PKG_VERSION"), fnv1a64(&bytes));
                return Ok(HelperPayload { bytes, build_id });
            }
            if let Some(blob) = EMBEDDED_HELPER.as_ref() {
                if blob.bytes.is_empty() {
                    return Err("内置的 WSL dev-helper 为空".into());
                }
                return Ok(HelperPayload {
                    bytes: blob.bytes.to_vec(),
                    build_id: blob.build_id.to_string(),
                });
            }
            Err(
                "未内置 WSL dev-helper；请在 Windows 构建前生成 binaries/backswitch-dev-helper-x86_64-unknown-linux-gnu"
                    .into(),
            )
        })
        .clone()
}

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

fn decode_wsl_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes.chunks_exact(2).any(|pair| pair[1] == 0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn snippet(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

const REMOTE_CHECK_SCRIPT: &str = r##"set -eu
id=$1
override=$2
if [ "$override" != "-" ] && [ -n "$override" ]; then
  install_dir="$override/install/$id"
  socket_dir="$override/run"
  log_root="$override/logs"
else
  data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
  install_dir="$data_home/backswitch/dev-helper/$id"
  if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    socket_dir="$XDG_RUNTIME_DIR/backswitch/dev-helper"
  else
    socket_dir="${XDG_CACHE_HOME:-$HOME/.cache}/backswitch/dev-helper"
  fi
  log_root="${XDG_STATE_HOME:-$HOME/.local/state}/backswitch/dev-helper/logs"
fi
helper="$install_dir/backswitch-dev-helper"
socket_path="$socket_dir/$id.sock"
ok=0
if [ -x "$helper" ] && [ "$(cat "$install_dir/current" 2>/dev/null || true)" = "$id" ]; then
  ok=1
fi
enc() { printf '%s' "$1" | base64 | tr -d '\n\r'; }
printf 'ok=%s\nhelper=%s\nsocket=%s\nlogs=%s\n' "$ok" "$(enc "$helper")" "$(enc "$socket_path")" "$(enc "$log_root")"
"##;

const REMOTE_DEPLOY_SCRIPT: &str = r##"set -eu
umask 077
id=$1
override=$2
if [ "$override" != "-" ] && [ -n "$override" ]; then
  install_dir="$override/install/$id"
  socket_dir="$override/run"
  log_root="$override/logs"
else
  data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
  install_dir="$data_home/backswitch/dev-helper/$id"
  if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    socket_dir="$XDG_RUNTIME_DIR/backswitch/dev-helper"
  else
    socket_dir="${XDG_CACHE_HOME:-$HOME/.cache}/backswitch/dev-helper"
  fi
  log_root="${XDG_STATE_HOME:-$HOME/.local/state}/backswitch/dev-helper/logs"
fi
helper="$install_dir/backswitch-dev-helper"
socket_path="$socket_dir/$id.sock"
mkdir -p -- "$install_dir" "$socket_dir" "$log_root"
chmod 700 "$install_dir" "$socket_dir" "$log_root" 2>/dev/null || true
tmp="$install_dir/.helper.tmp.$$"
cat > "$tmp"
chmod 700 "$tmp"
mv -f -- "$tmp" "$helper"
marker="$install_dir/current.tmp.$$"
printf '%s\n' "$id" > "$marker"
mv -f -- "$marker" "$install_dir/current"
enc() { printf '%s' "$1" | base64 | tr -d '\n\r'; }
printf 'ok=1\nhelper=%s\nsocket=%s\nlogs=%s\n' "$(enc "$helper")" "$(enc "$socket_path")" "$(enc "$log_root")"
"##;

fn run_setup_script_impl(
    distro: &str,
    script: &str,
    tag: &str,
    arguments: &[&str],
    stdin_bytes: Option<&[u8]>,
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
    command
        .current_dir(windows_system_directory())
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "未找到 wsl.exe".to_string()
        } else {
            format!("无法启动 wsl.exe：{error}")
        }
    })?;
    let mut write_error = None;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(error) = stdin.write_all(bytes) {
                write_error = Some(format!("向 WSL 写入数据失败：{error}"));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 wsl.exe 失败：{error}"))?;
    if let Some(error) = write_error {
        return Err(error);
    }
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        decode_wsl_text(&output.stderr),
    ))
}

fn parse_remote_output(stdout: &str) -> Result<(bool, RemotePaths), String> {
    let mut values = HashMap::new();
    for line in stdout.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((key, value)) = line.split_once('=') {
            values.insert(key.to_string(), value.trim().to_string());
        }
    }
    let decode = |key: &str| -> Result<String, String> {
        let encoded = values
            .get(key)
            .ok_or_else(|| format!("WSL 部署脚本未返回 {key}"))?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.trim())
            .map_err(|_| format!("WSL 部署脚本返回的 {key} 不是有效 base64"))?;
        String::from_utf8(bytes).map_err(|_| format!("WSL 部署脚本返回的 {key} 不是 UTF-8"))
    };
    Ok((
        values.get("ok").map(String::as_str) == Some("1"),
        RemotePaths {
            helper_path: decode("helper")?,
            socket_path: decode("socket")?,
            log_root: decode("logs")?,
        },
    ))
}

fn setup_remote_paths(distro: &str, payload: &HelperPayload) -> Result<RemotePaths, String> {
    let state_override = std::env::var("BACKSWITCH_DEV_HELPER_STATE_ROOT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "-".to_string());
    let args = [payload.build_id.as_str(), state_override.as_str()];
    let (code, stdout, stderr) = run_setup_script_impl(
        distro,
        REMOTE_CHECK_SCRIPT,
        "backswitch-helper-check",
        &args,
        None,
    )?;
    if code != 0 {
        let detail = snippet(&stderr, 500);
        return Err(format!(
            "WSL 发行版「{distro}」helper 预检失败（退出码 {code}）{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    let (up_to_date, paths) = parse_remote_output(&stdout)?;
    if up_to_date {
        return Ok(paths);
    }
    let (code, stdout, stderr) = run_setup_script_impl(
        distro,
        REMOTE_DEPLOY_SCRIPT,
        "backswitch-helper-deploy",
        &args,
        Some(&payload.bytes),
    )?;
    if code != 0 {
        let detail = snippet(&stderr, 500);
        return Err(format!(
            "向 WSL 发行版「{distro}」部署 helper 失败（退出码 {code}）{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    let (_ok, paths) = parse_remote_output(&stdout)?;
    Ok(paths)
}

pub(crate) fn run_helper_cli(
    distro: &str,
    args: &[&str],
    stdin_bytes: Option<&[u8]>,
) -> Result<String, String> {
    let payload = helper_payload()?;
    let paths = setup_remote_paths(distro, &payload)?;
    let mut command = Command::new(wsl_executable());
    command
        .arg("-d")
        .arg(distro)
        .arg("--exec")
        .arg(&paths.helper_path);
    for argument in args {
        command.arg(argument);
    }
    command
        .current_dir(windows_system_directory())
        .stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "未找到 wsl.exe".to_string()
        } else {
            format!("无法启动 WSL helper：{error}")
        }
    })?;
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(error) = stdin.write_all(bytes) {
                let _ = child.kill();
                return Err(format!("向 WSL helper 写入扫描缓存失败：{error}"));
            }
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|error| format!("等待 WSL helper 失败：{error}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = decode_wsl_text(&output.stderr);
        let detail = if stderr.trim().is_empty() {
            snippet(&stdout, 600)
        } else {
            snippet(&stderr, 600)
        };
        return Err(format!(
            "WSL 发行版「{distro}」helper 执行失败（退出码 {}）{}",
            output.status.code().unwrap_or(-1),
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(crate) fn run_helper_scan_root(
    distro: &str,
    root: &str,
    max_depth: u8,
    max_entries: usize,
    max_candidates: usize,
    previous_json: Option<&[u8]>,
) -> Result<String, String> {
    let depth = max_depth.to_string();
    let entries = max_entries.to_string();
    let candidates = max_candidates.to_string();
    let mut args = vec![
        "scan-root",
        "--root",
        root,
        "--depth",
        depth.as_str(),
        "--max-entries",
        entries.as_str(),
        "--max-candidates",
        candidates.as_str(),
        "--windows-paths",
        "0",
    ];
    if previous_json.is_some() {
        args.push("--previous-stdin");
    }
    run_helper_cli(distro, &args, previous_json)
}

pub(crate) fn run_helper_scan_env(distro: &str) -> Result<String, String> {
    run_helper_cli(distro, &["scan-env"], None)
}

pub(crate) fn run_helper_port_list(distro: &str) -> Result<String, String> {
    run_helper_cli(distro, &["port-list"], None)
}

pub(crate) fn list_wsl_distros() -> Result<Vec<String>, String> {
    let mut command = Command::new(wsl_executable());
    command
        .arg("--list")
        .arg("--quiet")
        .current_dir(windows_system_directory())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "未找到 wsl.exe".to_string()
        } else {
            format!("无法执行 wsl.exe：{error}")
        }
    })?;
    if !output.status.success() {
        let stderr = decode_wsl_text(&output.stderr);
        let detail = snippet(&stderr, 400);
        return Err(format!(
            "无法枚举 WSL 发行版（退出码 {}）{}",
            output.status.code().unwrap_or(-1),
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    let text = decode_wsl_text(&output.stdout);
    let mut distros = Vec::new();
    for line in text.lines() {
        let name = line.trim_matches(|ch: char| ch == '\0' || ch == '\r' || ch == ' ');
        if name.is_empty() {
            continue;
        }
        if !distros.iter().any(|existing: &String| existing == name) {
            distros.push(name.to_string());
        }
    }
    Ok(distros)
}

type TaskKey = (String, String);

struct Subscription {
    run_id: Option<u64>,
    attaching: bool,
    last_seq: u64,
    pending_records: Vec<LogRecord>,
    pending_exit: Option<Result<i32, String>>,
    exit_delivered: bool,
    stdout_tx: mpsc::Sender<Vec<u8>>,
    stderr_tx: mpsc::Sender<Vec<u8>>,
    exit_tx: mpsc::SyncSender<Result<i32, String>>,
}

struct ConnectionState {
    writer: Option<BufWriter<ChildStdin>>,
    generation: u64,
}

struct DaemonClient {
    distro: String,
    paths: RemotePaths,
    connect_lock: Mutex<()>,
    state: Mutex<ConnectionState>,
    connected: AtomicBool,
    next_generation: AtomicU64,
    next_request: AtomicU64,
    pending: Mutex<HashMap<u64, mpsc::SyncSender<Result<ResponseData, RequestError>>>>,
    subscriptions: Mutex<HashMap<TaskKey, Arc<Mutex<Subscription>>>>,
    reconnecting: AtomicBool,
    stderr_tail: Arc<Mutex<String>>,
}

impl DaemonClient {
    fn new(distro: String, paths: RemotePaths) -> Self {
        Self {
            distro,
            paths,
            connect_lock: Mutex::new(()),
            state: Mutex::new(ConnectionState {
                writer: None,
                generation: 0,
            }),
            connected: AtomicBool::new(false),
            next_generation: AtomicU64::new(1),
            next_request: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            subscriptions: Mutex::new(HashMap::new()),
            reconnecting: AtomicBool::new(false),
            stderr_tail: Arc::new(Mutex::new(String::new())),
        }
    }

    fn stderr_suffix(&self) -> String {
        let guard = self
            .stderr_tail
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if guard.trim().is_empty() {
            String::new()
        } else {
            format!("：{}", snippet(&guard, 500))
        }
    }

    fn ensure_connected(self: &Arc<Self>) -> Result<(), String> {
        let _guard = self
            .connect_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if self.connected.load(Ordering::Acquire) {
            if self
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .writer
                .is_some()
            {
                return Ok(());
            }
        }
        let mut command = Command::new(wsl_executable());
        command
            .arg("-d")
            .arg(&self.distro)
            .arg("--exec")
            .arg(&self.paths.helper_path)
            .arg("bridge")
            .arg("--socket")
            .arg(&self.paths.socket_path)
            .arg("--log-root")
            .arg(&self.paths.log_root)
            .arg("--idle-seconds")
            .arg(BRIDGE_IDLE_SECONDS.to_string())
            .current_dir(windows_system_directory())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = command
            .spawn()
            .map_err(|error| format!("无法启动 WSL daemon bridge（wsl.exe）：{error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法获取 bridge 标准输入".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法获取 bridge 标准输出".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "无法获取 bridge 标准错误".to_string())?;
        let stderr_tail = self.stderr_tail.clone();
        {
            let mut guard = stderr_tail
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.clear();
        }
        thread::spawn(move || {
            let mut stderr = stderr;
            let mut chunk = [0u8; 4096];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(count) => {
                        let mut guard = stderr_tail
                            .lock()
                            .unwrap_or_else(|error| error.into_inner());
                        guard.push_str(&String::from_utf8_lossy(&chunk[..count]));
                        if guard.len() > 4096 {
                            let cut = guard.len() - 4096;
                            guard.drain(..cut);
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let mut reader = MessageReader::new(BufReader::new(stdout));
        let hello = match reader.read_message::<ServerMessage>() {
            Ok(Some(message)) => message,
            Ok(None) => {
                let detail = self.stderr_suffix();
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("WSL daemon bridge 在握手前退出{detail}"));
            }
            Err(error) => {
                let detail = self.stderr_suffix();
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("读取 WSL daemon 握手失败：{error}{detail}"));
            }
        };
        let protocol = match hello {
            ServerMessage::Hello { protocol, .. } => protocol,
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("WSL daemon 返回了意外的握手消息：{other:?}"));
            }
        };
        if protocol != PROTOCOL_VERSION {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "WSL daemon 协议版本不匹配（daemon {protocol}，客户端 {PROTOCOL_VERSION}）"
            ));
        }
        let mut writer = BufWriter::new(stdin);
        write_message(
            &mut writer,
            &ClientMessage::Hello {
                protocol: PROTOCOL_VERSION,
                client_version: env!("CARGO_PKG_VERSION").into(),
            },
        )
        .map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            format!("发送 daemon Hello 失败：{error}")
        })?;
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.writer = Some(writer);
            state.generation = generation;
        }
        self.connected.store(true, Ordering::Release);
        let client = self.clone();
        thread::spawn(move || reader_loop(client, reader, generation));
        Ok(())
    }

    fn request(
        self: &Arc<Self>,
        build: impl FnOnce(u64) -> ClientMessage,
        timeout: Duration,
    ) -> Result<ResponseData, RequestError> {
        self.ensure_connected().map_err(|message| RequestError {
            transport: true,
            message,
        })?;
        let request_id = self.next_request.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::sync_channel(1);
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(request_id, sender);
        let message = build(request_id);
        let write_result = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match state.writer.as_mut() {
                Some(writer) => write_message(writer, &message).map_err(|error| RequestError {
                    transport: true,
                    message: format!("写入 WSL daemon 失败：{error}"),
                }),
                None => Err(RequestError {
                    transport: true,
                    message: "WSL daemon 连接不可用".into(),
                }),
            }
        };
        if let Err(error) = write_result {
            self.pending
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&request_id);
            return Err(error);
        }
        match receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                Err(RequestError {
                    transport: true,
                    message: "等待 WSL daemon 响应超时".into(),
                })
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RequestError {
                transport: true,
                message: "WSL daemon 连接已关闭".into(),
            }),
        }
    }

    fn handle_message(self: &Arc<Self>, message: ServerMessage) {
        match message {
            ServerMessage::Hello { .. } => {}
            ServerMessage::Response {
                request_id,
                data,
                error,
            } => {
                let sender = self
                    .pending
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .remove(&request_id);
                if let Some(sender) = sender {
                    let result = match (data, error) {
                        (_, Some(error)) => Err(RequestError {
                            transport: false,
                            message: error,
                        }),
                        (Some(data), None) => Ok(data),
                        (None, None) => Err(RequestError {
                            transport: false,
                            message: "WSL daemon 返回了空响应".into(),
                        }),
                    };
                    let _ = sender.try_send(result);
                }
            }
            ServerMessage::Log { record } => {
                let key = (record.project_id.clone(), record.task_id.clone());
                let subscription = self
                    .subscriptions
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .get(&key)
                    .cloned();
                if let Some(subscription) = subscription {
                    let mut sub = subscription
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    match sub.run_id {
                        None => sub.pending_records.push(record),
                        Some(run_id) if run_id == record.run_id => {
                            if sub.attaching {
                                sub.pending_records.push(record);
                            } else if record.seq > sub.last_seq {
                                deliver_record_locked(&mut sub, &record);
                            }
                        }
                        Some(_) => {}
                    }
                }
            }
            ServerMessage::Process { info } => {
                let key = (info.project_id.clone(), info.task_id.clone());
                let subscription = self
                    .subscriptions
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .get(&key)
                    .cloned();
                if let Some(subscription) = subscription {
                    let mut sub = subscription
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    if sub.run_id != Some(info.run_id) || sub.exit_delivered || info.is_active() {
                        return;
                    }
                    let result = exit_result_from_info(&info);
                    if sub.attaching {
                        sub.pending_exit = Some(result);
                    } else {
                        deliver_exit_locked(&mut sub, result);
                    }
                }
            }
        }
    }

    fn on_disconnected(self: &Arc<Self>, generation: u64) {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.generation != generation {
                return;
            }
            state.writer = None;
            self.connected.store(false, Ordering::Release);
        }
        let pending: Vec<_> = self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drain()
            .map(|(_, sender)| sender)
            .collect();
        for sender in pending {
            let _ = sender.try_send(Err(RequestError {
                transport: true,
                message: "WSL daemon 连接已断开".into(),
            }));
        }
        let has_subscriptions = !self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_empty();
        if has_subscriptions {
            self.start_reconnect();
        }
    }

    fn start_reconnect(self: &Arc<Self>) {
        if self
            .reconnecting
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let client = self.clone();
        thread::spawn(move || {
            let mut attempts = 0usize;
            loop {
                if client
                    .subscriptions
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .is_empty()
                {
                    break;
                }
                #[cfg(test)]
                while TEST_RECONNECT_PAUSE.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(20));
                }
                attempts += 1;
                if attempts > 80 {
                    client.fail_all_subscriptions("WSL daemon 重连超时");
                    break;
                }
                thread::sleep(Duration::from_millis(if attempts == 1 { 100 } else { 250 }));
                match client.reconnect_once() {
                    Ok(()) => break,
                    Err(error) => {
                        if !error.transport {
                            client.fail_all_subscriptions(&format!(
                                "WSL daemon 日志补齐失败：{}",
                                error.message
                            ));
                            break;
                        }
                    }
                }
            }
            client.reconnecting.store(false, Ordering::Release);
            let should_retry = !client
                .subscriptions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .is_empty()
                && !client.connected.load(Ordering::Acquire);
            if should_retry {
                client.start_reconnect();
            }
        });
    }

    fn reconnect_once(self: &Arc<Self>) -> Result<(), RequestError> {
        let entries: Vec<(TaskKey, Arc<Mutex<Subscription>>)> = self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .iter()
            .map(|(key, subscription)| (key.clone(), subscription.clone()))
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        for (_, subscription) in &entries {
            let mut sub = subscription
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if sub.run_id.is_some() && !sub.exit_delivered {
                sub.attaching = true;
            }
        }
        self.ensure_connected().map_err(|message| RequestError {
            transport: true,
            message,
        })?;
        for (key, subscription) in entries {
            let (run_id, last_seq) = {
                let sub = subscription
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                (sub.run_id, sub.last_seq)
            };
            let Some(_run_id) = run_id else {
                continue;
            };
            attach_subscription(self, &key, &subscription, last_seq)?;
        }
        Ok(())
    }

    fn fail_all_subscriptions(self: &Arc<Self>, message: &str) {
        let entries: Vec<_> = self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drain()
            .map(|(_, subscription)| subscription)
            .collect();
        for subscription in entries {
            let mut sub = subscription
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            sub.attaching = false;
            deliver_exit_locked(&mut sub, Err(message.to_string()));
        }
    }

    fn remove_subscription(&self, key: &TaskKey, run_id: u64) {
        let mut subscriptions = self
            .subscriptions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let matches = subscriptions
            .get(key)
            .map(|subscription| {
                subscription
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .run_id
                    == Some(run_id)
            })
            .unwrap_or(false);
        if matches {
            subscriptions.remove(key);
        }
    }
}

fn client_registry() -> &'static Mutex<HashMap<String, Arc<DaemonClient>>> {
    static CLIENTS: OnceLock<Mutex<HashMap<String, Arc<DaemonClient>>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn get_client(distro: &str) -> Result<Arc<DaemonClient>, String> {
    let mut clients = client_registry()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(client) = clients.get(distro) {
        return Ok(client.clone());
    }
    let payload = helper_payload()?;
    let paths = setup_remote_paths(distro, &payload)?;
    let client = Arc::new(DaemonClient::new(distro.to_string(), paths));
    clients.insert(distro.to_string(), client.clone());
    Ok(client)
}

fn deliver_record_locked(subscription: &mut Subscription, record: &LogRecord) {
    if record.seq <= subscription.last_seq {
        return;
    }
    let mut data = record.text.as_bytes().to_vec();
    data.push(b'\n');
    let sender = if record.stream == LogStream::Stdout {
        &subscription.stdout_tx
    } else {
        &subscription.stderr_tx
    };
    let _ = sender.send(data);
    subscription.last_seq = record.seq;
}

fn deliver_exit_locked(subscription: &mut Subscription, result: Result<i32, String>) {
    if subscription.exit_delivered {
        return;
    }
    subscription.exit_delivered = true;
    let _ = subscription.exit_tx.try_send(result);
}

fn exit_result_from_info(info: &ProcessInfo) -> Result<i32, String> {
    match info.exit_code {
        Some(code) => Ok(code),
        None => Err(if info.message.trim().is_empty() {
            "WSL 任务异常结束".into()
        } else {
            info.message.clone()
        }),
    }
}

fn attach_subscription(
    client: &Arc<DaemonClient>,
    key: &TaskKey,
    subscription: &Arc<Mutex<Subscription>>,
    after_seq: u64,
) -> Result<(), RequestError> {
    let run_id = {
        let sub = subscription
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        sub.run_id
    };
    let Some(run_id) = run_id else {
        return Ok(());
    };
    let mut cursor = after_seq;
    let mut records = Vec::new();
    let mut terminal_info: Option<ProcessInfo> = None;
    loop {
        let project_id = key.0.clone();
        let task_id = key.1.clone();
        let data = client.request(
            move |request_id| ClientMessage::AttachLogs {
                request_id,
                project_id,
                task_id,
                run_id: Some(run_id),
                after_seq: cursor,
                limit: None,
            },
            REQUEST_TIMEOUT,
        )?;
        match data {
            ResponseData::Logs {
                info,
                records: batch,
                next_seq,
                has_more,
            } => {
                if let Some(info) = info {
                    terminal_info = Some(info);
                }
                records.extend(batch);
                if !has_more || next_seq <= cursor || records.len() > 100_000 {
                    break;
                }
                cursor = next_seq;
            }
            other => {
                return Err(RequestError {
                    transport: false,
                    message: format!("daemon 日志补齐返回意外响应：{other:?}"),
                })
            }
        }
    }
    let mut sub = subscription
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if sub.run_id != Some(run_id) {
        return Ok(());
    }
    let mut combined = std::mem::take(&mut sub.pending_records);
    combined.extend(records);
    combined.retain(|record| record.run_id == run_id && record.seq > sub.last_seq);
    combined.sort_by_key(|record| record.seq);
    combined.dedup_by_key(|record| record.seq);
    for record in &combined {
        deliver_record_locked(&mut sub, record);
    }
    let terminal = match terminal_info {
        Some(info) => {
            if info.is_active() {
                None
            } else {
                Some(exit_result_from_info(&info))
            }
        }
        None => Some(Err(
            "WSL daemon 中找不到该任务的运行记录（daemon 可能已重启）".into(),
        )),
    };
    if let Some(result) = terminal {
        if !sub.exit_delivered && sub.pending_exit.is_none() {
            sub.pending_exit = Some(result);
        }
    }
    if let Some(result) = sub.pending_exit.take() {
        deliver_exit_locked(&mut sub, result);
    }
    sub.attaching = false;
    Ok(())
}

fn reader_loop(
    client: Arc<DaemonClient>,
    mut reader: MessageReader<BufReader<ChildStdout>>,
    generation: u64,
) {
    loop {
        match reader.read_message::<ServerMessage>() {
            Ok(Some(message)) => client.handle_message(message),
            Ok(None) => break,
            Err(_) => break,
        }
    }
    client.on_disconnected(generation);
}

struct ChannelReader {
    receiver: mpsc::Receiver<Vec<u8>>,
    buffer: Vec<u8>,
    offset: usize,
}

impl ChannelReader {
    fn new(receiver: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            receiver,
            buffer: Vec::new(),
            offset: 0,
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        loop {
            if self.offset < self.buffer.len() {
                let available = &self.buffer[self.offset..];
                let count = available.len().min(output.len());
                output[..count].copy_from_slice(&available[..count]);
                self.offset += count;
                return Ok(count);
            }
            match self.receiver.recv() {
                Ok(data) => {
                    self.buffer = data;
                    self.offset = 0;
                    if self.buffer.is_empty() {
                        continue;
                    }
                }
                Err(_) => return Ok(0),
            }
        }
    }
}

struct DaemonProcessControl {
    client: Arc<DaemonClient>,
    key: TaskKey,
    run_id: u64,
}

impl ProcessControl for DaemonProcessControl {
    fn request_stop(&self) -> Result<bool, String> {
        let project_id = self.key.0.clone();
        let task_id = self.key.1.clone();
        let run_id = Some(self.run_id);
        match self.client.request(
            move |request_id| ClientMessage::Stop {
                request_id,
                project_id,
                task_id,
                run_id,
                force: false,
            },
            REQUEST_TIMEOUT,
        ) {
            Ok(ResponseData::Stopped { info }) => Ok(info.is_active()),
            Ok(other) => Err(format!("daemon 停止请求返回意外响应：{other:?}")),
            Err(error) if !error.transport => Ok(false),
            Err(error) => Err(error.message),
        }
    }

    fn terminate(&self) -> Result<(), String> {
        let project_id = self.key.0.clone();
        let task_id = self.key.1.clone();
        let run_id = Some(self.run_id);
        match self.client.request(
            move |request_id| ClientMessage::Stop {
                request_id,
                project_id,
                task_id,
                run_id,
                force: true,
            },
            REQUEST_TIMEOUT,
        ) {
            Ok(ResponseData::Stopped { .. }) => Ok(()),
            Ok(other) => Err(format!("daemon 强制终止返回意外响应：{other:?}")),
            Err(error) if !error.transport => Ok(()),
            Err(error) => Err(error.message),
        }
    }
}

struct DaemonProcessWait {
    client: Arc<DaemonClient>,
    key: TaskKey,
    run_id: u64,
    exit_receiver: mpsc::Receiver<Result<i32, String>>,
}

impl ProcessWait for DaemonProcessWait {
    fn wait(self: Box<Self>) -> Result<i32, String> {
        let result = match self.exit_receiver.recv() {
            Ok(result) => result,
            Err(_) => Err("WSL daemon 退出事件通道已关闭".into()),
        };
        self.client.remove_subscription(&self.key, self.run_id);
        result
    }
}

pub(crate) fn resolve_wsl(
    project: &DevProject,
    task: &DevTask,
) -> Result<(WslProcessSpec, String), DaemonSpawnError> {
    let DevTarget::Wsl {
        distro,
        working_dir,
        shell,
        nvm_dir,
        program,
        args,
    } = &task.target
    else {
        return Err(DaemonSpawnError::Failed("内部错误：不是 WSL 任务".into()));
    };
    let distro = distro.trim().to_string();
    let client = get_client(&distro).map_err(DaemonSpawnError::Unavailable)?;
    client
        .ensure_connected()
        .map_err(DaemonSpawnError::Unavailable)?;
    let shell_name = match shell {
        WslShell::Bash => "bash",
        WslShell::Zsh => "zsh",
        WslShell::Sh => "sh",
    };
    let nvm_dir = nvm_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let request = ResolveRequest {
        distro: distro.clone(),
        project_id: project.id.clone(),
        task_id: task.id.clone(),
        working_dir: working_dir.trim().to_string(),
        shell: shell_name.to_string(),
        nvm_dir,
        program: program.clone(),
        args: args.clone(),
        project_node_version: project.node_version.clone(),
        task_node_version: task.node_version.clone(),
        package_manager: task.package_manager,
    };
    match client.request(
        move |request_id| ClientMessage::Resolve {
            request_id,
            request,
        },
        Duration::from_secs(15),
    ) {
        Ok(ResponseData::Resolved { task: resolved }) => {
            let resolved_shell = match resolved.shell.as_str() {
                "bash" => WslShell::Bash,
                "zsh" => WslShell::Zsh,
                "sh" => WslShell::Sh,
                _ => *shell,
            };
            Ok((
                WslProcessSpec {
                    project_id: resolved.project_id,
                    task_id: resolved.task_id,
                    distro,
                    working_dir: resolved.working_dir,
                    shell: resolved_shell,
                    node_bin_dir: resolved.node_bin_dir,
                    local_bin_dir: resolved.local_bin_dir,
                    program: resolved.program,
                    args: resolved.args,
                },
                resolved.summary,
            ))
        }
        Ok(other) => Err(DaemonSpawnError::Failed(format!(
            "WSL daemon 预检返回意外响应：{other:?}"
        ))),
        Err(error) if error.transport => Err(DaemonSpawnError::Unavailable(error.message)),
        Err(error) => Err(DaemonSpawnError::Failed(error.message)),
    }
}

pub fn spawn_wsl(spec: &WslProcessSpec) -> Result<SpawnedProcess, DaemonSpawnError> {
    let client = get_client(&spec.distro).map_err(DaemonSpawnError::Unavailable)?;
    client
        .ensure_connected()
        .map_err(DaemonSpawnError::Unavailable)?;
    let key = (spec.project_id.clone(), spec.task_id.clone());
    let (stdout_tx, stdout_rx) = mpsc::channel();
    let (stderr_tx, stderr_rx) = mpsc::channel();
    let (exit_tx, exit_rx) = mpsc::sync_channel(1);
    let subscription = Arc::new(Mutex::new(Subscription {
        run_id: None,
        attaching: true,
        last_seq: 0,
        pending_records: Vec::new(),
        pending_exit: None,
        exit_delivered: false,
        stdout_tx,
        stderr_tx,
        exit_tx,
    }));
    client
        .subscriptions
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key.clone(), subscription.clone());
    let shell = match spec.shell {
        WslShell::Bash => "bash",
        WslShell::Zsh => "zsh",
        WslShell::Sh => "sh",
    };
    let request = SpawnRequest {
        project_id: spec.project_id.clone(),
        task_id: spec.task_id.clone(),
        working_dir: spec.working_dir.clone(),
        shell: shell.to_string(),
        node_bin_dir: spec.node_bin_dir.clone(),
        local_bin_dir: spec.local_bin_dir.clone(),
        program: spec.program.clone(),
        args: spec.args.clone(),
        use_pty: true,
        cols: Some(120),
        rows: Some(30),
        env: Vec::new(),
    };
    let response = client.request(
        move |request_id| ClientMessage::Spawn {
            request_id,
            request,
        },
        Duration::from_secs(10),
    );
    match response {
        Ok(ResponseData::Spawned { info }) => {
            {
                let mut sub = subscription
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                sub.run_id = Some(info.run_id);
            }
            if let Err(error) = attach_subscription(&client, &key, &subscription, 0) {
                if error.transport {
                    client.start_reconnect();
                } else {
                    let mut sub = subscription
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    sub.attaching = false;
                    deliver_exit_locked(
                        &mut sub,
                        Err(format!("无法读取 daemon 日志：{}", error.message)),
                    );
                }
            }
            Ok(SpawnedProcess {
                pid: info.pid,
                stdout: Some(Box::new(ChannelReader::new(stdout_rx)) as ProcessOutput),
                stderr: Some(Box::new(ChannelReader::new(stderr_rx)) as ProcessOutput),
                control: Arc::new(DaemonProcessControl {
                    client: client.clone(),
                    key: key.clone(),
                    run_id: info.run_id,
                }),
                wait: Box::new(DaemonProcessWait {
                    client,
                    key,
                    run_id: info.run_id,
                    exit_receiver: exit_rx,
                }),
            })
        }
        Ok(other) => {
            client
                .subscriptions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&key);
            Err(DaemonSpawnError::Failed(format!(
                "WSL daemon 返回意外启动响应：{other:?}"
            )))
        }
        Err(error) => {
            client
                .subscriptions
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&key);
            Err(DaemonSpawnError::Failed(format!(
                "WSL daemon 启动请求失败：{}",
                error.message
            )))
        }
    }
}

#[cfg(test)]
pub(crate) fn set_reconnect_paused_for_test(paused: bool) {
    TEST_RECONNECT_PAUSE.store(paused, Ordering::Release);
}

#[cfg(test)]
pub(crate) fn drop_bridge_for_test(distro: &str) -> bool {
    let client = client_registry()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(distro)
        .cloned();
    let Some(client) = client else {
        return false;
    };
    let mut state = client
        .state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.writer = None;
    true
}

#[cfg(test)]
pub(crate) fn is_connected_for_test(distro: &str) -> Option<bool> {
    client_registry()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(distro)
        .map(|client| client.connected.load(Ordering::Acquire))
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn shutdown_all_for_test() {
    let clients: Vec<Arc<DaemonClient>> = {
        let mut map = client_registry()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        map.drain().map(|(_, client)| client).collect()
    };
    for client in clients {
        let _ = client.request(
            |request_id| ClientMessage::Shutdown { request_id },
            Duration::from_secs(2),
        );
        {
            let mut state = client
                .state
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            state.writer = None;
        }
        client.connected.store(false, Ordering::Release);
    }
    thread::sleep(Duration::from_millis(250));
}
