#![cfg(unix)]

use backswitch_dev_protocol::{
    write_message, ClientMessage, LogRecord, LogStream, MessageReader, ProcessInfo, ProcessState,
    ResolveRequest, ResolvedTask, ResponseData, ServerMessage, SpawnRequest, PROTOCOL_VERSION,
};
use backswitch_dev_toolchain::{NodeVersionPolicy, PackageManagerPolicy};
use std::collections::VecDeque;
use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("bsw-helper-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn helper_binary() -> &'static str {
    env!("CARGO_BIN_EXE_backswitch-dev-helper")
}

struct Client {
    writer: Box<dyn Write + Send>,
    rx: mpsc::Receiver<ServerMessage>,
    pending: VecDeque<ServerMessage>,
    logs: Vec<LogRecord>,
    processes: Vec<ProcessInfo>,
    next_request: u64,
    hello_protocol: u32,
}

impl Client {
    fn connect(socket: &Path) -> Result<Self, String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match UnixStream::connect(socket) {
                Ok(stream) => break stream,
                Err(error) if Instant::now() >= deadline => {
                    return Err(format!("无法连接 {}：{error}", socket.display()));
                }
                Err(_) => thread::sleep(Duration::from_millis(20)),
            }
        };
        let reader = stream
            .try_clone()
            .map_err(|error| format!("无法复制 socket：{error}"))?;
        Self::from_parts(stream, reader)
    }

    fn from_parts<W, R>(writer: W, reader: R) -> Result<Self, String>
    where
        W: Write + Send + 'static,
        R: Read + Send + 'static,
    {
        let mut messages = MessageReader::new(BufReader::new(reader));
        let hello = messages
            .read_message::<ServerMessage>()
            .map_err(|error| format!("读取 Hello 失败：{error}"))?
            .ok_or_else(|| "daemon 在 Hello 前关闭连接".to_string())?;
        let hello_protocol = match hello {
            ServerMessage::Hello { protocol, .. } => protocol,
            other => return Err(format!("首条消息不是 Hello：{other:?}")),
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || loop {
            match messages.read_message::<ServerMessage>() {
                Ok(Some(message)) => {
                    if sender.send(message).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => break,
            }
        });
        let mut client = Self {
            writer: Box::new(writer),
            rx: receiver,
            pending: VecDeque::new(),
            logs: Vec::new(),
            processes: Vec::new(),
            next_request: 1,
            hello_protocol,
        };
        write_message(
            &mut client.writer,
            &ClientMessage::Hello {
                protocol: PROTOCOL_VERSION,
                client_version: "helper-test".into(),
            },
        )
        .map_err(|error| format!("发送 Hello 失败：{error}"))?;
        Ok(client)
    }

    fn next_message(&mut self, timeout: Duration) -> Result<Option<ServerMessage>, String> {
        if let Some(message) = self.pending.pop_front() {
            return Ok(Some(message));
        }
        match self.rx.recv_timeout(timeout) {
            Ok(message) => Ok(Some(message)),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("daemon 连接已关闭".into()),
        }
    }

    fn observe(&mut self, message: ServerMessage) -> Option<ServerMessage> {
        match message {
            ServerMessage::Log { record } => {
                self.logs.push(record);
                None
            }
            ServerMessage::Process { info } => {
                self.processes.push(info);
                None
            }
            other => Some(other),
        }
    }

    fn rpc_with(
        &mut self,
        build: impl FnOnce(u64) -> ClientMessage,
    ) -> Result<ResponseData, String> {
        let request_id = self.next_request;
        self.next_request += 1;
        let message = build(request_id);
        write_message(&mut self.writer, &message)
            .map_err(|error| format!("发送请求失败：{error}"))?;
        self.wait_response(request_id, Duration::from_secs(10))
    }

    fn wait_response(
        &mut self,
        request_id: u64,
        timeout: Duration,
    ) -> Result<ResponseData, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("等待响应 {request_id} 超时"));
            }
            match self.next_message(remaining.min(Duration::from_millis(100)))? {
                Some(message) => {
                    if let Some(ServerMessage::Response {
                        request_id: id,
                        data,
                        error,
                    }) = self.observe(message)
                    {
                        if id == request_id {
                            return match error {
                                Some(error) => Err(error),
                                None => data.ok_or_else(|| "响应缺少数据".to_string()),
                            };
                        }
                        self.pending.push_back(ServerMessage::Response {
                            request_id: id,
                            data,
                            error,
                        });
                    }
                }
                None => continue,
            }
        }
    }

    fn drain_for(&mut self, duration: Duration) -> Result<(), String> {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.next_message(remaining.min(Duration::from_millis(50)))? {
                Some(message) => {
                    if let Some(other) = self.observe(message) {
                        self.pending.push_back(other);
                    }
                }
                None => break,
            }
        }
        Ok(())
    }

    fn wait_logs(
        &mut self,
        predicate: impl Fn(&[LogRecord]) -> bool,
        timeout: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        loop {
            if predicate(&self.logs) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!("等待日志超时；当前日志：{:?}", self.logs));
            }
            self.drain_for(Duration::from_millis(50))?;
        }
    }

    fn wait_process(
        &mut self,
        project_id: &str,
        task_id: &str,
        run_id: u64,
        predicate: impl Fn(&ProcessInfo) -> bool,
        timeout: Duration,
    ) -> Result<ProcessInfo, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(info) = self.processes.iter().rev().find(|info| {
                info.project_id == project_id
                    && info.task_id == task_id
                    && info.run_id == run_id
                    && predicate(info)
            }) {
                return Ok(info.clone());
            }
            if Instant::now() >= deadline {
                return Err(format!("等待进程事件超时；当前事件：{:?}", self.processes));
            }
            self.drain_for(Duration::from_millis(50))?;
        }
    }

    fn spawn(&mut self, request: SpawnRequest) -> Result<ProcessInfo, String> {
        match self.rpc_with(|request_id| ClientMessage::Spawn {
            request_id,
            request,
        })? {
            ResponseData::Spawned { info } => Ok(info),
            other => Err(format!("unexpected spawn response: {other:?}")),
        }
    }

    fn resolve(&mut self, request: ResolveRequest) -> Result<ResolvedTask, String> {
        match self.rpc_with(|request_id| ClientMessage::Resolve {
            request_id,
            request,
        })? {
            ResponseData::Resolved { task } => Ok(task),
            other => Err(format!("unexpected resolve response: {other:?}")),
        }
    }

    fn stop(
        &mut self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        force: bool,
    ) -> Result<ProcessInfo, String> {
        match self.rpc_with(|request_id| ClientMessage::Stop {
            request_id,
            project_id: project_id.into(),
            task_id: task_id.into(),
            run_id,
            force,
        })? {
            ResponseData::Stopped { info } => Ok(info),
            other => Err(format!("unexpected stop response: {other:?}")),
        }
    }

    fn attach(
        &mut self,
        project_id: &str,
        task_id: &str,
        run_id: Option<u64>,
        after_seq: u64,
    ) -> Result<(Option<ProcessInfo>, Vec<LogRecord>, u64, bool), String> {
        match self.rpc_with(|request_id| ClientMessage::AttachLogs {
            request_id,
            project_id: project_id.into(),
            task_id: task_id.into(),
            run_id,
            after_seq,
            limit: None,
        })? {
            ResponseData::Logs {
                info,
                records,
                next_seq,
                has_more,
            } => Ok((info, records, next_seq, has_more)),
            other => Err(format!("unexpected attach response: {other:?}")),
        }
    }

    fn shutdown(&mut self) -> Result<(), String> {
        match self.rpc_with(|request_id| ClientMessage::Shutdown { request_id })? {
            ResponseData::Shutdown => Ok(()),
            other => Err(format!("unexpected shutdown response: {other:?}")),
        }
    }
}

struct DaemonProcess {
    child: Option<Child>,
    _dir: TempDir,
    socket: PathBuf,
    log_root: PathBuf,
}

impl DaemonProcess {
    fn start(dir: TempDir) -> Self {
        let socket = dir.path().join("d.sock");
        let log_root = dir.path().join("logs");
        let child = Command::new(helper_binary())
            .arg("daemon")
            .arg("--socket")
            .arg(&socket)
            .arg("--log-root")
            .arg(&log_root)
            .arg("--idle-seconds")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            child: Some(child),
            _dir: dir,
            socket,
            log_root,
        }
    }

    fn restart(&mut self) {
        self.stop_and_wait();
        let _ = std::fs::remove_file(&self.socket);
        let child = Command::new(helper_binary())
            .arg("daemon")
            .arg("--socket")
            .arg(&self.socket)
            .arg("--log-root")
            .arg(&self.log_root)
            .arg("--idle-seconds")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.child = Some(child);
    }

    fn stop_and_wait(&mut self) {
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    _ if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    _ => thread::sleep(Duration::from_millis(20)),
                }
            }
        }
    }
}

impl Drop for DaemonProcess {
    fn drop(&mut self) {
        self.stop_and_wait();
    }
}

fn base_request(project: &str, task: &str, program: &str, args: &[&str]) -> SpawnRequest {
    SpawnRequest {
        project_id: project.into(),
        task_id: task.into(),
        working_dir: "/tmp".into(),
        shell: "bash".into(),
        node_bin_dir: None,
        local_bin_dir: None,
        program: program.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        use_pty: false,
        cols: None,
        rows: None,
        env: Vec::new(),
    }
}

#[test]
fn pipes_capture_streams_exit_code_persist_and_replay_after_restart() {
    let mut daemon = DaemonProcess::start(TempDir::new("pipes"));
    let mut client = Client::connect(&daemon.socket).unwrap();
    assert_eq!(client.hello_protocol, PROTOCOL_VERSION);
    let info = client
        .spawn(base_request(
            "p1",
            "t1",
            "/usr/bin/bash",
            &["-c", "echo out-line; echo err-line >&2; exit 7"],
        ))
        .unwrap();
    assert!(info.pid > 0);
    let exited = client
        .wait_process(
            "p1",
            "t1",
            info.run_id,
            |info| info.state == ProcessState::Exited && info.exit_code == Some(7),
            Duration::from_secs(5),
        )
        .unwrap();
    assert_eq!(exited.exit_code, Some(7));
    client
        .wait_logs(
            |logs| {
                logs.iter()
                    .any(|record| record.stream == LogStream::Stdout && record.text == "out-line")
                    && logs.iter().any(|record| {
                        record.stream == LogStream::Stderr && record.text == "err-line"
                    })
            },
            Duration::from_secs(3),
        )
        .unwrap();
    assert!(Path::new(&exited.log_file).is_file());
    let persisted = std::fs::read_to_string(&exited.log_file).unwrap();
    assert!(persisted.contains("out-line"));
    assert!(persisted.contains("err-line"));

    let (_, records, next_seq, has_more) = client.attach("p1", "t1", Some(info.run_id), 0).unwrap();
    assert!(!has_more);
    assert!(records.iter().any(|record| record.text == "out-line"));
    assert!(records.iter().any(|record| record.text == "err-line"));
    assert_eq!(next_seq, records.last().unwrap().seq);
    let (_, tail, _, _) = client
        .attach("p1", "t1", Some(info.run_id), next_seq)
        .unwrap();
    assert!(tail.is_empty());

    client.shutdown().unwrap();
    drop(client);
    daemon.restart();

    let mut client = Client::connect(&daemon.socket).unwrap();
    let (info, records, _, _) = client.attach("p1", "t1", Some(info.run_id), 0).unwrap();
    assert!(info.is_none());
    assert!(records.iter().any(|record| record.text == "out-line"));
    assert!(records.iter().any(|record| record.text == "err-line"));
    client.shutdown().unwrap();
}

#[test]
fn pty_supports_stdin_resize_and_graceful_stop() {
    let daemon = DaemonProcess::start(TempDir::new("pty"));
    let mut client = Client::connect(&daemon.socket).unwrap();
    let mut request = base_request(
        "p2",
        "t2",
        "/usr/bin/bash",
        &[
            "-c",
            "echo ready; read -r line; echo \"got:$line\"; sleep 30",
        ],
    );
    request.use_pty = true;
    request.cols = Some(80);
    request.rows = Some(24);
    let info = client.spawn(request).unwrap();
    client
        .wait_logs(
            |logs| logs.iter().any(|record| record.text.contains("ready")),
            Duration::from_secs(3),
        )
        .unwrap();
    let resize = client.rpc_with(|request_id| ClientMessage::Resize {
        request_id,
        project_id: "p2".into(),
        task_id: "t2".into(),
        run_id: Some(info.run_id),
        cols: 120,
        rows: 40,
    });
    assert!(matches!(resize, Ok(ResponseData::Ack)));
    let stdin = client.rpc_with(|request_id| ClientMessage::Stdin {
        request_id,
        project_id: "p2".into(),
        task_id: "t2".into(),
        run_id: Some(info.run_id),
        data: "hello\n".into(),
    });
    assert!(matches!(stdin, Ok(ResponseData::Ack)));
    client
        .wait_logs(
            |logs| logs.iter().any(|record| record.text.contains("got:hello")),
            Duration::from_secs(3),
        )
        .unwrap();
    let stopped = client.stop("p2", "t2", Some(info.run_id), false).unwrap();
    assert_eq!(stopped.run_id, info.run_id);
    let _ = client
        .wait_process(
            "p2",
            "t2",
            info.run_id,
            |info| !info.is_active(),
            Duration::from_secs(4),
        )
        .unwrap();
    assert!(client
        .rpc_with(|request_id| ClientMessage::List { request_id })
        .is_ok());
    client.shutdown().unwrap();
}

#[test]
fn bridge_auto_starts_daemon_and_force_stop_kills_process_group() {
    let dir = TempDir::new("bridge");
    let socket = dir.path().join("bridge.sock");
    let log_root = dir.path().join("logs");
    let mut child = Command::new(helper_binary())
        .arg("bridge")
        .arg("--socket")
        .arg(&socket)
        .arg("--log-root")
        .arg(&log_root)
        .arg("--idle-seconds")
        .arg("30")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut client = Client::from_parts(stdin, stdout).unwrap();
    assert_eq!(client.hello_protocol, PROTOCOL_VERSION);
    let list = client
        .rpc_with(|request_id| ClientMessage::List { request_id })
        .unwrap();
    assert!(matches!(list, ResponseData::Processes { processes } if processes.is_empty()));

    let mut request = base_request("p3", "t3", "/usr/bin/sleep", &["30"]);
    request.use_pty = false;
    let info = client.spawn(request).unwrap();
    let stopped = client.stop("p3", "t3", Some(info.run_id), true).unwrap();
    assert_eq!(stopped.run_id, info.run_id);
    let _ = client
        .wait_process(
            "p3",
            "t3",
            info.run_id,
            |info| !info.is_active(),
            Duration::from_secs(4),
        )
        .unwrap();
    client.shutdown().unwrap();
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            _ if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("bridge did not exit after shutdown");
            }
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while socket.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(!socket.exists(), "daemon socket was not cleaned up");
}

fn write_executable(path: &Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}

fn resolve_request(project: &Path, nvm_dir: &Path, program: &str) -> ResolveRequest {
    ResolveRequest {
        distro: "Ubuntu".into(),
        project_id: "resolve-project".into(),
        task_id: "resolve-task".into(),
        working_dir: project.to_string_lossy().into_owned(),
        shell: "bash".into(),
        nvm_dir: Some(nvm_dir.to_string_lossy().into_owned()),
        program: program.into(),
        args: vec!["dev".into()],
        project_node_version: NodeVersionPolicy::Auto,
        task_node_version: NodeVersionPolicy::Inherit,
        package_manager: PackageManagerPolicy::Auto,
    }
}

#[test]
fn resolve_reads_project_files_nvm_and_detects_missing_parts() {
    let dir = TempDir::new("resolve");
    let nvm = dir.path().join("nvm");
    let project = dir.path().join("project");
    std::fs::create_dir_all(nvm.join("versions/node/v16.14.0/bin")).unwrap();
    std::fs::create_dir_all(nvm.join("versions/node/v24.19.0/bin")).unwrap();
    std::fs::write(
        nvm.join("nvm.sh"),
        r#"nvm() {
  if [ "$1" = "version" ] && [ "$2" = "default" ]; then
    echo "v24.19.0"
    return 0
  fi
  return 0
}
"#,
    )
    .unwrap();
    write_executable(
        &nvm.join("versions/node/v16.14.0/bin/node"),
        "#!/bin/sh\necho v16.14.0\n",
    );
    write_executable(
        &nvm.join("versions/node/v24.19.0/bin/node"),
        "#!/bin/sh\necho v24.19.0\n",
    );
    write_executable(
        &nvm.join("versions/node/v24.19.0/bin/npm"),
        "#!/bin/sh\necho 11.0.0\n",
    );
    write_executable(
        &nvm.join("versions/node/v24.19.0/bin/pnpm"),
        "#!/bin/sh\necho 11.22.0\n",
    );
    std::fs::create_dir_all(project.join("node_modules/.bin")).unwrap();
    std::fs::write(project.join(".nvmrc"), "24\n").unwrap();
    std::fs::write(
        project.join("package.json"),
        r#"{"packageManager":"pnpm@11.22.0","engines":{"node":">=24 <25"}}"#,
    )
    .unwrap();
    std::fs::write(project.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();

    let daemon = DaemonProcess::start(TempDir::new("resolve-daemon"));
    let mut client = Client::connect(&daemon.socket).unwrap();
    let resolved = client
        .resolve(resolve_request(&project, &nvm, "pnpm"))
        .unwrap();
    let node_bin = nvm.join("versions/node/v24.19.0/bin");
    assert_eq!(resolved.project_id, "resolve-project");
    assert_eq!(
        resolved.node_bin_dir.as_deref(),
        Some(node_bin.to_string_lossy().as_ref())
    );
    assert_eq!(
        resolved.program,
        node_bin.join("pnpm").to_string_lossy().into_owned()
    );
    assert_eq!(
        resolved.local_bin_dir.as_deref(),
        Some(project.join("node_modules/.bin").to_string_lossy().as_ref())
    );
    assert!(
        resolved.summary.contains("Node.js v24.19.0"),
        "{}",
        resolved.summary
    );
    assert!(
        resolved.summary.contains("pnpm 11.22.0"),
        "{}",
        resolved.summary
    );
    assert!(
        resolved.summary.contains("WSL Ubuntu"),
        "{}",
        resolved.summary
    );
    assert_eq!(resolved.args, vec!["dev"]);

    // Missing package manager in the selected Node.js environment.
    std::fs::write(project.join(".nvmrc"), "16.14.0\n").unwrap();
    let error = client
        .resolve(resolve_request(&project, &nvm, "pnpm"))
        .unwrap_err();
    assert!(error.contains("未提供包管理器 pnpm"), "{error}");

    // Missing Node.js version.
    std::fs::write(project.join(".nvmrc"), "99.99.99\n").unwrap();
    let error = client
        .resolve(resolve_request(&project, &nvm, "node"))
        .unwrap_err();
    assert!(error.contains("未安装"), "{error}");

    // Missing working directory.
    let mut missing_cwd = resolve_request(&dir.path().join("missing"), &nvm, "node");
    missing_cwd.working_dir = dir.path().join("missing").to_string_lossy().into_owned();
    let error = client.resolve(missing_cwd).unwrap_err();
    assert!(error.contains("工作目录"), "{error}");

    // Non-Node task does not require nvm at all.
    let empty_project = dir.path().join("empty-project");
    std::fs::create_dir_all(&empty_project).unwrap();
    let mut non_node = resolve_request(&empty_project, &dir.path().join("no-nvm"), "/usr/bin/echo");
    non_node.task_node_version = NodeVersionPolicy::Auto;
    let resolved = client.resolve(non_node).unwrap();
    assert!(resolved.node_bin_dir.is_none());
    assert_eq!(resolved.program, "/usr/bin/echo");
    assert!(resolved.summary.contains("未检测到 Node.js 项目"));

    // Node task without nvm.sh gives a clear NVM_DIR error.
    let no_nvm = dir.path().join("no-nvm");
    std::fs::create_dir_all(&no_nvm).unwrap();
    std::fs::write(project.join(".nvmrc"), "24.19.0\n").unwrap();
    let error = client
        .resolve(resolve_request(&project, &no_nvm, "node"))
        .unwrap_err();
    assert!(
        error.contains("NVM_DIR") && error.contains("nvm.sh"),
        "{error}"
    );

    client.shutdown().unwrap();
}
