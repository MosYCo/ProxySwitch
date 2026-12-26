use crate::dev::{
    DevComposeBinding, DevConfig, DevContainerBinding, DevNginxSite, DockerHost, NginxMode,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;
const LOG_TAIL: u32 = 300;
const MAX_COMMAND_OUTPUT: usize = 2 * 1024 * 1024;

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn snippet(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerEngineInfo {
    pub context: String,
    pub engine_id: String,
    pub name: String,
    pub server_version: String,
    pub os_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerContainerSummary {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerPublishedPort {
    pub host_ip: String,
    pub host_port: u16,
    pub container_port: u16,
    pub protocol: String,
}

impl DockerPublishedPort {
    pub fn display(&self) -> String {
        format!(
            "{}:{}->{}/{}",
            if self.host_ip.is_empty() {
                "0.0.0.0"
            } else {
                &self.host_ip
            },
            self.host_port,
            self.container_port,
            self.protocol
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerContainerDetail {
    pub id: String,
    pub name: String,
    pub image: String,
    pub running: bool,
    pub state: String,
    pub ports: Vec<DockerPublishedPort>,
    pub mounts: Vec<String>,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeSpec {
    pub host: DockerHost,
    pub working_dir: String,
    pub compose_file: String,
    pub project_name: String,
    pub profiles: Vec<String>,
    pub env_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeConfigInfo {
    pub project_name: String,
    pub services: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeContainer {
    pub id: String,
    pub name: String,
    pub service: String,
    pub image: String,
    pub state: String,
    pub running: bool,
    pub ports: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerDiscovery {
    pub engine: DockerEngineInfo,
    pub containers: Vec<DockerContainerSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredContainer {
    pub host: DockerHost,
    pub engine_id: String,
    pub container: DockerContainerSummary,
}

pub fn dedupe_discovered_containers(
    mut entries: Vec<DiscoveredContainer>,
) -> Vec<DiscoveredContainer> {
    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert((entry.engine_id.clone(), entry.container.id.clone())));
    entries
}

pub trait DockerBackend: Send + Sync {
    fn info(&self, host: &DockerHost) -> Result<DockerEngineInfo, String>;
    fn list_containers(
        &self,
        host: &DockerHost,
        all: bool,
    ) -> Result<Vec<DockerContainerSummary>, String>;
    fn inspect_container(
        &self,
        host: &DockerHost,
        selector: &str,
    ) -> Result<DockerContainerDetail, String>;
    fn start_container(&self, host: &DockerHost, container_id: &str) -> Result<(), String>;
    fn stop_container(&self, host: &DockerHost, container_id: &str) -> Result<(), String>;
    fn container_logs(
        &self,
        host: &DockerHost,
        container_id: &str,
        tail: u32,
    ) -> Result<String, String>;
    fn compose_config(&self, spec: &ComposeSpec) -> Result<ComposeConfigInfo, String>;
    fn compose_ps(&self, spec: &ComposeSpec) -> Result<Vec<ComposeContainer>, String>;
    fn compose_up(&self, spec: &ComposeSpec, services: &[String]) -> Result<(), String>;
    fn compose_logs(
        &self,
        spec: &ComposeSpec,
        services: &[String],
        tail: u32,
    ) -> Result<String, String>;

    fn exec_nginx(
        &self,
        host: &DockerHost,
        container_id: &str,
        operation: &str,
    ) -> Result<String, String> {
        let _ = (host, container_id, operation);
        Err("当前 Docker 后端不支持容器内 Nginx 操作".into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpProbe {
    pub url: String,
    pub ok: bool,
    pub status: Option<u16>,
    pub error: Option<String>,
}

impl HttpProbe {
    pub fn description(&self) -> String {
        if self.ok {
            match self.status {
                Some(status) => format!("HTTP {status}"),
                None => "可访问".to_string(),
            }
        } else if let Some(status) = self.status {
            format!("HTTP {status}")
        } else {
            self.error.clone().unwrap_or_else(|| "请求失败".to_string())
        }
    }
}

pub trait HttpChecker: Send + Sync {
    fn probe<'a>(&'a self, url: &'a str) -> Pin<Box<dyn Future<Output = HttpProbe> + Send + 'a>>;
}

pub struct ReqwestHttpChecker {
    client: reqwest::Client,
}

impl ReqwestHttpChecker {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

impl Default for ReqwestHttpChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpChecker for ReqwestHttpChecker {
    fn probe<'a>(&'a self, url: &'a str) -> Pin<Box<dyn Future<Output = HttpProbe> + Send + 'a>> {
        Box::pin(async move {
            match self.client.get(url).send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    let ok = status < 400;
                    HttpProbe {
                        url: url.to_string(),
                        ok,
                        status: Some(status),
                        error: (!ok).then(|| format!("HTTP {status}")),
                    }
                }
                Err(error) => {
                    use std::error::Error as _;
                    let mut text = error.to_string();
                    let mut source = error.source();
                    while let Some(cause) = source {
                        text.push_str(": ");
                        text.push_str(&cause.to_string());
                        source = cause.source();
                    }
                    HttpProbe {
                        url: url.to_string(),
                        ok: false,
                        status: None,
                        error: Some(snippet(&text, 300)),
                    }
                }
            }
        })
    }
}

struct RawOutput {
    success: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl RawOutput {
    fn detail(&self) -> String {
        let stderr = self.stderr.trim();
        let source = if !stderr.is_empty() {
            stderr
        } else {
            self.stdout.trim()
        };
        snippet(source, 600)
    }
}

fn cap_output(text: String) -> String {
    if text.len() <= MAX_COMMAND_OUTPUT {
        return text;
    }
    let mut end = MAX_COMMAND_OUTPUT;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut result = text[..end].to_string();
    result.push_str("\n…[输出过长，已截断]");
    result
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

const WSL_DOCKER_SCRIPT: &str = r##"set -eu
target=$1
shift
case "$target" in
  "~") target=$HOME ;;
  "~/"*) target="$HOME/${target#\~/}" ;;
esac
cd -- "$target" 2>/dev/null || { echo "Docker 工作目录不存在或无法进入：$target" >&2; exit 23; }
exec "$@"
"##;

fn configure_hidden(command: &mut Command) {
    #[cfg(windows)]
    {
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = command;
    }
}

pub struct CliDockerBackend;

impl CliDockerBackend {
    pub fn new() -> Self {
        Self
    }

    fn raw_command(
        &self,
        host: &DockerHost,
        working_dir: Option<&str>,
        docker_args: &[String],
    ) -> Result<RawOutput, String> {
        let mut command;
        match host {
            DockerHost::Windows => {
                command = Command::new("docker");
                command.args(docker_args);
                if let Some(directory) = working_dir {
                    let path = PathBuf::from(directory);
                    if !path.is_dir() {
                        return Err(format!("Docker 工作目录不存在或不是目录：{directory}"));
                    }
                    command.current_dir(path);
                }
                configure_hidden(&mut command);
            }
            DockerHost::Wsl { distro } => {
                let distro = distro.trim();
                if distro.is_empty() {
                    return Err("WSL 发行版名称不能为空".into());
                }
                command = Command::new(wsl_executable());
                command
                    .arg("-d")
                    .arg(distro)
                    .arg("--exec")
                    .arg("/usr/bin/bash")
                    .arg("--noprofile")
                    .arg("--norc")
                    .arg("-c")
                    .arg(WSL_DOCKER_SCRIPT)
                    .arg("backswitch-docker")
                    .arg(
                        working_dir
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or("~"),
                    )
                    .arg("docker");
                command.args(docker_args);
                command.current_dir(windows_system_directory());
                configure_hidden(&mut command);
            }
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let output = command.output().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                if matches!(host, DockerHost::Wsl { .. }) {
                    "未找到 wsl.exe，无法在 WSL 中执行 Docker".to_string()
                } else {
                    "未找到 Docker CLI（docker）；请安装 Docker Desktop 或确认 PATH 中包含 docker"
                        .to_string()
                }
            } else {
                format!("无法启动 Docker CLI：{error}")
            }
        })?;
        Ok(RawOutput {
            success: output.status.success(),
            code: output.status.code(),
            stdout: cap_output(String::from_utf8_lossy(&output.stdout).into_owned()),
            stderr: cap_output(String::from_utf8_lossy(&output.stderr).into_owned()),
        })
    }

    fn diagnose(&self, host: &DockerHost, operation: &str, output: &RawOutput) -> String {
        let detail = output.detail();
        let lower = detail.to_lowercase();
        let daemon_markers = [
            "cannot connect to the docker daemon",
            "error during connect",
            "is the docker daemon running",
            "failed to connect to the docker api",
            "open //./pipe/docker",
            "docker daemon is not running",
            "connection refused",
        ];
        if daemon_markers.iter().any(|marker| lower.contains(marker)) {
            return format!(
                "Docker 引擎不可用（{}）：{operation} 失败；请确认 Docker Desktop 已启动且当前 Docker 上下文可访问。详情：{detail}",
                host.label()
            );
        }
        if lower.contains("command not found")
            || lower.contains("docker: not found")
            || lower.contains("docker is not recognized")
        {
            return format!(
                "未找到 Docker CLI（{}）：{operation} 失败；请确认 Docker Desktop 或 docker 命令可用",
                host.label()
            );
        }
        if lower.contains("no such container") || lower.contains("no such object") {
            return format!("未找到容器：{detail}");
        }
        let code = output
            .code
            .map(|code| format!("（退出码 {code}）"))
            .unwrap_or_default();
        if detail.is_empty() {
            format!("Docker {operation}失败{code}")
        } else {
            format!("Docker {operation}失败{code}：{detail}")
        }
    }

    fn run_checked(
        &self,
        host: &DockerHost,
        working_dir: Option<&str>,
        operation: &str,
        args: &[String],
    ) -> Result<String, String> {
        let output = self.raw_command(host, working_dir, args)?;
        if output.success {
            Ok(output.stdout)
        } else {
            Err(self.diagnose(host, operation, &output))
        }
    }
}

impl Default for CliDockerBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_label_string(labels: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for part in labels.split(',') {
        if let Some((key, value)) = part.split_once('=') {
            if matches!(
                key,
                "com.docker.compose.project" | "com.docker.compose.service"
            ) {
                map.insert(key.to_string(), value.to_string());
            }
        }
    }
    map
}

fn string_field(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|field| field.as_str()) {
            return text.to_string();
        }
    }
    String::new()
}

fn parse_container_detail(value: &serde_json::Value) -> Result<DockerContainerDetail, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "docker inspect 返回的不是容器对象".to_string())?;
    let id = object
        .get("Id")
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .to_string();
    if id.is_empty() {
        return Err("docker inspect 未返回容器 ID".into());
    }
    let name = object
        .get("Name")
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .trim_start_matches('/')
        .to_string();
    let image = value
        .pointer("/Config/Image")
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .to_string();
    let state_object = object.get("State");
    let running = state_object
        .and_then(|state| state.get("Running"))
        .and_then(|field| field.as_bool())
        .unwrap_or(false);
    let state = state_object
        .and_then(|state| state.get("Status"))
        .and_then(|field| field.as_str())
        .unwrap_or_default()
        .to_string();
    let labels = value
        .pointer("/Config/Labels")
        .and_then(|labels| labels.as_object());
    let label = |key: &str| {
        labels
            .and_then(|labels| labels.get(key))
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let mut ports = Vec::new();
    if let Some(port_map) = value
        .pointer("/NetworkSettings/Ports")
        .and_then(|ports| ports.as_object())
    {
        for (container_port_key, bindings) in port_map {
            let Some((port_text, protocol)) = container_port_key.split_once('/') else {
                continue;
            };
            let Ok(container_port) = port_text.parse::<u16>() else {
                continue;
            };
            let Some(bindings) = bindings.as_array() else {
                continue;
            };
            for binding in bindings {
                let Some(host_port) = binding
                    .get("HostPort")
                    .and_then(|field| field.as_str())
                    .and_then(|value| value.parse::<u16>().ok())
                else {
                    continue;
                };
                let host_ip = binding
                    .get("HostIp")
                    .and_then(|field| field.as_str())
                    .unwrap_or_default()
                    .to_string();
                ports.push(DockerPublishedPort {
                    host_ip,
                    host_port,
                    container_port,
                    protocol: protocol.to_string(),
                });
            }
        }
    }
    ports.sort_by_key(|port| port.host_port);
    ports.dedup();
    let mut mounts = Vec::new();
    if let Some(mount_array) = object.get("Mounts").and_then(|mounts| mounts.as_array()) {
        for mount in mount_array {
            let source = mount
                .get("Source")
                .and_then(|field| field.as_str())
                .or_else(|| mount.get("Name").and_then(|field| field.as_str()))
                .unwrap_or_default();
            let destination = mount
                .get("Destination")
                .and_then(|field| field.as_str())
                .unwrap_or_default();
            if !source.is_empty() && !destination.is_empty() {
                mounts.push(format!("{source} -> {destination}"));
            }
        }
    }
    Ok(DockerContainerDetail {
        id,
        name,
        image,
        running,
        state,
        ports,
        mounts,
        compose_project: label("com.docker.compose.project"),
        compose_service: label("com.docker.compose.service"),
    })
}

fn parse_ps_summaries(output: &str) -> Result<Vec<DockerContainerSummary>, String> {
    let mut containers = Vec::new();
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let value: serde_json::Value =
            serde_json::from_str(line).map_err(|_| "无法解析 docker ps JSON 输出".to_string())?;
        let labels = parse_label_string(&string_field(&value, &["Labels", "labels"]));
        if let Some(object) = value.as_object() {
            let id = object
                .get("ID")
                .and_then(|field| field.as_str())
                .unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let names = string_field(&value, &["Names", "names"]);
            let name = names.split(',').next().unwrap_or_default().to_string();
            containers.push(DockerContainerSummary {
                id: id.to_string(),
                name,
                image: string_field(&value, &["Image", "image"]),
                state: string_field(&value, &["State", "state"]),
                status: string_field(&value, &["Status", "status"]),
                ports: string_field(&value, &["Ports", "ports"]),
                compose_project: labels.get("com.docker.compose.project").cloned(),
                compose_service: labels.get("com.docker.compose.service").cloned(),
            });
        }
    }
    Ok(containers)
}

fn compose_base_args(spec: &ComposeSpec) -> Vec<String> {
    let mut args = vec!["compose".to_string()];
    if !spec.project_name.trim().is_empty() {
        args.push("-p".into());
        args.push(spec.project_name.trim().to_string());
    }
    for env_file in &spec.env_files {
        args.push("--env-file".into());
        args.push(env_file.clone());
    }
    for profile in &spec.profiles {
        args.push("--profile".into());
        args.push(profile.clone());
    }
    args.push("-f".into());
    args.push(spec.compose_file.clone());
    args
}

fn parse_compose_ps(output: &str) -> Result<Vec<ComposeContainer>, String> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut values: Vec<serde_json::Value> = Vec::new();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        match value {
            serde_json::Value::Array(items) => values.extend(items),
            serde_json::Value::Object(_) => values.push(value),
            _ => {}
        }
    } else {
        for line in trimmed
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            let value: serde_json::Value = serde_json::from_str(line)
                .map_err(|_| "无法解析 docker compose ps JSON 输出".to_string())?;
            values.push(value);
        }
    }
    let mut containers = Vec::new();
    for value in values {
        if !value.is_object() {
            continue;
        }
        let id = string_field(&value, &["ID", "Id", "id"]);
        if id.is_empty() {
            continue;
        }
        let state = string_field(&value, &["State", "state"]);
        let running = state.eq_ignore_ascii_case("running") || state.eq_ignore_ascii_case("up");
        let names = string_field(&value, &["Name", "Names", "name"]);
        let name = names
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        let ports = match value.get("Ports") {
            Some(serde_json::Value::String(text)) => text.clone(),
            _ => {
                let mut parts = Vec::new();
                if let Some(publishers) = value.get("Publishers").and_then(|p| p.as_array()) {
                    for publisher in publishers {
                        let url = publisher.get("URL").and_then(|v| v.as_str()).unwrap_or("");
                        let published = publisher
                            .get("PublishedPort")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        let target = publisher
                            .get("TargetPort")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        if published > 0 {
                            parts.push(format!("{url}:{published}->{target}"));
                        }
                    }
                }
                parts.join(", ")
            }
        };
        containers.push(ComposeContainer {
            id,
            name,
            service: string_field(&value, &["Service", "service"]),
            image: string_field(&value, &["Image", "image"]),
            state,
            running,
            ports,
        });
    }
    Ok(containers)
}

impl DockerBackend for CliDockerBackend {
    fn info(&self, host: &DockerHost) -> Result<DockerEngineInfo, String> {
        let context = self
            .raw_command(host, None, &["context".into(), "show".into()])
            .ok()
            .filter(|output| output.success)
            .map(|output| output.stdout.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_string());
        let stdout = self.run_checked(
            host,
            None,
            "查询引擎信息",
            &[
                "info".into(),
                "--format".into(),
                "{{.ID}}|{{.Name}}|{{.ServerVersion}}|{{.OSType}}".into(),
            ],
        )?;
        let line = stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .ok_or_else(|| "docker info 未返回引擎信息".to_string())?;
        let fields: Vec<&str> = line.splitn(4, '|').collect();
        if fields.len() < 4 || fields[0].trim().is_empty() {
            return Err("无法解析 docker info 输出的引擎身份".into());
        }
        Ok(DockerEngineInfo {
            context,
            engine_id: fields[0].trim().to_string(),
            name: fields[1].trim().to_string(),
            server_version: fields[2].trim().to_string(),
            os_type: fields[3].trim().to_string(),
        })
    }

    fn list_containers(
        &self,
        host: &DockerHost,
        all: bool,
    ) -> Result<Vec<DockerContainerSummary>, String> {
        let mut args = vec!["ps".to_string()];
        if all {
            args.push("-a".into());
        }
        args.push("--no-trunc".into());
        args.push("--format".into());
        args.push("{{json .}}".into());
        let stdout = self.run_checked(host, None, "列出容器", &args)?;
        parse_ps_summaries(&stdout)
    }

    fn inspect_container(
        &self,
        host: &DockerHost,
        selector: &str,
    ) -> Result<DockerContainerDetail, String> {
        let stdout = self.run_checked(
            host,
            None,
            "检查容器",
            &[
                "inspect".into(),
                "--type".into(),
                "container".into(),
                selector.to_string(),
            ],
        )?;
        let value: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|_| "无法解析 docker inspect JSON 输出".to_string())?;
        let container = match value {
            serde_json::Value::Array(mut items) => items
                .drain(..)
                .next()
                .ok_or_else(|| format!("未找到容器：{selector}"))?,
            other => other,
        };
        parse_container_detail(&container)
    }

    fn start_container(&self, host: &DockerHost, container_id: &str) -> Result<(), String> {
        self.run_checked(
            host,
            None,
            "启动容器",
            &["start".into(), container_id.to_string()],
        )?;
        Ok(())
    }

    fn stop_container(&self, host: &DockerHost, container_id: &str) -> Result<(), String> {
        self.run_checked(
            host,
            None,
            "停止容器",
            &["stop".into(), container_id.to_string()],
        )?;
        Ok(())
    }

    fn container_logs(
        &self,
        host: &DockerHost,
        container_id: &str,
        tail: u32,
    ) -> Result<String, String> {
        let output = self.raw_command(
            host,
            None,
            &[
                "logs".into(),
                "--no-color".into(),
                "--tail".into(),
                tail.to_string(),
                container_id.to_string(),
            ],
        )?;
        if !output.success {
            return Err(self.diagnose(host, "读取容器日志", &output));
        }
        let stdout = output.stdout.trim_end();
        let stderr = output.stderr.trim_end();
        match (stdout.is_empty(), stderr.is_empty()) {
            (false, false) => Ok(format!("{stdout}\n{stderr}")),
            (false, true) => Ok(stdout.to_string()),
            (true, false) => Ok(stderr.to_string()),
            (true, true) => Ok(String::new()),
        }
    }

    fn compose_config(&self, spec: &ComposeSpec) -> Result<ComposeConfigInfo, String> {
        let mut args = compose_base_args(spec);
        args.extend(["config".into(), "--format".into(), "json".into()]);
        let stdout = self.run_checked(
            &spec.host,
            Some(&spec.working_dir),
            "读取 Compose 配置",
            &args,
        )?;
        let value: serde_json::Value = serde_json::from_str(&stdout)
            .map_err(|_| "无法解析 docker compose config JSON 输出".to_string())?;
        let project_name = value
            .get("name")
            .and_then(|name| name.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| {
                (!spec.project_name.trim().is_empty()).then(|| spec.project_name.trim().to_string())
            })
            .ok_or_else(|| "Compose 配置未返回项目名称".to_string())?;
        let services = value
            .get("services")
            .and_then(|services| services.as_object())
            .map(|services| services.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        Ok(ComposeConfigInfo {
            project_name,
            services,
        })
    }

    fn compose_ps(&self, spec: &ComposeSpec) -> Result<Vec<ComposeContainer>, String> {
        let mut args = compose_base_args(spec);
        args.extend([
            "ps".into(),
            "--all".into(),
            "--format".into(),
            "json".into(),
        ]);
        let stdout = self.run_checked(
            &spec.host,
            Some(&spec.working_dir),
            "查询 Compose 容器",
            &args,
        )?;
        parse_compose_ps(&stdout)
    }

    fn compose_up(&self, spec: &ComposeSpec, services: &[String]) -> Result<(), String> {
        let mut args = compose_base_args(spec);
        args.extend(["up".into(), "-d".into(), "--no-recreate".into()]);
        args.extend(services.iter().cloned());
        let output = self.raw_command(&spec.host, Some(&spec.working_dir), &args)?;
        if output.success {
            Ok(())
        } else {
            Err(self.diagnose(&spec.host, "启动 Compose 服务", &output))
        }
    }

    fn compose_logs(
        &self,
        spec: &ComposeSpec,
        services: &[String],
        tail: u32,
    ) -> Result<String, String> {
        let mut args = compose_base_args(spec);
        args.extend([
            "logs".into(),
            "--no-color".into(),
            "--tail".into(),
            tail.to_string(),
        ]);
        args.extend(services.iter().cloned());
        let output = self.raw_command(&spec.host, Some(&spec.working_dir), &args)?;
        if !output.success {
            return Err(self.diagnose(&spec.host, "读取 Compose 日志", &output));
        }
        let stdout = output.stdout.trim_end();
        let stderr = output.stderr.trim_end();
        match (stdout.is_empty(), stderr.is_empty()) {
            (false, false) => Ok(format!("{stdout}\n{stderr}")),
            (false, true) => Ok(stdout.to_string()),
            (true, false) => Ok(stderr.to_string()),
            (true, true) => Ok(String::new()),
        }
    }

    fn exec_nginx(
        &self,
        host: &DockerHost,
        container_id: &str,
        operation: &str,
    ) -> Result<String, String> {
        let (label, args): (&str, Vec<String>) = match operation {
            "config" => (
                "读取配置",
                vec![
                    "exec".into(),
                    container_id.to_string(),
                    "nginx".into(),
                    "-T".into(),
                ],
            ),
            "test" => (
                "配置检查",
                vec![
                    "exec".into(),
                    container_id.to_string(),
                    "nginx".into(),
                    "-t".into(),
                ],
            ),
            "reload" => (
                "重载",
                vec![
                    "exec".into(),
                    container_id.to_string(),
                    "nginx".into(),
                    "-s".into(),
                    "reload".into(),
                ],
            ),
            _ => return Err("不支持的 Nginx 容器操作".into()),
        };
        let output = self.raw_command(host, None, &args)?;
        if !output.success {
            let detail = output.detail();
            return Err(format!(
                "容器内 nginx {label}失败（退出码 {}）{}",
                output.code.unwrap_or(-1),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!("：{detail}")
                }
            ));
        }
        let stdout = output.stdout.trim_end();
        let stderr = output.stderr.trim_end();
        Ok(match (stdout.is_empty(), stderr.is_empty()) {
            (false, false) => format!("{stdout}\n{stderr}"),
            (false, true) => stdout.to_string(),
            (true, false) => stderr.to_string(),
            (true, true) => String::new(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockerPhase {
    #[default]
    Stopped,
    Running,
    Failed,
}

impl DockerPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stopped => "未启动",
            Self::Running => "运行中",
            Self::Failed => "失败",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerSnapshot {
    pub binding_id: String,
    pub phase: DockerPhase,
    pub owned: bool,
    pub running: bool,
    pub message: String,
    pub engine_id: Option<String>,
    pub container_id: String,
    pub container_name: String,
}

impl ContainerSnapshot {
    pub fn idle(binding: &DevContainerBinding) -> Self {
        Self {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Stopped,
            owned: false,
            running: false,
            message: "尚未操作".into(),
            engine_id: None,
            container_id: binding.container_id.clone(),
            container_name: binding.container_name.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeSnapshot {
    pub binding_id: String,
    pub phase: DockerPhase,
    pub message: String,
    pub project_name: Option<String>,
    pub running_count: usize,
    pub total_count: usize,
    pub owned_container_ids: Vec<String>,
    pub engine_id: Option<String>,
}

impl ComposeSnapshot {
    pub fn idle(binding: &DevComposeBinding) -> Self {
        Self {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Stopped,
            message: "尚未操作".into(),
            project_name: (!binding.project_name.trim().is_empty())
                .then(|| binding.project_name.trim().to_string()),
            running_count: 0,
            total_count: 0,
            owned_container_ids: Vec::new(),
            engine_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteCheckReport {
    pub ready: bool,
    pub container_running: bool,
    pub upstream: Option<HttpProbe>,
    pub site: Option<HttpProbe>,
    pub message: String,
    pub published_ports: Vec<String>,
    pub mounts: Vec<String>,
    pub checked_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NginxSiteSnapshot {
    pub site_id: String,
    pub active: bool,
    pub phase: DockerPhase,
    pub ready: bool,
    pub message: String,
    pub report: Option<SiteCheckReport>,
}

impl NginxSiteSnapshot {
    pub fn idle(site: &DevNginxSite) -> Self {
        Self {
            site_id: site.id.clone(),
            active: false,
            phase: DockerPhase::Stopped,
            ready: false,
            message: "尚未启动".into(),
            report: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockerRuntimeView {
    pub containers: Vec<ContainerSnapshot>,
    pub compose_projects: Vec<ComposeSnapshot>,
    pub nginx_sites: Vec<NginxSiteSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeServiceAction {
    ReuseRunning,
    StartExisting,
    Create,
}

impl ComposeServiceAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReuseRunning => "复用运行中容器",
            Self::StartExisting => "启动已有容器",
            Self::Create => "创建/拉取/构建缺失服务",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeServicePlan {
    pub service: String,
    pub action: ComposeServiceAction,
    pub existing_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeStartPlan {
    pub project_name: String,
    pub services: Vec<ComposeServicePlan>,
    pub needs_confirmation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeStartOutcome {
    Started(ComposeSnapshot),
    NeedsConfirmation(ComposeStartPlan),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiteStartOutcome {
    Started(NginxSiteSnapshot),
    NeedsComposeConfirmation { plan: ComposeStartPlan },
}

#[derive(Debug, Clone)]
struct ContainerOwnership {
    host: DockerHost,
    #[allow(dead_code)]
    engine_id: String,
    #[allow(dead_code)]
    container_id: String,
}

#[derive(Debug, Clone)]
struct OwnedComposeContainer {
    id: String,
}

#[derive(Debug, Clone)]
struct ComposeOwnership {
    host: DockerHost,
    engine_id: String,
    project_name: String,
    containers: Vec<OwnedComposeContainer>,
}

#[derive(Debug, Clone)]
struct SiteInstance {
    snapshot: NginxSiteSnapshot,
    mode: NginxMode,
    container_binding_id: String,
    compose_binding_id: String,
}

#[derive(Default)]
struct RuntimeState {
    containers: HashMap<String, ContainerSnapshot>,
    container_ownership: HashMap<(String, String), ContainerOwnership>,
    composes: HashMap<String, ComposeSnapshot>,
    compose_ownership: HashMap<String, ComposeOwnership>,
    sites: HashMap<String, SiteInstance>,
}

#[derive(Clone)]
pub struct DockerRuntime {
    backend: Arc<dyn DockerBackend>,
    http: Arc<dyn HttpChecker>,
    state: Arc<Mutex<RuntimeState>>,
}

impl DockerRuntime {
    pub fn default_runtime() -> Self {
        Self::with_backend(
            Arc::new(CliDockerBackend::new()),
            Arc::new(ReqwestHttpChecker::new()),
        )
    }

    pub fn with_backend(backend: Arc<dyn DockerBackend>, http: Arc<dyn HttpChecker>) -> Self {
        Self {
            backend,
            http,
            state: Arc::new(Mutex::new(RuntimeState::default())),
        }
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, RuntimeState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub fn discover(&self, host: &DockerHost) -> Result<DockerDiscovery, String> {
        let engine = self.backend.info(host)?;
        let containers = self.backend.list_containers(host, true)?;
        Ok(DockerDiscovery { engine, containers })
    }

    pub fn discover_hosts(&self, hosts: &[DockerHost]) -> (Vec<DiscoveredContainer>, Vec<String>) {
        let mut entries = Vec::new();
        let mut errors = Vec::new();
        for host in hosts {
            match self.discover(host) {
                Ok(discovery) => {
                    for container in discovery.containers {
                        entries.push(DiscoveredContainer {
                            host: host.clone(),
                            engine_id: discovery.engine.engine_id.clone(),
                            container,
                        });
                    }
                }
                Err(error) => errors.push(error),
            }
        }
        (dedupe_discovered_containers(entries), errors)
    }

    pub fn inspect_reference(
        &self,
        host: &DockerHost,
        selector: &str,
    ) -> Result<DockerContainerDetail, String> {
        self.backend.inspect_container(host, selector)
    }

    pub fn container_snapshot(&self, binding: &DevContainerBinding) -> ContainerSnapshot {
        self.lock_state()
            .containers
            .get(&binding.id)
            .cloned()
            .unwrap_or_else(|| ContainerSnapshot::idle(binding))
    }

    pub fn compose_snapshot(&self, binding: &DevComposeBinding) -> ComposeSnapshot {
        self.lock_state()
            .composes
            .get(&binding.id)
            .cloned()
            .unwrap_or_else(|| ComposeSnapshot::idle(binding))
    }

    pub fn site_snapshot(&self, site: &DevNginxSite) -> NginxSiteSnapshot {
        self.lock_state()
            .sites
            .get(&site.id)
            .map(|instance| instance.snapshot.clone())
            .unwrap_or_else(|| NginxSiteSnapshot::idle(site))
    }

    pub fn view(&self, config: &DevConfig) -> DockerRuntimeView {
        let state = self.lock_state();
        DockerRuntimeView {
            containers: config
                .containers
                .iter()
                .map(|binding| {
                    state
                        .containers
                        .get(&binding.id)
                        .cloned()
                        .unwrap_or_else(|| ContainerSnapshot::idle(binding))
                })
                .collect(),
            compose_projects: config
                .compose_projects
                .iter()
                .map(|binding| {
                    state
                        .composes
                        .get(&binding.id)
                        .cloned()
                        .unwrap_or_else(|| ComposeSnapshot::idle(binding))
                })
                .collect(),
            nginx_sites: config
                .nginx_sites
                .iter()
                .map(|site| {
                    state
                        .sites
                        .get(&site.id)
                        .map(|instance| instance.snapshot.clone())
                        .unwrap_or_else(|| NginxSiteSnapshot::idle(site))
                })
                .collect(),
        }
    }

    fn record_container_failure(
        &self,
        binding: &DevContainerBinding,
        message: &str,
    ) -> ContainerSnapshot {
        let mut state = self.lock_state();
        let snapshot = ContainerSnapshot {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Failed,
            owned: false,
            running: false,
            message: message.to_string(),
            engine_id: state
                .containers
                .get(&binding.id)
                .and_then(|snapshot| snapshot.engine_id.clone()),
            container_id: binding.container_id.clone(),
            container_name: binding.container_name.clone(),
        };
        state
            .containers
            .insert(binding.id.clone(), snapshot.clone());
        snapshot
    }

    fn record_compose_failure(
        &self,
        binding: &DevComposeBinding,
        message: &str,
    ) -> ComposeSnapshot {
        let mut state = self.lock_state();
        let snapshot = ComposeSnapshot {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Failed,
            message: message.to_string(),
            project_name: state
                .composes
                .get(&binding.id)
                .and_then(|snapshot| snapshot.project_name.clone()),
            running_count: 0,
            total_count: 0,
            owned_container_ids: state
                .compose_ownership
                .get(&binding.id)
                .map(|ownership| {
                    ownership
                        .containers
                        .iter()
                        .map(|container| container.id.clone())
                        .collect()
                })
                .unwrap_or_default(),
            engine_id: state
                .composes
                .get(&binding.id)
                .and_then(|snapshot| snapshot.engine_id.clone()),
        };
        state.composes.insert(binding.id.clone(), snapshot.clone());
        snapshot
    }

    fn verify_container_identity(
        binding: &DevContainerBinding,
        detail: &DockerContainerDetail,
    ) -> Result<(), String> {
        let expected = binding.container_id.trim();
        if detail.id.eq_ignore_ascii_case(expected) {
            Ok(())
        } else {
            Err(format!(
                "容器身份与绑定不一致：绑定为 {expected}，实际为 {}（容器可能已重建）",
                detail.id
            ))
        }
    }

    fn inspect_binding(
        &self,
        binding: &DevContainerBinding,
    ) -> Result<(DockerEngineInfo, DockerContainerDetail), String> {
        let engine = self.backend.info(&binding.host)?;
        let detail = self
            .backend
            .inspect_container(&binding.host, &binding.container_id)?;
        Self::verify_container_identity(binding, &detail)?;
        Ok((engine, detail))
    }

    fn start_container_internal(
        &self,
        binding: &DevContainerBinding,
    ) -> Result<(DockerContainerDetail, ContainerSnapshot), String> {
        let (engine, mut detail) = self.inspect_binding(binding).map_err(|error| {
            self.record_container_failure(binding, &error);
            error
        })?;
        if !detail.running {
            if let Err(error) = self.backend.start_container(&binding.host, &detail.id) {
                self.record_container_failure(binding, &error);
                return Err(error);
            }
            detail.running = true;
            detail.state = "running".into();
            let mut state = self.lock_state();
            state.container_ownership.insert(
                (engine.engine_id.clone(), detail.id.clone()),
                ContainerOwnership {
                    host: binding.host.clone(),
                    engine_id: engine.engine_id.clone(),
                    container_id: detail.id.clone(),
                },
            );
            let snapshot = ContainerSnapshot {
                binding_id: binding.id.clone(),
                phase: DockerPhase::Running,
                owned: true,
                running: true,
                message: "已启动容器（未删除容器）".into(),
                engine_id: Some(engine.engine_id.clone()),
                container_id: detail.id.clone(),
                container_name: if detail.name.is_empty() {
                    binding.container_name.clone()
                } else {
                    detail.name.clone()
                },
            };
            state
                .containers
                .insert(binding.id.clone(), snapshot.clone());
            return Ok((detail, snapshot));
        }
        let mut state = self.lock_state();
        let owned = state
            .container_ownership
            .contains_key(&(engine.engine_id.clone(), detail.id.clone()));
        let snapshot = ContainerSnapshot {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Running,
            owned,
            running: true,
            message: if owned {
                "运行中（由本应用启动）".into()
            } else {
                "运行中（复用已有实例）".into()
            },
            engine_id: Some(engine.engine_id.clone()),
            container_id: detail.id.clone(),
            container_name: if detail.name.is_empty() {
                binding.container_name.clone()
            } else {
                detail.name.clone()
            },
        };
        state
            .containers
            .insert(binding.id.clone(), snapshot.clone());
        Ok((detail, snapshot))
    }

    pub fn start_container(
        &self,
        binding: &DevContainerBinding,
    ) -> Result<ContainerSnapshot, String> {
        self.start_container_internal(binding)
            .map(|(_, snapshot)| snapshot)
    }

    pub fn refresh_container(
        &self,
        binding: &DevContainerBinding,
    ) -> Result<ContainerSnapshot, String> {
        let (engine, detail) = self.inspect_binding(binding).map_err(|error| {
            self.record_container_failure(binding, &error);
            error
        })?;
        let mut state = self.lock_state();
        if !detail.running {
            state
                .container_ownership
                .remove(&(engine.engine_id.clone(), detail.id.clone()));
        }
        let owned = detail.running
            && state
                .container_ownership
                .contains_key(&(engine.engine_id.clone(), detail.id.clone()));
        let snapshot = ContainerSnapshot {
            binding_id: binding.id.clone(),
            phase: if detail.running {
                DockerPhase::Running
            } else {
                DockerPhase::Stopped
            },
            owned,
            running: detail.running,
            message: if detail.running {
                if owned {
                    "运行中（由本应用启动）".into()
                } else {
                    "运行中（复用已有实例）".into()
                }
            } else {
                "已停止".into()
            },
            engine_id: Some(engine.engine_id.clone()),
            container_id: detail.id.clone(),
            container_name: if detail.name.is_empty() {
                binding.container_name.clone()
            } else {
                detail.name.clone()
            },
        };
        state
            .containers
            .insert(binding.id.clone(), snapshot.clone());
        Ok(snapshot)
    }

    fn active_sites_referencing_container(&self, state: &RuntimeState, binding_id: &str) -> usize {
        state
            .sites
            .values()
            .filter(|instance| {
                instance.snapshot.active && instance.container_binding_id == binding_id.trim()
            })
            .count()
    }

    fn active_sites_referencing_compose(&self, state: &RuntimeState, binding_id: &str) -> usize {
        state
            .sites
            .values()
            .filter(|instance| {
                instance.snapshot.active && instance.compose_binding_id == binding_id.trim()
            })
            .count()
    }

    fn stop_container_owned(
        &self,
        binding: &DevContainerBinding,
        check_site_refs: bool,
    ) -> Result<(ContainerSnapshot, bool), String> {
        if check_site_refs {
            let state = self.lock_state();
            let refs = self.active_sites_referencing_container(&state, &binding.id);
            if refs > 0 {
                let mut snapshot = state
                    .containers
                    .get(&binding.id)
                    .cloned()
                    .unwrap_or_else(|| ContainerSnapshot::idle(binding));
                snapshot.message = format!(
                    "仍有 {refs} 个已启用的 Nginx 站点引用该容器，未停止容器；请先释放站点引用"
                );
                drop(state);
                self.lock_state()
                    .containers
                    .insert(binding.id.clone(), snapshot.clone());
                return Ok((snapshot, false));
            }
        }
        let (engine, detail) = self.inspect_binding(binding).map_err(|error| {
            self.record_container_failure(binding, &error);
            error
        })?;
        let key = (engine.engine_id.clone(), detail.id.clone());
        let (owned, engine_changed) = {
            let state = self.lock_state();
            let owned = state.container_ownership.contains_key(&key);
            let engine_changed =
                state
                    .container_ownership
                    .keys()
                    .any(|(engine_id, container_id)| {
                        container_id == &detail.id && engine_id != &engine.engine_id
                    });
            (owned, engine_changed)
        };
        let mut state = self.lock_state();
        if !detail.running {
            state.container_ownership.remove(&key);
            let snapshot = ContainerSnapshot {
                binding_id: binding.id.clone(),
                phase: DockerPhase::Stopped,
                owned: false,
                running: false,
                message: "容器已处于停止状态".into(),
                engine_id: Some(engine.engine_id.clone()),
                container_id: detail.id.clone(),
                container_name: detail.name.clone(),
            };
            state
                .containers
                .insert(binding.id.clone(), snapshot.clone());
            return Ok((snapshot, false));
        }
        if !owned {
            let snapshot = ContainerSnapshot {
                binding_id: binding.id.clone(),
                phase: DockerPhase::Running,
                owned: false,
                running: true,
                message: if engine_changed {
                    "Docker 引擎身份已变化，未停止容器".into()
                } else {
                    "容器不是由本次 BackSwitch 会话启动，保持运行（未停止）".into()
                },
                engine_id: Some(engine.engine_id.clone()),
                container_id: detail.id.clone(),
                container_name: detail.name.clone(),
            };
            state
                .containers
                .insert(binding.id.clone(), snapshot.clone());
            return Ok((snapshot, false));
        }
        drop(state);
        if let Err(error) = self.backend.stop_container(&binding.host, &detail.id) {
            self.record_container_failure(binding, &error);
            return Err(error);
        }
        let mut state = self.lock_state();
        state.container_ownership.remove(&key);
        let snapshot = ContainerSnapshot {
            binding_id: binding.id.clone(),
            phase: DockerPhase::Stopped,
            owned: false,
            running: false,
            message: "已停止容器（未删除容器）".into(),
            engine_id: Some(engine.engine_id.clone()),
            container_id: detail.id.clone(),
            container_name: detail.name.clone(),
        };
        state
            .containers
            .insert(binding.id.clone(), snapshot.clone());
        Ok((snapshot, true))
    }

    pub fn stop_container(
        &self,
        binding: &DevContainerBinding,
    ) -> Result<ContainerSnapshot, String> {
        self.stop_container_owned(binding, true)
            .map(|(snapshot, _)| snapshot)
    }

    pub fn nginx_exec(
        &self,
        binding: &DevContainerBinding,
        operation: &str,
    ) -> Result<String, String> {
        if !matches!(operation, "config" | "test" | "reload") {
            return Err("不支持的 Nginx 容器操作".into());
        }
        let (_engine, detail) = self.inspect_binding(binding)?;
        if !detail.running {
            let name = if detail.name.is_empty() {
                binding.container_name.as_str()
            } else {
                detail.name.as_str()
            };
            return Err(format!(
                "容器「{name}」未运行，无法执行 Nginx 配置检查或重载"
            ));
        }
        self.backend
            .exec_nginx(&binding.host, &detail.id, operation)
    }

    pub fn container_logs(&self, binding: &DevContainerBinding) -> Result<String, String> {
        let (_engine, detail) = self.inspect_binding(binding)?;
        self.backend
            .container_logs(&binding.host, &detail.id, LOG_TAIL)
    }

    pub fn container_binding_in_use(&self, binding_id: &str) -> Option<String> {
        let state = self.lock_state();
        let refs = self.active_sites_referencing_container(&state, binding_id);
        if refs > 0 {
            return Some(format!("仍有 {refs} 个已启用的 Nginx 站点引用该容器绑定"));
        }
        if let Some(snapshot) = state.containers.get(binding_id) {
            if snapshot.owned && snapshot.phase == DockerPhase::Running {
                return Some("容器正由本应用托管运行，请先停止后再删除绑定".into());
            }
        }
        None
    }

    fn raw_compose_spec(binding: &DevComposeBinding) -> ComposeSpec {
        ComposeSpec {
            host: binding.host.clone(),
            working_dir: binding.working_dir.trim().to_string(),
            compose_file: binding.compose_file.trim().to_string(),
            project_name: binding.project_name.trim().to_string(),
            profiles: binding.profiles.clone(),
            env_files: binding.env_files.clone(),
        }
    }

    fn compose_spec_with_project(binding: &DevComposeBinding, project_name: &str) -> ComposeSpec {
        let mut spec = Self::raw_compose_spec(binding);
        spec.project_name = project_name.to_string();
        spec
    }

    fn resolve_compose_config(
        &self,
        binding: &DevComposeBinding,
    ) -> Result<(DockerEngineInfo, ComposeSpec, ComposeConfigInfo), String> {
        let engine = self.backend.info(&binding.host)?;
        let mut spec = Self::raw_compose_spec(binding);
        let config = self.backend.compose_config(&spec)?;
        let project_name = config.project_name.trim();
        if project_name.is_empty() {
            return Err("Compose 配置未解析出项目名称".into());
        }
        spec.project_name = project_name.to_string();
        Ok((engine, spec, config))
    }

    fn effective_services(
        binding: &DevComposeBinding,
        configured: &[String],
    ) -> Result<Vec<String>, String> {
        if binding.services.is_empty() {
            if configured.is_empty() {
                return Err("Compose 配置未包含可启动的服务".into());
            }
            return Ok(configured.to_vec());
        }
        for service in &binding.services {
            if !configured.iter().any(|candidate| candidate == service) {
                return Err(format!("Compose 服务「{service}」不在当前配置中"));
            }
        }
        Ok(binding.services.clone())
    }

    fn compose_plan_internal(
        &self,
        binding: &DevComposeBinding,
    ) -> Result<
        (
            DockerEngineInfo,
            ComposeSpec,
            Vec<String>,
            ComposeStartPlan,
            Vec<ComposeContainer>,
        ),
        String,
    > {
        let (engine, spec, config) = self.resolve_compose_config(binding)?;
        let effective = Self::effective_services(binding, &config.services)?;
        let containers = self.backend.compose_ps(&spec)?;
        let services = effective
            .iter()
            .map(|service| {
                let matching: Vec<&ComposeContainer> = containers
                    .iter()
                    .filter(|container| &container.service == service)
                    .collect();
                let action = if matching.iter().any(|container| container.running) {
                    ComposeServiceAction::ReuseRunning
                } else if !matching.is_empty() {
                    ComposeServiceAction::StartExisting
                } else {
                    ComposeServiceAction::Create
                };
                ComposeServicePlan {
                    service: service.clone(),
                    action,
                    existing_state: matching.first().map(|container| container.state.clone()),
                }
            })
            .collect::<Vec<_>>();
        let needs_confirmation = services
            .iter()
            .any(|service| service.action == ComposeServiceAction::Create);
        let plan = ComposeStartPlan {
            project_name: spec.project_name.clone(),
            services,
            needs_confirmation,
        };
        Ok((engine, spec, effective, plan, containers))
    }

    pub fn compose_plan(&self, binding: &DevComposeBinding) -> Result<ComposeStartPlan, String> {
        self.compose_plan_internal(binding)
            .map(|(_, _, _, plan, _)| plan)
            .map_err(|error| {
                self.record_compose_failure(binding, &error);
                error
            })
    }

    pub fn refresh_compose(&self, binding: &DevComposeBinding) -> Result<ComposeSnapshot, String> {
        let (engine, spec, _config) = self.resolve_compose_config(binding).map_err(|error| {
            self.record_compose_failure(binding, &error);
            error
        })?;
        let containers = self.backend.compose_ps(&spec).map_err(|error| {
            self.record_compose_failure(binding, &error);
            error
        })?;
        let running = containers
            .iter()
            .filter(|container| container.running)
            .count();
        let total = containers.len();
        let mut state = self.lock_state();
        let owned: Vec<String> = state
            .compose_ownership
            .get(&binding.id)
            .filter(|ownership| ownership.engine_id == engine.engine_id)
            .map(|ownership| {
                ownership
                    .containers
                    .iter()
                    .map(|container| container.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let snapshot = ComposeSnapshot {
            binding_id: binding.id.clone(),
            phase: if running > 0 {
                DockerPhase::Running
            } else {
                DockerPhase::Stopped
            },
            message: if total == 0 {
                "尚未创建或启动容器".into()
            } else {
                format!("运行 {running}/{total} 个容器")
            },
            project_name: Some(spec.project_name.clone()),
            running_count: running,
            total_count: total,
            owned_container_ids: owned,
            engine_id: Some(engine.engine_id.clone()),
        };
        state.composes.insert(binding.id.clone(), snapshot.clone());
        Ok(snapshot)
    }

    pub fn start_compose(
        &self,
        binding: &DevComposeBinding,
        confirm_create: bool,
    ) -> Result<ComposeStartOutcome, String> {
        let (engine, spec, effective, plan, before) =
            self.compose_plan_internal(binding).map_err(|error| {
                self.record_compose_failure(binding, &error);
                error
            })?;
        if plan.needs_confirmation && !confirm_create {
            return Ok(ComposeStartOutcome::NeedsConfirmation(plan));
        }
        let services_arg = if binding.services.is_empty() {
            Vec::new()
        } else {
            effective
        };
        if let Err(error) = self.backend.compose_up(&spec, &services_arg) {
            self.record_compose_failure(binding, &error);
            return Err(error);
        }
        let after = self.backend.compose_ps(&spec).map_err(|error| {
            self.record_compose_failure(binding, &error);
            error
        })?;
        let before_running: HashSet<String> = before
            .iter()
            .filter(|container| container.running)
            .map(|container| container.id.clone())
            .collect();
        let mut state = self.lock_state();
        let previous_owned: HashSet<String> = state
            .compose_ownership
            .get(&binding.id)
            .filter(|ownership| ownership.engine_id == engine.engine_id)
            .map(|ownership| {
                ownership
                    .containers
                    .iter()
                    .map(|container| container.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let owned: Vec<OwnedComposeContainer> = after
            .iter()
            .filter(|container| {
                !before_running.contains(&container.id) || previous_owned.contains(&container.id)
            })
            .map(|container| OwnedComposeContainer {
                id: container.id.clone(),
            })
            .collect();
        let reused = after
            .iter()
            .filter(|container| container.running && before_running.contains(&container.id))
            .count();
        let running = after.iter().filter(|container| container.running).count();
        let total = after.len();
        let owned_ids: Vec<String> = owned.iter().map(|container| container.id.clone()).collect();
        if owned.is_empty() {
            state.compose_ownership.remove(&binding.id);
        } else {
            state.compose_ownership.insert(
                binding.id.clone(),
                ComposeOwnership {
                    host: binding.host.clone(),
                    engine_id: engine.engine_id.clone(),
                    project_name: spec.project_name.clone(),
                    containers: owned.clone(),
                },
            );
        }
        let snapshot = ComposeSnapshot {
            binding_id: binding.id.clone(),
            phase: if running > 0 {
                DockerPhase::Running
            } else if total == 0 {
                DockerPhase::Failed
            } else {
                DockerPhase::Failed
            },
            message: if total == 0 {
                "Compose 启动后未发现容器".into()
            } else if running == 0 {
                format!("Compose 已执行，但 {total} 个容器均未运行")
            } else {
                format!(
                    "运行 {running}/{total} 个容器；本次启动/创建 {} 个，复用 {reused} 个",
                    owned.len()
                )
            },
            project_name: Some(spec.project_name.clone()),
            running_count: running,
            total_count: total,
            owned_container_ids: owned_ids,
            engine_id: Some(engine.engine_id.clone()),
        };
        state.composes.insert(binding.id.clone(), snapshot.clone());
        Ok(ComposeStartOutcome::Started(snapshot))
    }

    pub fn stop_compose(&self, binding: &DevComposeBinding) -> Result<ComposeSnapshot, String> {
        self.stop_compose_internal(binding, true)
    }

    fn stop_compose_internal(
        &self,
        binding: &DevComposeBinding,
        check_site_refs: bool,
    ) -> Result<ComposeSnapshot, String> {
        if check_site_refs {
            let state = self.lock_state();
            let refs = self.active_sites_referencing_compose(&state, &binding.id);
            if refs > 0 {
                let mut snapshot = state
                    .composes
                    .get(&binding.id)
                    .cloned()
                    .unwrap_or_else(|| ComposeSnapshot::idle(binding));
                snapshot.message = format!(
                    "仍有 {refs} 个已启用的 Nginx 站点引用该 Compose 项目，未停止容器；请先释放站点引用"
                );
                drop(state);
                self.lock_state()
                    .composes
                    .insert(binding.id.clone(), snapshot.clone());
                return Ok(snapshot);
            }
        }
        let ownership = self
            .lock_state()
            .compose_ownership
            .get(&binding.id)
            .cloned();
        let Some(ownership) = ownership else {
            let mut snapshot = self
                .refresh_compose(binding)
                .unwrap_or_else(|_| ComposeSnapshot::idle(binding));
            snapshot.message =
                "没有本次会话启动记录的 Compose 容器，未停止任何服务（未执行 down）".into();
            self.lock_state()
                .composes
                .insert(binding.id.clone(), snapshot.clone());
            return Ok(snapshot);
        };
        let engine = self.backend.info(&binding.host).map_err(|error| {
            self.record_compose_failure(binding, &error);
            error
        })?;
        if engine.engine_id != ownership.engine_id {
            let mut snapshot = self
                .lock_state()
                .composes
                .get(&binding.id)
                .cloned()
                .unwrap_or_else(|| ComposeSnapshot::idle(binding));
            snapshot.message = "Docker 引擎身份已变化，未停止任何 Compose 容器；请重新核对".into();
            self.lock_state()
                .composes
                .insert(binding.id.clone(), snapshot.clone());
            return Ok(snapshot);
        }
        let mut stopped = 0usize;
        let mut skipped = 0usize;
        for owned in &ownership.containers {
            match self.backend.inspect_container(&binding.host, &owned.id) {
                Ok(detail) if detail.id.eq_ignore_ascii_case(&owned.id) && detail.running => {
                    if let Err(error) = self.backend.stop_container(&binding.host, &owned.id) {
                        self.record_compose_failure(binding, &error);
                        return Err(error);
                    }
                    stopped += 1;
                }
                Ok(detail) if detail.id.eq_ignore_ascii_case(&owned.id) => {}
                Ok(_) => skipped += 1,
                Err(error) if error.contains("未找到容器") => skipped += 1,
                Err(error) => {
                    self.record_compose_failure(binding, &error);
                    return Err(error);
                }
            }
        }
        {
            let mut state = self.lock_state();
            state.compose_ownership.remove(&binding.id);
        }
        let spec = Self::compose_spec_with_project(binding, &ownership.project_name);
        let containers = self.backend.compose_ps(&spec).unwrap_or_default();
        let running = containers
            .iter()
            .filter(|container| container.running)
            .count();
        let total = containers.len();
        let mut message = format!("已停止本会话启动的 {stopped} 个容器（未执行 down，未删除容器）");
        if skipped > 0 {
            message.push_str(&format!("；{skipped} 个容器因身份变化或已不存在未处理"));
        }
        if running > 0 {
            message.push_str(&format!("；仍有 {running} 个外部/复用容器运行"));
        }
        let snapshot = ComposeSnapshot {
            binding_id: binding.id.clone(),
            phase: if running > 0 {
                DockerPhase::Running
            } else {
                DockerPhase::Stopped
            },
            message,
            project_name: Some(ownership.project_name.clone()),
            running_count: running,
            total_count: total,
            owned_container_ids: Vec::new(),
            engine_id: Some(engine.engine_id.clone()),
        };
        self.lock_state()
            .composes
            .insert(binding.id.clone(), snapshot.clone());
        Ok(snapshot)
    }

    pub fn compose_logs(&self, binding: &DevComposeBinding) -> Result<String, String> {
        let (_engine, spec, _config) = self.resolve_compose_config(binding)?;
        let services = if binding.services.is_empty() {
            Vec::new()
        } else {
            let configured = self.backend.compose_config(&spec)?.services;
            Self::effective_services(binding, &configured)?
        };
        self.backend.compose_logs(&spec, &services, LOG_TAIL)
    }

    pub fn compose_binding_in_use(&self, binding_id: &str) -> Option<String> {
        let state = self.lock_state();
        let refs = self.active_sites_referencing_compose(&state, binding_id);
        if refs > 0 {
            return Some(format!(
                "仍有 {refs} 个已启用的 Nginx 站点引用该 Compose 项目"
            ));
        }
        if state.compose_ownership.contains_key(binding_id) {
            return Some("Compose 容器正由本应用托管运行，请先停止后再删除绑定".into());
        }
        None
    }

    fn build_site_report(
        container_running: bool,
        upstream: Option<HttpProbe>,
        site: Option<HttpProbe>,
        published_ports: Vec<String>,
        mounts: Vec<String>,
    ) -> SiteCheckReport {
        let mut ready = false;
        let message;
        if let Some(upstream) = &upstream {
            if !upstream.ok {
                return SiteCheckReport {
                    ready: false,
                    container_running,
                    upstream: Some(upstream.clone()),
                    site,
                    message: format!("上游不可用：{}", upstream.description()),
                    published_ports,
                    mounts,
                    checked_unix_ms: now_unix_ms(),
                };
            }
        }
        match &site {
            Some(probe) if container_running => {
                if probe.ok {
                    ready = true;
                    message = if upstream.is_some() {
                        "上游与站点均正常，站点可用（容器运行中）".into()
                    } else {
                        "站点可用（容器运行中）".into()
                    };
                } else {
                    message = if upstream.as_ref().is_some_and(|probe| probe.ok) {
                        format!(
                            "容器运行中，站点不可用：{}（上游检查正常）",
                            probe.description()
                        )
                    } else {
                        format!("容器运行中，站点不可用：{}", probe.description())
                    };
                }
            }
            Some(probe) if probe.ok => {
                ready = true;
                message = "站点可访问，但绑定的容器未运行，请核对容器状态".into();
            }
            Some(probe) => {
                message = format!("容器未运行，站点不可用：{}", probe.description());
            }
            None => {
                message = if container_running {
                    "容器运行中，站点未检查".into()
                } else {
                    "容器未运行，站点不可用".into()
                };
            }
        }
        SiteCheckReport {
            ready,
            container_running,
            upstream,
            site,
            message,
            published_ports,
            mounts,
            checked_unix_ms: now_unix_ms(),
        }
    }

    fn port_strings(detail: &DockerContainerDetail) -> Vec<String> {
        detail
            .ports
            .iter()
            .map(DockerPublishedPort::display)
            .collect()
    }

    async fn probe_http(&self, url: &str) -> HttpProbe {
        self.http.probe(url.trim()).await
    }

    async fn probe_upstream(
        &self,
        site: &DevNginxSite,
        upstream_task_running: Option<bool>,
    ) -> HttpProbe {
        let url = site.upstream_url.trim();
        if !site.upstream_project_id.trim().is_empty() || !site.upstream_task_id.trim().is_empty() {
            if !upstream_task_running.unwrap_or(false) {
                return HttpProbe {
                    url: url.to_string(),
                    ok: false,
                    status: None,
                    error: Some("绑定的上游任务未运行".into()),
                };
            }
        }
        self.probe_http(url).await
    }

    async fn check_site_inner(
        &self,
        site: &DevNginxSite,
        container: Option<&DevContainerBinding>,
        compose: Option<&DevComposeBinding>,
        upstream_task_running: Option<bool>,
    ) -> Result<SiteCheckReport, String> {
        match site.mode {
            NginxMode::ReverseProxy => {
                let upstream = self.probe_upstream(site, upstream_task_running).await;
                let (container_running, ports, mounts) = if let Some(binding) = container {
                    match self.inspect_binding(binding) {
                        Ok((_engine, detail)) => (
                            detail.running,
                            Self::port_strings(&detail),
                            detail.mounts.clone(),
                        ),
                        Err(_) => (false, Vec::new(), Vec::new()),
                    }
                } else {
                    (false, Vec::new(), Vec::new())
                };
                if !upstream.ok {
                    return Ok(Self::build_site_report(
                        container_running,
                        Some(upstream),
                        None,
                        ports,
                        mounts,
                    ));
                }
                let binding = container.ok_or("反向代理站点缺少 Nginx 容器绑定")?;
                let (_engine, detail) = self.inspect_binding(binding)?;
                let site_probe = self.probe_http(&site.site_url).await;
                Ok(Self::build_site_report(
                    detail.running,
                    Some(upstream),
                    Some(site_probe),
                    Self::port_strings(&detail),
                    detail.mounts.clone(),
                ))
            }
            NginxMode::SharedContainer | NginxMode::IndependentContainer => {
                let binding = container.ok_or("Nginx 站点缺少容器绑定")?;
                let (_engine, detail) = self.inspect_binding(binding)?;
                let site_probe = self.probe_http(&site.site_url).await;
                Ok(Self::build_site_report(
                    detail.running,
                    None,
                    Some(site_probe),
                    Self::port_strings(&detail),
                    detail.mounts.clone(),
                ))
            }
            NginxMode::Compose => {
                let binding = compose.ok_or("Compose 站点缺少 Compose 项目绑定")?;
                let (_engine, spec, _config) = self.resolve_compose_config(binding)?;
                let containers = self.backend.compose_ps(&spec)?;
                let running = containers
                    .iter()
                    .filter(|container| container.running)
                    .count();
                let mut ports: Vec<String> = containers
                    .iter()
                    .filter(|container| !container.ports.trim().is_empty())
                    .map(|container| container.ports.clone())
                    .collect();
                ports.sort();
                ports.dedup();
                let site_probe = self.probe_http(&site.site_url).await;
                Ok(Self::build_site_report(
                    running > 0,
                    None,
                    Some(site_probe),
                    ports,
                    Vec::new(),
                ))
            }
        }
    }

    fn store_site_snapshot(&self, site: &DevNginxSite, snapshot: NginxSiteSnapshot) {
        self.lock_state().sites.insert(
            site.id.clone(),
            SiteInstance {
                snapshot,
                mode: site.mode,
                container_binding_id: site.container_binding_id.trim().to_string(),
                compose_binding_id: site.compose_binding_id.trim().to_string(),
            },
        );
    }

    fn record_site_failure(&self, site: &DevNginxSite, message: &str) -> NginxSiteSnapshot {
        let snapshot = NginxSiteSnapshot {
            site_id: site.id.clone(),
            active: false,
            phase: DockerPhase::Failed,
            ready: false,
            message: message.to_string(),
            report: None,
        };
        self.store_site_snapshot(site, snapshot.clone());
        snapshot
    }

    pub async fn start_site(
        &self,
        site: &DevNginxSite,
        container: Option<&DevContainerBinding>,
        compose: Option<&DevComposeBinding>,
        upstream_task_running: Option<bool>,
        confirm_compose_create: bool,
    ) -> Result<SiteStartOutcome, String> {
        match site.mode {
            NginxMode::ReverseProxy => {
                let upstream = self.probe_upstream(site, upstream_task_running).await;
                if !upstream.ok {
                    let (container_running, ports, mounts) = if let Some(binding) = container {
                        match self.inspect_binding(binding) {
                            Ok((_engine, detail)) => (
                                detail.running,
                                Self::port_strings(&detail),
                                detail.mounts.clone(),
                            ),
                            Err(_) => (false, Vec::new(), Vec::new()),
                        }
                    } else {
                        (false, Vec::new(), Vec::new())
                    };
                    let report = Self::build_site_report(
                        container_running,
                        Some(upstream),
                        None,
                        ports,
                        mounts,
                    );
                    let snapshot = NginxSiteSnapshot {
                        site_id: site.id.clone(),
                        active: false,
                        phase: DockerPhase::Failed,
                        ready: false,
                        message: report.message.clone(),
                        report: Some(report),
                    };
                    self.store_site_snapshot(site, snapshot.clone());
                    return Ok(SiteStartOutcome::Started(snapshot));
                }
                let binding = container.ok_or("反向代理站点缺少 Nginx 容器绑定")?;
                let (detail, _container_snapshot) =
                    self.start_container_internal(binding).map_err(|error| {
                        let _ = self.record_site_failure(site, &error);
                        error
                    })?;
                let site_probe = self.probe_http(&site.site_url).await;
                let report = Self::build_site_report(
                    detail.running,
                    Some(upstream),
                    Some(site_probe),
                    Self::port_strings(&detail),
                    detail.mounts.clone(),
                );
                let snapshot = NginxSiteSnapshot {
                    site_id: site.id.clone(),
                    active: true,
                    phase: if detail.running {
                        DockerPhase::Running
                    } else {
                        DockerPhase::Failed
                    },
                    ready: report.ready,
                    message: report.message.clone(),
                    report: Some(report),
                };
                self.store_site_snapshot(site, snapshot.clone());
                Ok(SiteStartOutcome::Started(snapshot))
            }
            NginxMode::SharedContainer | NginxMode::IndependentContainer => {
                let binding = container.ok_or("Nginx 站点缺少容器绑定")?;
                let (detail, _container_snapshot) =
                    self.start_container_internal(binding).map_err(|error| {
                        let _ = self.record_site_failure(site, &error);
                        error
                    })?;
                let site_probe = self.probe_http(&site.site_url).await;
                let report = Self::build_site_report(
                    detail.running,
                    None,
                    Some(site_probe),
                    Self::port_strings(&detail),
                    detail.mounts.clone(),
                );
                let snapshot = NginxSiteSnapshot {
                    site_id: site.id.clone(),
                    active: true,
                    phase: if detail.running {
                        DockerPhase::Running
                    } else {
                        DockerPhase::Failed
                    },
                    ready: report.ready,
                    message: report.message.clone(),
                    report: Some(report),
                };
                self.store_site_snapshot(site, snapshot.clone());
                Ok(SiteStartOutcome::Started(snapshot))
            }
            NginxMode::Compose => {
                let compose = compose.ok_or("Compose 站点缺少 Compose 项目绑定")?;
                match self.start_compose(compose, confirm_compose_create)? {
                    ComposeStartOutcome::NeedsConfirmation(plan) => {
                        Ok(SiteStartOutcome::NeedsComposeConfirmation { plan })
                    }
                    ComposeStartOutcome::Started(compose_snapshot) => {
                        let container_running = compose_snapshot.running_count > 0;
                        let site_probe = self.probe_http(&site.site_url).await;
                        let report = Self::build_site_report(
                            container_running,
                            None,
                            Some(site_probe),
                            Vec::new(),
                            Vec::new(),
                        );
                        let snapshot = NginxSiteSnapshot {
                            site_id: site.id.clone(),
                            active: true,
                            phase: if container_running {
                                DockerPhase::Running
                            } else {
                                DockerPhase::Failed
                            },
                            ready: report.ready,
                            message: report.message.clone(),
                            report: Some(report),
                        };
                        self.store_site_snapshot(site, snapshot.clone());
                        Ok(SiteStartOutcome::Started(snapshot))
                    }
                }
            }
        }
    }

    pub async fn check_site(
        &self,
        site: &DevNginxSite,
        container: Option<&DevContainerBinding>,
        compose: Option<&DevComposeBinding>,
        upstream_task_running: Option<bool>,
    ) -> Result<NginxSiteSnapshot, String> {
        let report = self
            .check_site_inner(site, container, compose, upstream_task_running)
            .await
            .map_err(|error| {
                let _ = self.record_site_failure(site, &error);
                error
            })?;
        let mut state = self.lock_state();
        let (was_active, mode, container_binding_id, compose_binding_id) = state
            .sites
            .get(&site.id)
            .map(|instance| {
                (
                    instance.snapshot.active,
                    instance.mode,
                    instance.container_binding_id.clone(),
                    instance.compose_binding_id.clone(),
                )
            })
            .unwrap_or((
                false,
                site.mode,
                site.container_binding_id.trim().to_string(),
                site.compose_binding_id.trim().to_string(),
            ));
        let mut snapshot = state
            .sites
            .get(&site.id)
            .map(|instance| instance.snapshot.clone())
            .unwrap_or_else(|| NginxSiteSnapshot::idle(site));
        snapshot.ready = report.ready;
        snapshot.message = report.message.clone();
        snapshot.report = Some(report);
        if !was_active {
            snapshot.phase = DockerPhase::Stopped;
        }
        state.sites.insert(
            site.id.clone(),
            SiteInstance {
                snapshot: snapshot.clone(),
                mode,
                container_binding_id,
                compose_binding_id,
            },
        );
        Ok(snapshot)
    }

    pub async fn stop_site(
        &self,
        site: &DevNginxSite,
        container: Option<&DevContainerBinding>,
        compose: Option<&DevComposeBinding>,
    ) -> Result<NginxSiteSnapshot, String> {
        let mut previous = self.site_snapshot(site);
        if previous.active == false && previous.phase == DockerPhase::Stopped {
            // Still allow a release operation so stale state can be cleared.
        }
        let container_binding_id = site.container_binding_id.trim().to_string();
        let compose_binding_id = site.compose_binding_id.trim().to_string();
        let mut release_message;
        match site.mode {
            NginxMode::SharedContainer => {
                release_message = "已释放共享 Nginx 引用；共享 Nginx 容器不会自动停止".to_string();
            }
            NginxMode::IndependentContainer | NginxMode::ReverseProxy => {
                let other_refs = {
                    let state = self.lock_state();
                    state
                        .sites
                        .values()
                        .filter(|instance| {
                            instance.snapshot.active
                                && instance.snapshot.site_id != site.id
                                && instance.container_binding_id == container_binding_id
                        })
                        .count()
                };
                if other_refs > 0 {
                    release_message =
                        format!("已释放引用；仍有 {other_refs} 个已启用站点使用该容器，保持运行");
                } else {
                    let binding = container.ok_or("Nginx 站点缺少容器绑定")?;
                    let owned_running = {
                        let state = self.lock_state();
                        state.containers.get(&binding.id).is_some_and(|snapshot| {
                            snapshot.owned && snapshot.phase == DockerPhase::Running
                        })
                    };
                    if !owned_running {
                        release_message =
                            "已释放引用；容器不是由本会话启动或当前已停止，保持运行".to_string();
                    } else {
                        let (container_snapshot, stopped) =
                            self.stop_container_owned(binding, false)?;
                        release_message = if stopped {
                            "已停止站点并停止本应用启动的 Nginx 容器（未删除容器）".to_string()
                        } else {
                            container_snapshot.message
                        };
                    }
                }
            }
            NginxMode::Compose => {
                let other_refs = {
                    let state = self.lock_state();
                    state
                        .sites
                        .values()
                        .filter(|instance| {
                            instance.snapshot.active
                                && instance.snapshot.site_id != site.id
                                && instance.compose_binding_id == compose_binding_id
                        })
                        .count()
                };
                if other_refs > 0 {
                    release_message = format!(
                        "已释放引用；仍有 {other_refs} 个已启用站点使用该 Compose 项目，保持运行"
                    );
                } else {
                    let binding = compose.ok_or("Compose 站点缺少 Compose 项目绑定")?;
                    let snapshot = self.stop_compose_internal(binding, false)?;
                    release_message = snapshot.message;
                }
            }
        }
        previous.active = false;
        previous.phase = DockerPhase::Stopped;
        previous.ready = false;
        previous.message = std::mem::take(&mut release_message);
        self.store_site_snapshot(site, previous.clone());
        Ok(previous)
    }

    pub fn shutdown_owned(&self) -> Result<(), String> {
        let mut errors = Vec::new();
        let (container_ownership, compose_ownership, shared_protected) = {
            let state = self.lock_state();
            let mut protected = HashSet::new();
            for instance in state.sites.values() {
                if instance.mode == NginxMode::SharedContainer {
                    if let Some(container) = state.containers.get(&instance.container_binding_id) {
                        protected.insert(container.container_id.clone());
                    }
                }
            }
            (
                state.container_ownership.clone(),
                state.compose_ownership.clone(),
                protected,
            )
        };
        let mut stopped_containers = HashSet::new();
        for ((engine_id, container_id), ownership) in &container_ownership {
            if shared_protected.contains(container_id) {
                continue;
            }
            match self.backend.stop_container(&ownership.host, container_id) {
                Ok(()) => {
                    stopped_containers.insert((engine_id.clone(), container_id.clone()));
                }
                Err(error) => errors.push(error),
            }
        }
        for (binding_id, ownership) in &compose_ownership {
            for container in &ownership.containers {
                if shared_protected.contains(&container.id) {
                    continue;
                }
                match self.backend.stop_container(&ownership.host, &container.id) {
                    Ok(()) => {
                        stopped_containers
                            .insert((ownership.engine_id.clone(), container.id.clone()));
                    }
                    Err(error) => errors.push(error),
                }
            }
            let _ = binding_id;
        }
        let mut state = self.lock_state();
        for key in stopped_containers {
            state.container_ownership.remove(&key);
        }
        for ownership in state.compose_ownership.values_mut() {
            ownership
                .containers
                .retain(|container| shared_protected.contains(&container.id));
        }
        state
            .compose_ownership
            .retain(|_, ownership| !ownership.containers.is_empty());
        for instance in state.sites.values_mut() {
            if instance.snapshot.active {
                instance.snapshot.active = false;
                instance.snapshot.ready = false;
                instance.snapshot.phase = DockerPhase::Stopped;
                instance.snapshot.message = "应用退出，已释放站点引用".into();
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{DevComposeBinding, DevContainerBinding, DevNginxSite, DockerHost, NginxMode};
    use std::pin::Pin;

    #[derive(Clone)]
    struct FakeContainer {
        id: String,
        name: String,
        image: String,
        running: bool,
        state: String,
        ports: Vec<DockerPublishedPort>,
        mounts: Vec<String>,
        compose_project: Option<String>,
        compose_service: Option<String>,
    }

    impl FakeContainer {
        fn new(id: &str, name: &str) -> Self {
            Self {
                id: id.into(),
                name: name.into(),
                image: "fake:latest".into(),
                running: false,
                state: "exited".into(),
                ports: Vec::new(),
                mounts: Vec::new(),
                compose_project: None,
                compose_service: None,
            }
        }
    }

    struct FakeState {
        engine_id: String,
        context: String,
        containers: Vec<FakeContainer>,
        compose_project_name: String,
        compose_services: Vec<String>,
        compose_containers: Vec<ComposeContainer>,
        calls: Vec<String>,
        next_compose_id: u32,
        fail_info: Option<String>,
        fail_stop: Option<String>,
    }

    impl Default for FakeState {
        fn default() -> Self {
            Self {
                engine_id: "engine-1".into(),
                context: "desktop-linux".into(),
                containers: Vec::new(),
                compose_project_name: "demo".into(),
                compose_services: Vec::new(),
                compose_containers: Vec::new(),
                calls: Vec::new(),
                next_compose_id: 1,
                fail_info: None,
                fail_stop: None,
            }
        }
    }

    struct FakeBackend {
        state: Mutex<FakeState>,
    }

    impl FakeBackend {
        fn with_state(state: FakeState) -> Arc<Self> {
            Arc::new(Self {
                state: Mutex::new(state),
            })
        }

        fn find_container<'a>(
            state: &'a mut FakeState,
            selector: &str,
        ) -> Result<&'a mut FakeContainer, String> {
            state
                .containers
                .iter_mut()
                .find(|container| container.id == selector || container.name == selector)
                .ok_or_else(|| format!("未找到容器：{selector}"))
        }
    }

    impl DockerBackend for FakeBackend {
        fn info(&self, _host: &DockerHost) -> Result<DockerEngineInfo, String> {
            let state = self.state.lock().unwrap();
            if let Some(error) = &state.fail_info {
                return Err(error.clone());
            }
            Ok(DockerEngineInfo {
                context: state.context.clone(),
                engine_id: state.engine_id.clone(),
                name: "fake-engine".into(),
                server_version: "29.0.0".into(),
                os_type: "linux".into(),
            })
        }

        fn list_containers(
            &self,
            _host: &DockerHost,
            _all: bool,
        ) -> Result<Vec<DockerContainerSummary>, String> {
            let state = self.state.lock().unwrap();
            Ok(state
                .containers
                .iter()
                .map(|container| DockerContainerSummary {
                    id: container.id.clone(),
                    name: container.name.clone(),
                    image: container.image.clone(),
                    state: container.state.clone(),
                    status: container.state.clone(),
                    ports: container
                        .ports
                        .iter()
                        .map(DockerPublishedPort::display)
                        .collect::<Vec<_>>()
                        .join(", "),
                    compose_project: container.compose_project.clone(),
                    compose_service: container.compose_service.clone(),
                })
                .collect())
        }

        fn inspect_container(
            &self,
            _host: &DockerHost,
            selector: &str,
        ) -> Result<DockerContainerDetail, String> {
            let mut state = self.state.lock().unwrap();
            let container = Self::find_container(&mut state, selector)?;
            Ok(DockerContainerDetail {
                id: container.id.clone(),
                name: container.name.clone(),
                image: container.image.clone(),
                running: container.running,
                state: container.state.clone(),
                ports: container.ports.clone(),
                mounts: container.mounts.clone(),
                compose_project: container.compose_project.clone(),
                compose_service: container.compose_service.clone(),
            })
        }

        fn start_container(&self, _host: &DockerHost, container_id: &str) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.calls.push(format!("start:{container_id}"));
            let container = Self::find_container(&mut state, container_id)?;
            container.running = true;
            container.state = "running".into();
            if let Some(compose) = state
                .compose_containers
                .iter_mut()
                .find(|container| container.id == container_id)
            {
                compose.running = true;
                compose.state = "running".into();
            }
            Ok(())
        }

        fn stop_container(&self, _host: &DockerHost, container_id: &str) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state.calls.push(format!("stop:{container_id}"));
            if let Some(error) = &state.fail_stop {
                return Err(error.clone());
            }
            let container = Self::find_container(&mut state, container_id)?;
            container.running = false;
            container.state = "exited".into();
            if let Some(compose) = state
                .compose_containers
                .iter_mut()
                .find(|container| container.id == container_id)
            {
                compose.running = false;
                compose.state = "exited".into();
            }
            Ok(())
        }

        fn container_logs(
            &self,
            _host: &DockerHost,
            container_id: &str,
            _tail: u32,
        ) -> Result<String, String> {
            Ok(format!("logs:{container_id}"))
        }

        fn compose_config(&self, spec: &ComposeSpec) -> Result<ComposeConfigInfo, String> {
            let state = self.state.lock().unwrap();
            let project_name = if spec.project_name.trim().is_empty() {
                state.compose_project_name.clone()
            } else {
                spec.project_name.trim().to_string()
            };
            Ok(ComposeConfigInfo {
                project_name,
                services: state.compose_services.clone(),
            })
        }

        fn compose_ps(&self, _spec: &ComposeSpec) -> Result<Vec<ComposeContainer>, String> {
            Ok(self.state.lock().unwrap().compose_containers.clone())
        }

        fn compose_up(&self, _spec: &ComposeSpec, services: &[String]) -> Result<(), String> {
            let mut state = self.state.lock().unwrap();
            state
                .calls
                .push(format!("compose-up:{}", services.join(",")));
            let target: Vec<String> = if services.is_empty() {
                state.compose_services.clone()
            } else {
                services.to_vec()
            };
            for service in target {
                if let Some(existing) = state
                    .compose_containers
                    .iter_mut()
                    .find(|container| container.service == service)
                {
                    existing.running = true;
                    existing.state = "running".into();
                } else {
                    let id = format!("created-{}", state.next_compose_id);
                    state.next_compose_id += 1;
                    state.compose_containers.push(ComposeContainer {
                        id,
                        name: format!("demo-{service}-1"),
                        service,
                        image: "fake:latest".into(),
                        state: "running".into(),
                        running: true,
                        ports: String::new(),
                    });
                }
            }
            let project_name = state.compose_project_name.clone();
            for compose in state.compose_containers.clone() {
                if let Some(existing) = state
                    .containers
                    .iter_mut()
                    .find(|container| container.id == compose.id)
                {
                    existing.running = compose.running;
                    existing.state = compose.state.clone();
                } else {
                    state.containers.push(FakeContainer {
                        id: compose.id.clone(),
                        name: compose.name.clone(),
                        image: compose.image.clone(),
                        running: compose.running,
                        state: compose.state.clone(),
                        ports: Vec::new(),
                        mounts: Vec::new(),
                        compose_project: Some(project_name.clone()),
                        compose_service: Some(compose.service.clone()),
                    });
                }
            }
            Ok(())
        }

        fn compose_logs(
            &self,
            _spec: &ComposeSpec,
            services: &[String],
            _tail: u32,
        ) -> Result<String, String> {
            Ok(format!("compose-logs:{}", services.join(",")))
        }
    }

    #[derive(Default)]
    struct FakeHttp {
        responses: HashMap<String, HttpProbe>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeHttp {
        fn new(responses: Vec<(&str, HttpProbe)>) -> Arc<Self> {
            Arc::new(Self {
                responses: responses
                    .into_iter()
                    .map(|(url, probe)| (url.to_string(), probe))
                    .collect(),
                calls: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl HttpChecker for FakeHttp {
        fn probe<'a>(
            &'a self,
            url: &'a str,
        ) -> Pin<Box<dyn Future<Output = HttpProbe> + Send + 'a>> {
            let probe = self
                .responses
                .get(url)
                .cloned()
                .unwrap_or_else(|| HttpProbe {
                    url: url.to_string(),
                    ok: false,
                    status: None,
                    error: Some("no fake response".into()),
                });
            self.calls.lock().unwrap().push(url.to_string());
            Box::pin(async move { probe })
        }
    }

    fn ok_probe(url: &str) -> HttpProbe {
        HttpProbe {
            url: url.into(),
            ok: true,
            status: Some(200),
            error: None,
        }
    }

    fn status_probe(url: &str, status: u16) -> HttpProbe {
        HttpProbe {
            url: url.into(),
            ok: status < 400,
            status: Some(status),
            error: (status >= 400).then(|| format!("HTTP {status}")),
        }
    }

    fn container_binding(id: &str, container_id: &str) -> DevContainerBinding {
        DevContainerBinding {
            id: id.into(),
            name: format!("binding-{id}"),
            description: String::new(),
            host: DockerHost::Windows,
            container_id: container_id.into(),
            container_name: format!("name-{container_id}"),
        }
    }

    fn compose_binding(id: &str) -> DevComposeBinding {
        DevComposeBinding {
            id: id.into(),
            name: format!("compose-{id}"),
            description: String::new(),
            host: DockerHost::Windows,
            working_dir: "C:\\app".into(),
            compose_file: "compose.yaml".into(),
            project_name: String::new(),
            profiles: Vec::new(),
            env_files: Vec::new(),
            services: Vec::new(),
        }
    }

    fn nginx_site(id: &str, mode: NginxMode) -> DevNginxSite {
        DevNginxSite {
            id: id.into(),
            name: format!("site-{id}"),
            description: String::new(),
            mode,
            container_binding_id: String::new(),
            compose_binding_id: String::new(),
            site_url: "http://site.test/".into(),
            upstream_url: String::new(),
            upstream_project_id: String::new(),
            upstream_task_id: String::new(),
        }
    }

    #[test]
    fn discovery_dedupes_same_engine_and_container_id() {
        let state = FakeState {
            containers: vec![FakeContainer::new("cid-1", "one")],
            ..Default::default()
        };
        let backend = FakeBackend::with_state(state);
        let runtime = DockerRuntime::with_backend(backend, Arc::new(FakeHttp::default()));
        let (containers, errors) = runtime.discover_hosts(&[
            DockerHost::Windows,
            DockerHost::Wsl {
                distro: "Ubuntu".into(),
            },
        ]);
        assert!(errors.is_empty());
        assert_eq!(containers.len(), 1);
        let entries = vec![
            DiscoveredContainer {
                host: DockerHost::Windows,
                engine_id: "e1".into(),
                container: DockerContainerSummary {
                    id: "c1".into(),
                    name: "a".into(),
                    image: "i".into(),
                    state: "running".into(),
                    status: "Up".into(),
                    ports: String::new(),
                    compose_project: None,
                    compose_service: None,
                },
            },
            DiscoveredContainer {
                host: DockerHost::Wsl {
                    distro: "Ubuntu".into(),
                },
                engine_id: "e1".into(),
                container: DockerContainerSummary {
                    id: "c1".into(),
                    name: "a".into(),
                    image: "i".into(),
                    state: "running".into(),
                    status: "Up".into(),
                    ports: String::new(),
                    compose_project: None,
                    compose_service: None,
                },
            },
            DiscoveredContainer {
                host: DockerHost::Windows,
                engine_id: "e2".into(),
                container: DockerContainerSummary {
                    id: "c1".into(),
                    name: "b".into(),
                    image: "i".into(),
                    state: "running".into(),
                    status: "Up".into(),
                    ports: String::new(),
                    compose_project: None,
                    compose_service: None,
                },
            },
        ];
        assert_eq!(dedupe_discovered_containers(entries).len(), 2);
    }

    #[test]
    fn container_reuses_external_and_stops_only_owned_identity() {
        let mut container = FakeContainer::new("cid-1", "app");
        container.running = true;
        container.state = "running".into();
        let backend = FakeBackend::with_state(FakeState {
            containers: vec![container],
            ..Default::default()
        });
        let runtime = DockerRuntime::with_backend(backend.clone(), Arc::new(FakeHttp::default()));
        let binding = container_binding("b1", "cid-1");

        let snapshot = runtime.refresh_container(&binding).unwrap();
        assert_eq!(snapshot.phase, DockerPhase::Running);
        assert!(!snapshot.owned);

        let snapshot = runtime.start_container(&binding).unwrap();
        assert!(snapshot.running);
        assert!(!snapshot.owned);
        assert!(snapshot.message.contains("复用"));

        let snapshot = runtime.stop_container(&binding).unwrap();
        assert!(snapshot.running);
        assert!(snapshot.message.contains("保持运行"));
        assert!(backend.state.lock().unwrap().containers[0].running);
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|call| !call.starts_with("stop:")));

        backend.state.lock().unwrap().containers[0].running = false;
        backend.state.lock().unwrap().containers[0].state = "exited".into();
        let snapshot = runtime.start_container(&binding).unwrap();
        assert!(snapshot.owned);
        assert!(snapshot.running);
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .contains(&"start:cid-1".to_string()));

        let snapshot = runtime.stop_container(&binding).unwrap();
        assert_eq!(snapshot.phase, DockerPhase::Stopped);
        assert!(!backend.state.lock().unwrap().containers[0].running);
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .contains(&"stop:cid-1".to_string()));

        // Engine identity change must prevent stopping an owned container.
        let snapshot = runtime.start_container(&binding).unwrap();
        assert!(snapshot.owned);
        let stop_calls_before = backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call.starts_with("stop:"))
            .count();
        backend.state.lock().unwrap().engine_id = "engine-2".into();
        let snapshot = runtime.stop_container(&binding).unwrap();
        assert!(snapshot.running);
        assert!(snapshot.message.contains("身份") || snapshot.message.contains("未停止"));
        assert!(backend.state.lock().unwrap().containers[0].running);
        assert_eq!(
            backend
                .state
                .lock()
                .unwrap()
                .calls
                .iter()
                .filter(|call| call.starts_with("stop:"))
                .count(),
            stop_calls_before
        );

        // A container recreated under the old selector is rejected by identity check.
        backend.state.lock().unwrap().containers[0].id = "cid-rebuilt".into();
        backend.state.lock().unwrap().engine_id = "engine-1".into();
        let error = runtime.start_container(&binding).unwrap_err();
        assert!(
            error.contains("未找到容器") || error.contains("身份"),
            "{error}"
        );
    }

    #[test]
    fn compose_requires_confirmation_records_ownership_and_stops_only_owned() {
        let mut web = ComposeContainer {
            id: "web-1".into(),
            name: "demo-web-1".into(),
            service: "web".into(),
            image: "web:latest".into(),
            state: "running".into(),
            running: true,
            ports: "8080->80/tcp".into(),
        };
        web.running = true;
        let api = ComposeContainer {
            id: "api-1".into(),
            name: "demo-api-1".into(),
            service: "api".into(),
            image: "api:latest".into(),
            state: "exited".into(),
            running: false,
            ports: String::new(),
        };
        let backend = FakeBackend::with_state(FakeState {
            compose_services: vec!["web".into(), "api".into(), "db".into()],
            compose_containers: vec![web, api],
            ..Default::default()
        });
        let runtime = DockerRuntime::with_backend(backend.clone(), Arc::new(FakeHttp::default()));
        let binding = compose_binding("c1");

        let plan = runtime.compose_plan(&binding).unwrap();
        assert!(plan.needs_confirmation);
        assert_eq!(plan.project_name, "demo");
        assert_eq!(plan.services.len(), 3);
        assert_eq!(plan.services[0].service, "web");
        assert_eq!(plan.services[0].action, ComposeServiceAction::ReuseRunning);
        assert_eq!(plan.services[1].service, "api");
        assert_eq!(plan.services[1].action, ComposeServiceAction::StartExisting);
        assert_eq!(plan.services[2].service, "db");
        assert_eq!(plan.services[2].action, ComposeServiceAction::Create);

        let outcome = runtime.start_compose(&binding, false).unwrap();
        assert!(matches!(outcome, ComposeStartOutcome::NeedsConfirmation(_)));
        assert!(!backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|call| call.starts_with("compose-up:")));

        let snapshot = match runtime.start_compose(&binding, true).unwrap() {
            ComposeStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(snapshot.running_count, 3);
        assert_eq!(snapshot.total_count, 3);
        assert_eq!(snapshot.owned_container_ids.len(), 2);
        assert!(snapshot.owned_container_ids.contains(&"api-1".into()));
        assert!(!snapshot.owned_container_ids.contains(&"web-1".into()));
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|call| call == "compose-up:"));

        let stopped = runtime.stop_compose(&binding).unwrap();
        assert_eq!(stopped.phase, DockerPhase::Running);
        assert_eq!(stopped.running_count, 1);
        assert!(stopped.owned_container_ids.is_empty());
        assert!(stopped.message.contains("已停止"));
        let state = backend.state.lock().unwrap();
        assert!(
            state
                .compose_containers
                .iter()
                .find(|container| container.service == "web")
                .unwrap()
                .running
        );
        assert!(
            !state
                .compose_containers
                .iter()
                .find(|container| container.service == "api")
                .unwrap()
                .running
        );
        assert!(
            !state
                .compose_containers
                .iter()
                .find(|container| container.service == "db")
                .unwrap()
                .running
        );
        assert!(state.calls.iter().all(|call| !call.contains("down")));
        drop(state);

        let stop_calls_before = backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|call| call.starts_with("stop:"))
            .count();
        let again = runtime.stop_compose(&binding).unwrap();
        assert!(again.message.contains("没有本次会话启动记录"));
        assert_eq!(
            backend
                .state
                .lock()
                .unwrap()
                .calls
                .iter()
                .filter(|call| call.starts_with("stop:"))
                .count(),
            stop_calls_before
        );
    }

    #[test]
    fn compose_stop_refuses_engine_change_and_protects_active_site_refs() {
        let backend = FakeBackend::with_state(FakeState {
            compose_services: vec!["web".into()],
            compose_containers: vec![ComposeContainer {
                id: "web-1".into(),
                name: "demo-web-1".into(),
                service: "web".into(),
                image: "web:latest".into(),
                state: "exited".into(),
                running: false,
                ports: String::new(),
            }],
            ..Default::default()
        });
        let runtime = Arc::new(DockerRuntime::with_backend(
            backend.clone(),
            FakeHttp::new(vec![("http://site.test/", ok_probe("http://site.test/"))]),
        ));
        let binding = compose_binding("c1");
        match runtime.start_compose(&binding, true).unwrap() {
            ComposeStartOutcome::Started(snapshot) => {
                assert_eq!(snapshot.owned_container_ids.len(), 1)
            }
            other => panic!("unexpected {other:?}"),
        }
        let site = {
            let mut site = nginx_site("s1", NginxMode::Compose);
            site.compose_binding_id = binding.id.clone();
            site
        };
        let snapshot = match futures_lite_block_on(runtime.start_site(
            &site,
            None,
            Some(&binding),
            None,
            true,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active);
        assert!(snapshot.ready);

        let snapshot = runtime.stop_compose(&binding).unwrap();
        assert!(snapshot.message.contains("引用"));
        assert!(backend.state.lock().unwrap().compose_containers[0].running);

        let mut site2 = nginx_site("s2", NginxMode::Compose);
        site2.compose_binding_id = binding.id.clone();
        let snapshot = match futures_lite_block_on(runtime.start_site(
            &site2,
            None,
            Some(&binding),
            None,
            true,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active);
        let released =
            futures_lite_block_on(runtime.stop_site(&site, None, Some(&binding))).unwrap();
        assert!(released.message.contains("仍有") || released.message.contains("保持运行"));
        assert!(backend.state.lock().unwrap().compose_containers[0].running);
        let stopped =
            futures_lite_block_on(runtime.stop_site(&site2, None, Some(&binding))).unwrap();
        assert!(stopped.message.contains("已停止"));
        assert!(!backend.state.lock().unwrap().compose_containers[0].running);

        // Engine change blocks stopping newly owned compose containers.
        let backend2 = FakeBackend::with_state(FakeState {
            compose_services: vec!["web".into()],
            compose_containers: vec![ComposeContainer {
                id: "web-1".into(),
                name: "demo-web-1".into(),
                service: "web".into(),
                image: "web:latest".into(),
                state: "exited".into(),
                running: false,
                ports: String::new(),
            }],
            ..Default::default()
        });
        let runtime2 = DockerRuntime::with_backend(backend2.clone(), Arc::new(FakeHttp::default()));
        let binding2 = compose_binding("c2");
        let _ = runtime2.start_compose(&binding2, true).unwrap();
        backend2.state.lock().unwrap().engine_id = "engine-changed".into();
        let snapshot = runtime2.stop_compose(&binding2).unwrap();
        assert!(snapshot.message.contains("身份"));
        assert!(backend2.state.lock().unwrap().compose_containers[0].running);
    }

    fn futures_lite_block_on<F: Future>(future: F) -> F::Output {
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => tokio::task::block_in_place(|| handle.block_on(future)),
            Err(_) => tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(future),
        }
    }

    #[test]
    fn shared_nginx_site_releases_without_stopping_and_protects_container_stop() {
        let mut nginx = FakeContainer::new("nginx-1", "nginx");
        nginx.running = true;
        nginx.state = "running".into();
        let backend = FakeBackend::with_state(FakeState {
            containers: vec![nginx],
            ..Default::default()
        });
        let runtime = DockerRuntime::with_backend(
            backend.clone(),
            FakeHttp::new(vec![("http://site.test/", ok_probe("http://site.test/"))]),
        );
        let binding = container_binding("b1", "nginx-1");
        let mut site = nginx_site("s1", NginxMode::SharedContainer);
        site.container_binding_id = binding.id.clone();
        let snapshot =
            futures_lite_block_on(runtime.start_site(&site, Some(&binding), None, None, false))
                .unwrap();
        let snapshot = match snapshot {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active);
        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, DockerPhase::Running);

        let mut second = nginx_site("s2", NginxMode::IndependentContainer);
        second.container_binding_id = binding.id.clone();
        let _ =
            futures_lite_block_on(runtime.start_site(&second, Some(&binding), None, None, false))
                .unwrap();

        let blocked = runtime.stop_container(&binding).unwrap();
        assert!(blocked.running);
        assert!(blocked.message.contains("引用"));
        assert!(backend.state.lock().unwrap().containers[0].running);

        let released =
            futures_lite_block_on(runtime.stop_site(&site, Some(&binding), None)).unwrap();
        assert!(released.message.contains("共享"));
        assert!(backend.state.lock().unwrap().containers[0].running);

        let stopped =
            futures_lite_block_on(runtime.stop_site(&second, Some(&binding), None)).unwrap();
        assert!(stopped.message.contains("保持运行"));
        assert!(backend.state.lock().unwrap().containers[0].running);
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|call| !call.starts_with("stop:")));
    }

    #[test]
    fn independent_site_stops_owned_container_only_for_last_reference() {
        let backend = FakeBackend::with_state(FakeState {
            containers: vec![FakeContainer::new("nginx-1", "nginx")],
            ..Default::default()
        });
        let runtime = Arc::new(DockerRuntime::with_backend(
            backend.clone(),
            FakeHttp::new(vec![("http://site.test/", ok_probe("http://site.test/"))]),
        ));
        let binding = container_binding("b1", "nginx-1");
        let mut first = nginx_site("s1", NginxMode::IndependentContainer);
        first.container_binding_id = binding.id.clone();
        let mut second = nginx_site("s2", NginxMode::IndependentContainer);
        second.container_binding_id = binding.id.clone();
        let snapshot = match futures_lite_block_on(runtime.start_site(
            &first,
            Some(&binding),
            None,
            None,
            false,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active && snapshot.ready);
        let _ =
            futures_lite_block_on(runtime.start_site(&second, Some(&binding), None, None, false))
                .unwrap();
        assert!(backend.state.lock().unwrap().containers[0].running);
        let release_first =
            futures_lite_block_on(runtime.stop_site(&first, Some(&binding), None)).unwrap();
        assert!(
            release_first.message.contains("仍有") || release_first.message.contains("保持运行")
        );
        assert!(backend.state.lock().unwrap().containers[0].running);
        let stop_second =
            futures_lite_block_on(runtime.stop_site(&second, Some(&binding), None)).unwrap();
        assert!(stop_second.message.contains("已停止"));
        assert!(!backend.state.lock().unwrap().containers[0].running);

        // Already running external container is reused and not stopped on site release.
        let backend_external = FakeBackend::with_state(FakeState {
            containers: vec![{
                let mut c = FakeContainer::new("nginx-2", "nginx-external");
                c.running = true;
                c.state = "running".into();
                c
            }],
            ..Default::default()
        });
        let runtime_external = Arc::new(DockerRuntime::with_backend(
            backend_external.clone(),
            FakeHttp::new(vec![("http://site.test/", ok_probe("http://site.test/"))]),
        ));
        let binding2 = container_binding("b2", "nginx-2");
        let mut site = nginx_site("s3", NginxMode::IndependentContainer);
        site.container_binding_id = binding2.id.clone();
        let _ = futures_lite_block_on(runtime_external.start_site(
            &site,
            Some(&binding2),
            None,
            None,
            false,
        ))
        .unwrap();
        let released =
            futures_lite_block_on(runtime_external.stop_site(&site, Some(&binding2), None))
                .unwrap();
        assert!(released.message.contains("保持运行"));
        assert!(backend_external.state.lock().unwrap().containers[0].running);
    }

    #[test]
    fn reverse_proxy_checks_upstream_and_classifies_502() {
        let mut nginx = FakeContainer::new("nginx-1", "nginx");
        nginx.running = true;
        nginx.state = "running".into();
        let backend = FakeBackend::with_state(FakeState {
            containers: vec![nginx],
            ..Default::default()
        });
        let http = FakeHttp::new(vec![
            (
                "http://upstream.test/api",
                ok_probe("http://upstream.test/api"),
            ),
            ("http://site.test/", status_probe("http://site.test/", 502)),
        ]);
        let runtime = Arc::new(DockerRuntime::with_backend(backend.clone(), http.clone()));
        let binding = container_binding("b1", "nginx-1");
        let mut site = nginx_site("s1", NginxMode::ReverseProxy);
        site.container_binding_id = binding.id.clone();
        site.upstream_url = "http://upstream.test/api".into();
        let snapshot = match futures_lite_block_on(runtime.start_site(
            &site,
            Some(&binding),
            None,
            None,
            false,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active);
        assert_eq!(snapshot.phase, DockerPhase::Running);
        assert!(!snapshot.ready);
        assert!(
            snapshot.message.contains("容器运行中，站点不可用"),
            "{}",
            snapshot.message
        );
        assert!(
            snapshot.message.contains("上游检查正常"),
            "{}",
            snapshot.message
        );
        let report = snapshot.report.unwrap();
        assert!(report.upstream.as_ref().unwrap().ok);
        assert_eq!(report.site.as_ref().unwrap().status, Some(502));

        // Bound upstream task not running must fail before starting Nginx or probing URL.
        let mut stopped_backend_container = FakeContainer::new("nginx-2", "nginx-stopped");
        stopped_backend_container.running = false;
        let backend2 = FakeBackend::with_state(FakeState {
            containers: vec![stopped_backend_container],
            ..Default::default()
        });
        let http2 = FakeHttp::new(vec![
            (
                "http://upstream.test/api",
                ok_probe("http://upstream.test/api"),
            ),
            ("http://site.test/", ok_probe("http://site.test/")),
        ]);
        let runtime2 = Arc::new(DockerRuntime::with_backend(backend2.clone(), http2.clone()));
        let binding2 = container_binding("b2", "nginx-2");
        let mut site2 = nginx_site("s2", NginxMode::ReverseProxy);
        site2.container_binding_id = binding2.id.clone();
        site2.upstream_url = "http://upstream.test/api".into();
        site2.upstream_project_id = "p1".into();
        site2.upstream_task_id = "t1".into();
        let snapshot = match futures_lite_block_on(runtime2.start_site(
            &site2,
            Some(&binding2),
            None,
            Some(false),
            false,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(!snapshot.active);
        assert_eq!(snapshot.phase, DockerPhase::Failed);
        assert!(!snapshot.ready);
        assert!(
            snapshot.message.contains("上游不可用"),
            "{}",
            snapshot.message
        );
        assert!(snapshot
            .report
            .as_ref()
            .unwrap()
            .upstream
            .as_ref()
            .unwrap()
            .error
            .as_ref()
            .unwrap()
            .contains("上游任务未运行"));
        assert!(!backend2.state.lock().unwrap().containers[0].running);
        assert!(http2.calls().is_empty());
        assert!(backend2
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .all(|call| !call.starts_with("start:")));

        // Healthy upstream and site succeeds when bound task is running.
        let http3 = FakeHttp::new(vec![
            (
                "http://upstream.test/api",
                ok_probe("http://upstream.test/api"),
            ),
            ("http://site.test/", ok_probe("http://site.test/")),
        ]);
        let backend3 = FakeBackend::with_state(FakeState {
            containers: vec![FakeContainer::new("nginx-3", "nginx")],
            ..Default::default()
        });
        let runtime3 = Arc::new(DockerRuntime::with_backend(backend3, http3));
        let binding3 = container_binding("b3", "nginx-3");
        let mut site3 = site2.clone();
        site3.id = "s3".into();
        site3.container_binding_id = binding3.id.clone();
        let snapshot = match futures_lite_block_on(runtime3.start_site(
            &site3,
            Some(&binding3),
            None,
            Some(true),
            false,
        ))
        .unwrap()
        {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active && snapshot.ready);
        assert_eq!(snapshot.phase, DockerPhase::Running);
    }

    #[test]
    fn compose_site_requires_confirmation_and_reuses_when_running() {
        let backend = FakeBackend::with_state(FakeState {
            compose_services: vec!["site".into()],
            ..Default::default()
        });
        let runtime = Arc::new(DockerRuntime::with_backend(
            backend.clone(),
            FakeHttp::new(vec![("http://site.test/", ok_probe("http://site.test/"))]),
        ));
        let compose = compose_binding("c1");
        let mut site = nginx_site("s1", NginxMode::Compose);
        site.compose_binding_id = compose.id.clone();
        let outcome =
            futures_lite_block_on(runtime.start_site(&site, None, Some(&compose), None, false))
                .unwrap();
        match outcome {
            SiteStartOutcome::NeedsComposeConfirmation { plan } => {
                assert!(plan.needs_confirmation);
                assert_eq!(plan.project_name, "demo");
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(!backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|call| call == "compose-up:"));
        let outcome =
            futures_lite_block_on(runtime.start_site(&site, None, Some(&compose), None, true))
                .unwrap();
        let snapshot = match outcome {
            SiteStartOutcome::Started(snapshot) => snapshot,
            other => panic!("unexpected {other:?}"),
        };
        assert!(snapshot.active);
        assert!(snapshot.ready);
        assert_eq!(snapshot.phase, DockerPhase::Running);
        assert!(backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|call| call.starts_with("compose-up:")));
    }

    #[test]
    fn cli_parsers_handle_inspect_ps_and_compose_outputs() {
        let inspect = r#"[
          {
            "Id": "abcdef1234567890",
            "Name": "/nginx",
            "Config": {
              "Image": "nginx:1.30-alpine",
              "Labels": {
                "com.docker.compose.project": "sites",
                "com.docker.compose.service": "nginx"
              }
            },
            "State": {"Running": true, "Status": "running"},
            "NetworkSettings": {
              "Ports": {
                "80/tcp": [{"HostIp": "0.0.0.0", "HostPort": "8080"}],
                "443/tcp": null
              }
            },
            "Mounts": [
              {"Source": "/host/conf", "Destination": "/etc/nginx/conf.d"}
            ]
          }
        ]"#;
        let value: serde_json::Value = serde_json::from_str(inspect).unwrap();
        let detail = parse_container_detail(&value[0]).unwrap();
        assert_eq!(detail.id, "abcdef1234567890");
        assert_eq!(detail.name, "nginx");
        assert!(detail.running);
        assert_eq!(detail.compose_project.as_deref(), Some("sites"));
        assert_eq!(detail.compose_service.as_deref(), Some("nginx"));
        assert_eq!(detail.ports.len(), 1);
        assert_eq!(detail.ports[0].host_port, 8080);
        assert_eq!(detail.ports[0].container_port, 80);
        assert_eq!(detail.mounts, vec!["/host/conf -> /etc/nginx/conf.d"]);

        let ps = r#"{"ID":"abc","Names":"web,alias","Image":"web:latest","State":"running","Status":"Up 2 minutes","Ports":"0.0.0.0:8080->80/tcp","Labels":"com.docker.compose.project=proj,com.docker.compose.service=web"}
{"ID":"def","Names":"db","Image":"mysql:8","State":"exited","Status":"Exited (0)","Ports":"","Labels":""}"#;
        let summaries = parse_ps_summaries(ps).unwrap();
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].name, "web");
        assert_eq!(summaries[0].compose_project.as_deref(), Some("proj"));
        assert_eq!(summaries[0].compose_service.as_deref(), Some("web"));

        let compose_json = r#"[{"ID":"c1","Name":"demo-web-1","Service":"web","Image":"web:latest","State":"running","Ports":"0.0.0.0:8080->80/tcp"}]"#;
        let containers = parse_compose_ps(compose_json).unwrap();
        assert_eq!(containers.len(), 1);
        assert!(containers[0].running);
        assert_eq!(containers[0].service, "web");
        let ndjson = "{\"ID\":\"c2\",\"Service\":\"db\",\"State\":\"exited\"}\n";
        let containers = parse_compose_ps(ndjson).unwrap();
        assert_eq!(containers.len(), 1);
        assert!(!containers[0].running);

        let spec = ComposeSpec {
            host: DockerHost::Windows,
            working_dir: "C:\\app".into(),
            compose_file: "compose.yaml".into(),
            project_name: "demo".into(),
            profiles: vec!["web".into()],
            env_files: vec![".env.local".into()],
        };
        let args = compose_base_args(&spec);
        assert_eq!(args[0], "compose");
        assert!(args.windows(2).any(|pair| pair == ["-f", "compose.yaml"]));
        assert!(args.windows(2).any(|pair| pair == ["--profile", "web"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--env-file", ".env.local"]));
        assert!(args.windows(2).any(|pair| pair == ["-p", "demo"]));
    }
}
