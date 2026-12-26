use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

macro_rules! fail {
    ($($arg:tt)*) => {
        return Err(format!($($arg)*))
    };
}

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_PROJECTS: usize = 500;
pub const MAX_TASKS: usize = 64;
pub const MAX_ARGS: usize = 128;
pub const MAX_CONTAINER_BINDINGS: usize = 200;
pub const MAX_COMPOSE_BINDINGS: usize = 100;
pub const MAX_NGINX_SITES: usize = 200;
pub const MAX_WORKSPACES: usize = 50;
pub const MAX_WORKSPACE_TASKS: usize = 64;
pub const MAX_WORKSPACE_DEPS: usize = 64;
pub const MAX_SCAN_ROOTS: usize = 32;
pub const DEFAULT_SCAN_DEPTH: u8 = 4;
pub const MAX_SCAN_DEPTH: u8 = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DevConfig {
    pub schema_version: u32,
    pub projects: Vec<DevProject>,
    #[serde(default)]
    pub containers: Vec<DevContainerBinding>,
    #[serde(default)]
    pub compose_projects: Vec<DevComposeBinding>,
    #[serde(default)]
    pub nginx_sites: Vec<DevNginxSite>,
    #[serde(default)]
    pub scan_roots: Vec<DevScanRoot>,
    #[serde(default)]
    pub workspaces: Vec<DevWorkspace>,
}

impl Default for DevConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            projects: Vec::new(),
            containers: Vec::new(),
            compose_projects: Vec::new(),
            nginx_sites: Vec::new(),
            scan_roots: Vec::new(),
            workspaces: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevProject {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub node_version: NodeVersionPolicy,
    #[serde(default)]
    pub default_task_id: String,
    #[serde(default)]
    pub tasks: Vec<DevTask>,
}

impl DevProject {
    pub fn default_task(&self) -> Option<&DevTask> {
        self.tasks
            .iter()
            .find(|task| task.id == self.default_task_id)
            .or_else(|| self.tasks.first())
    }

    pub fn task(&self, task_id: &str) -> Option<&DevTask> {
        self.tasks.iter().find(|task| task.id == task_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevProjectDraft {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub node_version: NodeVersionPolicy,
    #[serde(default)]
    pub default_task_id: String,
    #[serde(default)]
    pub tasks: Vec<DevTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevTask {
    pub id: String,
    pub name: String,
    #[serde(default = "default_persistent")]
    pub persistent: bool,
    pub target: DevTarget,
    #[serde(default)]
    pub node_version: NodeVersionPolicy,
    #[serde(default)]
    pub package_manager: PackageManagerPolicy,
}

fn default_persistent() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DevTarget {
    Windows {
        working_dir: String,
        shell: WindowsShell,
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Wsl {
        distro: String,
        working_dir: String,
        shell: WslShell,
        #[serde(default)]
        nvm_dir: Option<String>,
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
}

impl DevTarget {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Windows { .. } => "Windows",
            Self::Wsl { .. } => "WSL",
        }
    }

    pub fn target_label(&self) -> String {
        match self {
            Self::Windows { shell, .. } => format!("Windows 本机 · {}", shell.label()),
            Self::Wsl { distro, shell, .. } => {
                format!("WSL · {} · {}", distro.trim(), shell.label())
            }
        }
    }

    pub fn working_dir(&self) -> &str {
        match self {
            Self::Windows { working_dir, .. } | Self::Wsl { working_dir, .. } => working_dir,
        }
    }

    pub fn shell_label(&self) -> &'static str {
        match self {
            Self::Windows { shell, .. } => shell.label(),
            Self::Wsl { shell, .. } => shell.label(),
        }
    }

    pub fn program(&self) -> &str {
        match self {
            Self::Windows { program, .. } | Self::Wsl { program, .. } => program,
        }
    }

    pub fn args(&self) -> &[String] {
        match self {
            Self::Windows { args, .. } | Self::Wsl { args, .. } => args,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowsShell {
    Direct,
    Powershell,
    Cmd,
}

impl WindowsShell {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "直接启动",
            Self::Powershell => "PowerShell",
            Self::Cmd => "CMD",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WslShell {
    Bash,
    Zsh,
    Sh,
}

impl WslShell {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Sh => "sh",
        }
    }
}

pub use backswitch_dev_toolchain::{
    effective_node_policy, NodeVersionPolicy, PackageManagerPolicy,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockerHost {
    #[default]
    Windows,
    Wsl {
        distro: String,
    },
}

impl DockerHost {
    pub fn label(&self) -> String {
        match self {
            Self::Windows => "Windows".into(),
            Self::Wsl { distro } => format!("WSL · {}", distro.trim()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DevLocation {
    #[default]
    Windows,
    Wsl {
        distro: String,
    },
}

impl DevLocation {
    pub fn label(&self) -> String {
        match self {
            Self::Windows => "Windows 本机".into(),
            Self::Wsl { distro } => format!("WSL · {}", distro.trim()),
        }
    }

    pub fn is_wsl(&self) -> bool {
        matches!(self, Self::Wsl { .. })
    }
}

fn default_scan_depth() -> u8 {
    DEFAULT_SCAN_DEPTH
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevScanRoot {
    pub id: String,
    #[serde(default)]
    pub label: String,
    pub location: DevLocation,
    pub path: String,
    #[serde(default = "default_scan_depth")]
    pub max_depth: u8,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevScanRootDraft {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub location: DevLocation,
    #[serde(default)]
    pub path: String,
    #[serde(default = "default_scan_depth")]
    pub max_depth: u8,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl Default for DevScanRootDraft {
    fn default() -> Self {
        Self {
            label: String::new(),
            location: DevLocation::Windows,
            path: String::new(),
            max_depth: DEFAULT_SCAN_DEPTH,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DevTaskRef {
    pub project_id: String,
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DevReadiness {
    #[default]
    Auto,
    ProcessAlive,
    Tcp {
        #[serde(default)]
        host: String,
        port: u16,
    },
    Http {
        url: String,
        #[serde(default)]
        expected_statuses: Vec<u16>,
    },
    OneShotSuccess,
    NginxSite {
        site_id: String,
    },
}

impl DevReadiness {
    pub fn label(&self) -> String {
        match self {
            Self::Auto => "自动（常驻=进程存活，一次性=成功退出）".into(),
            Self::ProcessAlive => "进程存活".into(),
            Self::Tcp { host, port } => format!("TCP {host}:{port}"),
            Self::Http {
                url,
                expected_statuses,
            } => {
                if expected_statuses.is_empty() {
                    format!("HTTP {url}（2xx/3xx）")
                } else {
                    format!(
                        "HTTP {url}（状态 {}）",
                        expected_statuses
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join("/")
                    )
                }
            }
            Self::OneShotSuccess => "一次性任务成功退出".into(),
            Self::NginxSite { site_id } => format!("Nginx 站点就绪（{site_id}）"),
        }
    }
}

fn default_workspace_timeout_ms() -> u64 {
    30_000
}

fn default_retry_interval_ms() -> u64 {
    1_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevWorkspaceTask {
    pub project_id: String,
    pub task_id: String,
    #[serde(default)]
    pub depends_on: Vec<DevTaskRef>,
    #[serde(default)]
    pub readiness: DevReadiness,
    #[serde(default = "default_workspace_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub retry_count: u8,
    #[serde(default = "default_retry_interval_ms")]
    pub retry_interval_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevWorkspace {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tasks: Vec<DevWorkspaceTask>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevWorkspaceDraft {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub tasks: Vec<DevWorkspaceTask>,
}

pub fn normalize_dev_location(location: &mut DevLocation) {
    if let DevLocation::Wsl { distro } = location {
        *distro = distro.trim().to_string();
    }
}

fn validate_dev_location(location: &DevLocation) -> Result<(), String> {
    if let DevLocation::Wsl { distro } = location {
        let distro = distro.trim();
        if distro.is_empty() || distro.len() > 64 || !normal_text(distro) {
            fail!("WSL 发行版名称需为不超过 64 个字符的单行文本");
        }
    }
    Ok(())
}

fn has_parent_segment(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part == "..")
}

pub fn normalize_scan_root_path(location: &DevLocation, path: &str) -> String {
    let trimmed = path.trim();
    match location {
        DevLocation::Windows => {
            let replaced = trimmed.replace('/', "\\");
            let mut end = replaced.len();
            while end > 3 && replaced.as_bytes().get(end - 1) == Some(&b'\\') {
                end -= 1;
            }
            replaced[..end].to_string()
        }
        DevLocation::Wsl { .. } => {
            let mut value = trimmed.to_string();
            while value.len() > 1 && value.ends_with('/') {
                value.pop();
            }
            value
        }
    }
}

fn validate_scan_root_path(location: &DevLocation, path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || !normal_text(trimmed) {
        fail!("扫描目录须为不超过 1024 个字符的单行路径");
    }
    if has_parent_segment(trimmed) {
        fail!("扫描目录不能包含 .. 上级目录片段");
    }
    match location {
        DevLocation::Windows => {
            let bytes = trimmed.as_bytes();
            let local_drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/');
            if !local_drive || trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
                fail!("Windows 扫描目录须为本机盘符绝对路径，不支持 UNC 路径");
            }
        }
        DevLocation::Wsl { .. } => {
            if !(trimmed.starts_with('/') || trimmed == "~" || trimmed.starts_with("~/")) {
                fail!("WSL 扫描目录须为 Linux 绝对路径或以 ~ 开头");
            }
        }
    }
    Ok(())
}

fn validate_scan_root(root: &DevScanRoot) -> Result<(), String> {
    if !valid_id(&root.id) {
        fail!("扫描根目录标识无效");
    }
    let label = root.label.trim();
    if label.chars().count() > 80 || !normal_text(label) {
        fail!("扫描根目录名称须为不超过 80 个字符的单行文本");
    }
    validate_dev_location(&root.location)?;
    validate_scan_root_path(&root.location, &root.path)?;
    if !(1..=MAX_SCAN_DEPTH).contains(&root.max_depth) {
        fail!(
            "扫描深度须在 1 到 {MAX_SCAN_DEPTH} 之间（当前 {}）",
            root.max_depth
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevContainerBinding {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub host: DockerHost,
    /// Full container ID resolved when the binding was created.
    pub container_id: String,
    #[serde(default)]
    pub container_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevContainerDraft {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub host: DockerHost,
    #[serde(default)]
    pub container_id: String,
    #[serde(default)]
    pub container_name: String,
}

impl Default for DevContainerDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            host: DockerHost::Windows,
            container_id: String::new(),
            container_name: String::new(),
        }
    }
}

fn default_compose_file() -> String {
    "compose.yaml".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevComposeBinding {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub host: DockerHost,
    pub working_dir: String,
    #[serde(default = "default_compose_file")]
    pub compose_file: String,
    #[serde(default)]
    pub project_name: String,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub env_files: Vec<String>,
    #[serde(default)]
    pub services: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevComposeDraft {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub host: DockerHost,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default = "default_compose_file")]
    pub compose_file: String,
    #[serde(default)]
    pub project_name: String,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub env_files: Vec<String>,
    #[serde(default)]
    pub services: Vec<String>,
}

impl Default for DevComposeDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            host: DockerHost::Windows,
            working_dir: String::new(),
            compose_file: default_compose_file(),
            project_name: String::new(),
            profiles: Vec::new(),
            env_files: Vec::new(),
            services: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum NginxMode {
    #[default]
    SharedContainer,
    IndependentContainer,
    Compose,
    ReverseProxy,
}

impl NginxMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SharedContainer => "共享 Nginx 容器",
            Self::IndependentContainer => "独立 Nginx 容器",
            Self::Compose => "Docker Compose",
            Self::ReverseProxy => "Nginx 反向代理",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevNginxSite {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub mode: NginxMode,
    #[serde(default)]
    pub container_binding_id: String,
    #[serde(default)]
    pub compose_binding_id: String,
    pub site_url: String,
    #[serde(default)]
    pub upstream_url: String,
    #[serde(default)]
    pub upstream_project_id: String,
    #[serde(default)]
    pub upstream_task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevNginxSiteDraft {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub mode: NginxMode,
    #[serde(default)]
    pub container_binding_id: String,
    #[serde(default)]
    pub compose_binding_id: String,
    #[serde(default)]
    pub site_url: String,
    #[serde(default)]
    pub upstream_url: String,
    #[serde(default)]
    pub upstream_project_id: String,
    #[serde(default)]
    pub upstream_task_id: String,
}

impl Default for DevNginxSiteDraft {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            mode: NginxMode::default(),
            container_binding_id: String::new(),
            compose_binding_id: String::new(),
            site_url: String::new(),
            upstream_url: String::new(),
            upstream_project_id: String::new(),
            upstream_task_id: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevExecutionPreview {
    pub project: String,
    pub task: String,
    pub target: String,
    pub working_dir: String,
    pub shell: String,
    pub node_version: String,
    pub program: String,
    pub args: Vec<String>,
    pub command_line: String,
    pub persistent: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DevProjectsView {
    pub projects: Vec<DevProject>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevDockerResources {
    pub containers: Vec<DevContainerBinding>,
    pub compose_projects: Vec<DevComposeBinding>,
    pub nginx_sites: Vec<DevNginxSite>,
    pub warning: Option<String>,
}

pub fn sort_projects(projects: &mut [DevProject]) {
    projects.sort_by(|a, b| {
        b.favorite
            .cmp(&a.favorite)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn matches_query(project: &DevProject, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let mut parts = vec![
        project.name.to_lowercase(),
        project.description.to_lowercase(),
        project.group.to_lowercase(),
        project.node_version.label().to_lowercase(),
    ];
    if project.favorite {
        parts.push("已收藏 收藏".into());
    }
    for task in &project.tasks {
        parts.push(task.name.to_lowercase());
        parts.push(task.target.kind_label().to_lowercase());
        parts.push(task.target.target_label().to_lowercase());
        parts.push(task.target.working_dir().to_lowercase());
        parts.push(task.target.program().to_lowercase());
        parts.push(task.target.args().join(" ").to_lowercase());
        parts.push(task.node_version.label().to_lowercase());
        parts.push(task.package_manager.label().to_lowercase());
        parts.push(
            if task.persistent {
                "常驻服务"
            } else {
                "一次性任务"
            }
            .to_string(),
        );
    }
    let haystack = parts.join("\n");
    query.split_whitespace().all(|term| haystack.contains(term))
}

pub fn display_command_line(program: &str, args: &[String]) -> String {
    fn quote(value: &str) -> String {
        if value.is_empty()
            || value
                .chars()
                .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\''))
        {
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            value.to_string()
        }
    }
    let mut parts = vec![quote(program)];
    parts.extend(args.iter().map(|arg| quote(arg)));
    parts.join(" ")
}

pub fn preview_task(
    project_name: &str,
    project_node_version: &NodeVersionPolicy,
    task: &DevTask,
) -> DevExecutionPreview {
    let target = task.target.target_label();
    let working_dir = task.target.working_dir().to_string();
    let shell = task.target.shell_label().to_string();
    let program = task.target.program().to_string();
    let args = task.target.args().to_vec();
    let command_line = display_command_line(&program, &args);
    let mut warnings = task_warnings(&task.target);
    let node_policy = effective_node_policy(project_node_version, &task.node_version)
        .unwrap_or(project_node_version);
    if matches!(node_policy, NodeVersionPolicy::Exact { .. }) {
        warnings.push("指定 Node.js 版本将在启动前核对目标环境是否已安装".into());
    }
    warnings.push(format!(
        "Node.js 策略：{}；包管理器：{}（实际解析以启动前预检为准）",
        node_policy.label(),
        task.package_manager.label()
    ));
    DevExecutionPreview {
        project: project_name.trim().to_string(),
        task: task.name.trim().to_string(),
        target,
        working_dir,
        shell,
        node_version: node_policy.label(),
        program,
        args,
        command_line,
        persistent: task.persistent,
        warnings,
    }
}

fn task_warnings(target: &DevTarget) -> Vec<String> {
    let mut warnings = Vec::new();
    if let DevTarget::Windows { working_dir, .. } = target {
        let lower = working_dir.to_ascii_lowercase();
        if lower.starts_with("\\\\wsl$\\") || lower.starts_with("\\\\wsl.localhost\\") {
            warnings.push(
                "Windows 任务使用 WSL 网络路径作为工作目录，启动前需验证工作目录；也可改用本机盘符路径或选择 WSL 运行环境"
                    .into(),
            );
        }
    }
    warnings
}

fn normal_text(value: &str) -> bool {
    !value.chars().any(|ch| ch.is_control())
}

fn multiline_text(value: &str) -> bool {
    !value
        .chars()
        .any(|ch| ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t')
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

fn check_len(value: &str, max: usize, label: &str) -> Result<(), String> {
    if value.chars().count() > max {
        fail!("{label}最多 {max} 个字符");
    }
    Ok(())
}

fn validate_target(target: &DevTarget) -> Result<(), String> {
    let working_dir = target.working_dir().trim();
    let program = target.program().trim();
    if working_dir.is_empty() {
        fail!("工作目录不能为空");
    }
    if working_dir.len() > 1024 || !normal_text(working_dir) {
        fail!("工作目录须为不超过 1024 个字符的单行路径");
    }
    if program.is_empty() {
        fail!("启动程序不能为空");
    }
    if program.len() > 1024 || !normal_text(program) {
        fail!("启动程序须为不超过 1024 个字符的单行路径或命令名");
    }
    let args = target.args();
    if args.len() > MAX_ARGS {
        fail!("启动参数不能超过 {MAX_ARGS} 个");
    }
    for arg in args {
        if arg.len() > 1024 || arg.contains('\0') || arg.contains('\n') || arg.contains('\r') {
            fail!("每个启动参数须不超过 1024 个字符，且不能包含换行或空字符");
        }
    }
    match target {
        DevTarget::Windows { .. } => {}
        DevTarget::Wsl {
            distro,
            working_dir,
            nvm_dir,
            ..
        } => {
            let distro = distro.trim();
            if distro.is_empty() || distro.len() > 64 || !normal_text(distro) {
                fail!("请填写 WSL 发行版名称（不超过 64 个字符）");
            }
            let bytes = working_dir.trim().as_bytes();
            let linux_path = working_dir.trim();
            if (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
                || !(linux_path.starts_with('/') || linux_path.starts_with('~'))
            {
                fail!("WSL 任务的工作目录须为 Linux 绝对路径或以 ~ 开头，例如 ~/projects/app");
            }
            if let Some(nvm_dir) = nvm_dir {
                let value = nvm_dir.trim();
                if value.len() > 1024
                    || !normal_text(value)
                    || !(value.starts_with('/')
                        || value.starts_with('~')
                        || value.starts_with("$HOME/"))
                {
                    fail!(
                        "WSL NVM_DIR 须为 Linux 绝对路径、~/... 或 $HOME/...，且不超过 1024 个字符"
                    );
                }
            }
        }
    }
    Ok(())
}

fn validate_node_version(policy: &NodeVersionPolicy, allow_inherit: bool) -> Result<(), String> {
    if matches!(policy, NodeVersionPolicy::Inherit) && !allow_inherit {
        fail!("项目默认 Node.js 版本不能设置为跟随项目");
    }
    if let NodeVersionPolicy::Exact { version } = policy {
        let version = version.trim();
        if version.is_empty() || version.len() > 32 || !normal_text(version) {
            fail!("指定 Node.js 版本不能为空，且须为不超过 32 个字符的单行文本");
        }
        if version
            .chars()
            .any(|ch| !(ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_')))
        {
            fail!("指定 Node.js 版本只能包含字母、数字、点号、短横线或下划线");
        }
    }
    Ok(())
}

pub fn validate_task(task: &DevTask) -> Result<(), String> {
    if !valid_id(&task.id) {
        fail!("任务标识无效");
    }
    let name = task.name.trim();
    if name.is_empty() {
        fail!("任务名称不能为空");
    }
    check_len(name, 80, "任务名称")?;
    if !normal_text(name) {
        fail!("任务名称不能包含换行或控制字符");
    }
    validate_target(&task.target)?;
    validate_node_version(&task.node_version, true)
}

fn validate_parts(
    name: &str,
    description: &str,
    group: &str,
    icon: Option<&str>,
    project_node_version: &NodeVersionPolicy,
    default_task_id: &str,
    tasks: &[DevTask],
) -> Result<(), String> {
    validate_node_version(project_node_version, false)?;
    let name = name.trim();
    if name.is_empty() {
        fail!("项目名称不能为空");
    }
    check_len(name, 80, "项目名称")?;
    if !normal_text(name) {
        fail!("项目名称不能包含换行或控制字符");
    }
    if description.chars().count() > 2000 || !multiline_text(description) {
        fail!("项目说明不能超过 2000 个字符或包含控制字符");
    }
    if group.chars().count() > 60 || !normal_text(group) {
        fail!("分组最多 60 个字符，且不能包含换行或控制字符");
    }
    if let Some(icon) = icon {
        if icon.is_empty() || icon.len() > 128 || !normal_text(icon) {
            fail!("项目图标标识无效");
        }
    }
    if tasks.is_empty() {
        fail!("至少需要添加一个启动任务");
    }
    if tasks.len() > MAX_TASKS {
        fail!("每个项目最多保存 {MAX_TASKS} 个启动任务");
    }
    let mut task_ids = HashSet::new();
    let mut task_names = HashSet::new();
    for task in tasks {
        validate_task(task)?;
        if !task_ids.insert(task.id.clone()) {
            fail!("启动任务标识重复");
        }
        if !task_names.insert(task.name.trim().to_lowercase()) {
            fail!("同一项目内的启动任务名称不能重复");
        }
    }
    let default_task_id = default_task_id.trim();
    if default_task_id.is_empty() {
        fail!("请选择默认启动任务");
    }
    if !tasks.iter().any(|task| task.id == default_task_id) {
        fail!("默认启动任务不存在");
    }
    Ok(())
}

pub fn validate_draft_fields(draft: &DevProjectDraft) -> Result<(), String> {
    validate_parts(
        &draft.name,
        &draft.description,
        &draft.group,
        draft.icon.as_deref(),
        &draft.node_version,
        &draft.default_task_id,
        &draft.tasks,
    )
}

fn validate_docker_resource_identity(
    id: &str,
    name: &str,
    description: &str,
    label: &str,
) -> Result<(), String> {
    if !valid_id(id) {
        fail!("{label}标识无效");
    }
    let name = name.trim();
    if name.is_empty() {
        fail!("{label}名称不能为空");
    }
    check_len(name, 80, &format!("{label}名称"))?;
    if !normal_text(name) {
        fail!("{label}名称不能包含换行或控制字符");
    }
    if description.chars().count() > 2000 || !multiline_text(description) {
        fail!("{label}说明不能超过 2000 个字符或包含控制字符");
    }
    Ok(())
}

fn validate_docker_host(host: &DockerHost) -> Result<(), String> {
    if let DockerHost::Wsl { distro } = host {
        let distro = distro.trim();
        if distro.is_empty() || distro.len() > 64 || !normal_text(distro) {
            fail!("WSL 发行版名称需为不超过 64 个字符的单行文本");
        }
    }
    Ok(())
}

fn validate_container_binding(binding: &DevContainerBinding) -> Result<(), String> {
    validate_docker_resource_identity(
        &binding.id,
        &binding.name,
        &binding.description,
        "容器绑定",
    )?;
    validate_docker_host(&binding.host)?;
    let container_id = binding.container_id.trim();
    if container_id.is_empty()
        || container_id.len() > 128
        || !container_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        fail!("容器 ID 须为不超过 128 个字符的标识");
    }
    let name = binding.container_name.trim();
    if name.len() > 128 || !normal_text(name) {
        fail!("容器名称须为不超过 128 个字符的单行文本");
    }
    Ok(())
}

fn validate_compose_binding(binding: &DevComposeBinding) -> Result<(), String> {
    validate_docker_resource_identity(
        &binding.id,
        &binding.name,
        &binding.description,
        "Compose 项目",
    )?;
    validate_docker_host(&binding.host)?;
    let working_dir = binding.working_dir.trim();
    if working_dir.is_empty() || working_dir.len() > 1024 || !normal_text(working_dir) {
        fail!("Compose 工作目录须为不超过 1024 个字符的单行路径");
    }
    match &binding.host {
        DockerHost::Windows => {
            let bytes = working_dir.as_bytes();
            let local_drive = bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'\\' | b'/');
            if !local_drive || working_dir.starts_with("\\\\") || working_dir.starts_with("//") {
                fail!("Windows Compose 项目的工作目录须为本机盘符绝对路径，不支持 UNC 路径");
            }
        }
        DockerHost::Wsl { .. } => {
            if !(working_dir.starts_with('/') || working_dir.starts_with('~')) {
                fail!("WSL Compose 项目的工作目录须为 Linux 绝对路径或以 ~ 开头");
            }
        }
    }
    let compose_file = binding.compose_file.trim();
    if compose_file.is_empty() || compose_file.len() > 512 || !normal_text(compose_file) {
        fail!("Compose 配置文件须为不超过 512 个字符的单行路径");
    }
    let project_name = binding.project_name.trim();
    if !project_name.is_empty()
        && (project_name.len() > 63
            || !project_name.chars().all(|ch| {
                ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_')
            })
            || !project_name
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphanumeric()))
    {
        fail!("Compose 项目名只能包含小写字母、数字、短横线和下划线，且以字母或数字开头");
    }
    if binding.profiles.len() > 32 || binding.services.len() > 64 || binding.env_files.len() > 32 {
        fail!("Compose profile、环境文件或服务数量超出限制");
    }
    for value in binding.profiles.iter().chain(binding.services.iter()) {
        let value = value.trim();
        if value.is_empty()
            || value.len() > 128
            || !value
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            fail!("Compose profile 或服务名称无效");
        }
    }
    for value in &binding.env_files {
        let value = value.trim();
        if value.is_empty() || value.len() > 512 || !normal_text(value) || value.starts_with('-') {
            fail!("Compose 环境文件路径无效");
        }
    }
    Ok(())
}

fn validate_http_url(value: &str, label: &str) -> Result<(), String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 2048 {
        fail!("{label}不能为空且不能超过 2048 个字符");
    }
    let parsed = url::Url::parse(value)
        .map_err(|_| format!("{label}格式不正确，需为 http:// 或 https:// 地址"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        fail!("{label}格式不正确，需为不含凭据和片段的 http:// 或 https:// 地址");
    }
    Ok(())
}

fn validate_workspace_task(
    task: &DevWorkspaceTask,
    workspace_tasks: &HashSet<DevTaskRef>,
) -> Result<(), String> {
    if !valid_id(task.project_id.trim()) || !valid_id(task.task_id.trim()) {
        fail!("工作空间任务引用的项目或任务标识无效");
    }
    if task.depends_on.len() > MAX_WORKSPACE_DEPS {
        fail!("工作空间任务依赖不能超过 {MAX_WORKSPACE_DEPS} 个");
    }
    let mut deps = HashSet::new();
    for dependency in &task.depends_on {
        if !valid_id(dependency.project_id.trim()) || !valid_id(dependency.task_id.trim()) {
            fail!("工作空间任务依赖的项目或任务标识无效");
        }
        if !deps.insert((
            dependency.project_id.trim().to_string(),
            dependency.task_id.trim().to_string(),
        )) {
            fail!("工作空间任务依赖重复");
        }
        if !workspace_tasks.contains(dependency) {
            fail!("工作空间依赖的任务不在该工作空间中");
        }
    }
    if task.timeout_ms > 600_000 {
        fail!("工作空间任务等待超时不能超过 600000 毫秒");
    }
    if task.retry_count > 10 {
        fail!("工作空间任务重试次数不能超过 10");
    }
    if task.retry_interval_ms > 60_000 {
        fail!("工作空间任务重试间隔不能超过 60000 毫秒");
    }
    match &task.readiness {
        DevReadiness::Auto | DevReadiness::ProcessAlive | DevReadiness::OneShotSuccess => {}
        DevReadiness::Tcp { host, port } => {
            let host = host.trim();
            if host.is_empty()
                || host.len() > 255
                || host.chars().any(|ch| ch.is_control() || ch.is_whitespace())
            {
                fail!("工作空间 TCP 就绪检查主机无效");
            }
            if *port == 0 {
                fail!("工作空间 TCP 就绪检查端口须在 1-65535 之间");
            }
        }
        DevReadiness::Http {
            url,
            expected_statuses,
        } => {
            validate_http_url(url, "工作空间 HTTP 就绪检查 URL")?;
            if expected_statuses.len() > 16 {
                fail!("工作空间 HTTP 预期状态码最多 16 个");
            }
            if expected_statuses
                .iter()
                .any(|status| !(100..=599).contains(status))
            {
                fail!("工作空间 HTTP 预期状态码须在 100-599 之间");
            }
        }
        DevReadiness::NginxSite { site_id } => {
            let site_id = site_id.trim();
            if site_id.is_empty() || !valid_id(site_id) {
                fail!("工作空间 Nginx 站点就绪检查缺少有效站点绑定");
            }
        }
    }
    Ok(())
}

fn validate_workspace(workspace: &DevWorkspace) -> Result<(), String> {
    validate_docker_resource_identity(
        &workspace.id,
        &workspace.name,
        &workspace.description,
        "工作空间",
    )?;
    if workspace.tasks.len() > MAX_WORKSPACE_TASKS {
        fail!("每个工作空间最多保存 {MAX_WORKSPACE_TASKS} 个任务");
    }
    let mut task_refs = HashSet::new();
    for task in &workspace.tasks {
        let key = DevTaskRef {
            project_id: task.project_id.trim().to_string(),
            task_id: task.task_id.trim().to_string(),
        };
        if !task_refs.insert(key) {
            fail!("工作空间内的任务引用不能重复");
        }
    }
    for task in &workspace.tasks {
        validate_workspace_task(task, &task_refs)?;
    }
    Ok(())
}

pub fn validate_config(config: &DevConfig) -> Result<(), String> {
    if config.schema_version != SCHEMA_VERSION {
        fail!(
            "不支持的开发服务配置版本 {}（当前支持 {}）",
            config.schema_version,
            SCHEMA_VERSION
        );
    }
    if config.projects.len() > MAX_PROJECTS {
        fail!("最多保存 {MAX_PROJECTS} 个开发项目");
    }
    let mut project_ids = HashSet::new();
    let mut project_names = HashSet::new();
    let mut task_ids = HashSet::new();
    for project in &config.projects {
        if !valid_id(&project.id) {
            fail!("开发项目标识无效");
        }
        if !project_ids.insert(project.id.clone()) {
            fail!("开发项目标识重复");
        }
        let key = project.name.trim().to_lowercase();
        if !project_names.insert(key) {
            fail!("开发项目名称重复：{}", project.name.trim());
        }
        validate_parts(
            &project.name,
            &project.description,
            &project.group,
            project.icon.as_deref(),
            &project.node_version,
            &project.default_task_id,
            &project.tasks,
        )?;
        for task in &project.tasks {
            if !task_ids.insert(task.id.clone()) {
                fail!("启动任务标识重复");
            }
        }
    }
    if config.scan_roots.len() > MAX_SCAN_ROOTS {
        fail!("最多保存 {MAX_SCAN_ROOTS} 个扫描根目录");
    }
    let mut scan_root_ids = HashSet::new();
    let mut scan_root_keys = HashSet::new();
    for root in &config.scan_roots {
        validate_scan_root(root)?;
        if !scan_root_ids.insert(root.id.clone()) {
            fail!("扫描根目录标识重复");
        }
        let normalized = normalize_scan_root_path(&root.location, &root.path);
        let key = match &root.location {
            DevLocation::Windows => format!("windows|{}", normalized.to_lowercase()),
            DevLocation::Wsl { distro } => {
                format!("wsl|{}|{}", distro.trim(), normalized)
            }
        };
        if !scan_root_keys.insert(key) {
            fail!("扫描根目录重复：{}", root.path.trim());
        }
    }
    if config.workspaces.len() > MAX_WORKSPACES {
        fail!("最多保存 {MAX_WORKSPACES} 个工作空间");
    }
    let mut workspace_ids = HashSet::new();
    let mut workspace_names = HashSet::new();
    for workspace in &config.workspaces {
        validate_workspace(workspace)?;
        if !workspace_ids.insert(workspace.id.clone()) {
            fail!("工作空间标识重复");
        }
        if !workspace_names.insert(workspace.name.trim().to_lowercase()) {
            fail!("工作空间名称重复：{}", workspace.name.trim());
        }
    }
    if config.containers.len() > MAX_CONTAINER_BINDINGS {
        fail!("最多保存 {MAX_CONTAINER_BINDINGS} 个容器绑定");
    }
    let mut container_ids = HashSet::new();
    let mut container_names = HashSet::new();
    for binding in &config.containers {
        validate_container_binding(binding)?;
        if !container_ids.insert(binding.id.clone()) {
            fail!("容器绑定标识重复");
        }
        if !container_names.insert(binding.name.trim().to_lowercase()) {
            fail!("容器绑定名称重复：{}", binding.name.trim());
        }
    }
    if config.compose_projects.len() > MAX_COMPOSE_BINDINGS {
        fail!("最多保存 {MAX_COMPOSE_BINDINGS} 个 Compose 项目");
    }
    let mut compose_ids = HashSet::new();
    let mut compose_names = HashSet::new();
    for binding in &config.compose_projects {
        validate_compose_binding(binding)?;
        if !compose_ids.insert(binding.id.clone()) {
            fail!("Compose 项目标识重复");
        }
        if !compose_names.insert(binding.name.trim().to_lowercase()) {
            fail!("Compose 项目名称重复：{}", binding.name.trim());
        }
    }
    if config.nginx_sites.len() > MAX_NGINX_SITES {
        fail!("最多保存 {MAX_NGINX_SITES} 个 Nginx 站点");
    }
    let mut site_ids = HashSet::new();
    let mut site_names = HashSet::new();
    for site in &config.nginx_sites {
        validate_docker_resource_identity(&site.id, &site.name, &site.description, "Nginx 站点")?;
        if !site_ids.insert(site.id.clone()) {
            fail!("Nginx 站点标识重复");
        }
        if !site_names.insert(site.name.trim().to_lowercase()) {
            fail!("Nginx 站点名称重复：{}", site.name.trim());
        }
        validate_http_url(&site.site_url, "站点 URL")?;
        let container_binding_id = site.container_binding_id.trim();
        let compose_binding_id = site.compose_binding_id.trim();
        match site.mode {
            NginxMode::SharedContainer | NginxMode::IndependentContainer => {
                if container_binding_id.is_empty() || !container_ids.contains(container_binding_id)
                {
                    fail!("Nginx 站点须引用已保存的容器绑定");
                }
                if !compose_binding_id.is_empty() {
                    fail!("当前 Nginx 模式不能同时设置 Compose 绑定");
                }
                if !site.upstream_url.trim().is_empty()
                    || !site.upstream_project_id.trim().is_empty()
                    || !site.upstream_task_id.trim().is_empty()
                {
                    fail!("只有反向代理模式可以设置上游检查");
                }
            }
            NginxMode::Compose => {
                if compose_binding_id.is_empty() || !compose_ids.contains(compose_binding_id) {
                    fail!("Compose 模式站点须引用已保存的 Compose 项目");
                }
                if !container_binding_id.is_empty() {
                    fail!("Compose 模式站点不能同时设置容器绑定");
                }
                if !site.upstream_url.trim().is_empty()
                    || !site.upstream_project_id.trim().is_empty()
                    || !site.upstream_task_id.trim().is_empty()
                {
                    fail!("只有反向代理模式可以设置上游检查");
                }
            }
            NginxMode::ReverseProxy => {
                if container_binding_id.is_empty() || !container_ids.contains(container_binding_id)
                {
                    fail!("反向代理站点须引用已保存的 Nginx 容器绑定");
                }
                if !compose_binding_id.is_empty() {
                    fail!("反向代理模式不能同时设置 Compose 绑定");
                }
                validate_http_url(&site.upstream_url, "上游 URL")?;
                let project_id = site.upstream_project_id.trim();
                let task_id = site.upstream_task_id.trim();
                match (project_id.is_empty(), task_id.is_empty()) {
                    (true, true) => {}
                    (false, false) => {
                        let Some(project) = config
                            .projects
                            .iter()
                            .find(|project| project.id == project_id)
                        else {
                            fail!("Nginx 站点引用的上游项目不存在");
                        };
                        if !project.tasks.iter().any(|task| task.id == task_id) {
                            fail!("Nginx 站点引用的上游任务不存在");
                        }
                    }
                    _ => fail!("上游任务引用必须同时选择项目和任务"),
                }
            }
        }
    }
    Ok(())
}

pub fn normalize_draft(mut draft: DevProjectDraft) -> DevProjectDraft {
    draft.name = draft.name.trim().to_string();
    draft.description = draft.description.trim().to_string();
    draft.group = draft.group.trim().to_string();
    draft.icon = draft
        .icon
        .map(|icon| icon.trim().to_string())
        .filter(|icon| !icon.is_empty());
    draft.default_task_id = draft.default_task_id.trim().to_string();
    if let NodeVersionPolicy::Exact { version } = &mut draft.node_version {
        *version = version.trim().to_string();
    }
    for task in &mut draft.tasks {
        task.name = task.name.trim().to_string();
        match &mut task.target {
            DevTarget::Windows {
                working_dir,
                program,
                args,
                ..
            } => {
                *working_dir = working_dir.trim().to_string();
                *program = program.trim().to_string();
                for arg in args {
                    *arg = arg.trim_end_matches('\r').to_string();
                }
            }
            DevTarget::Wsl {
                distro,
                working_dir,
                nvm_dir,
                program,
                args,
                ..
            } => {
                *distro = distro.trim().to_string();
                *working_dir = working_dir.trim().to_string();
                *nvm_dir = nvm_dir
                    .as_ref()
                    .map(|dir| dir.trim().to_string())
                    .filter(|dir| !dir.is_empty());
                *program = program.trim().to_string();
                for arg in args {
                    *arg = arg.trim_end_matches('\r').to_string();
                }
            }
        }
        if let NodeVersionPolicy::Exact { version } = &mut task.node_version {
            *version = version.trim().to_string();
        }
    }
    if draft.default_task_id.is_empty() {
        if let Some(task) = draft.tasks.first() {
            draft.default_task_id = task.id.clone();
        }
    }
    draft
}

pub fn apply_create(
    config: &DevConfig,
    draft: DevProjectDraft,
) -> Result<(DevConfig, DevProject), String> {
    if config.projects.len() >= MAX_PROJECTS {
        return Err(format!("最多保存 {MAX_PROJECTS} 个开发项目"));
    }
    let draft = normalize_draft(draft);
    validate_draft_fields(&draft)?;
    if config
        .projects
        .iter()
        .any(|project| project.name.trim().eq_ignore_ascii_case(&draft.name))
    {
        return Err(format!("开发项目「{}」已存在", draft.name));
    }
    let project = DevProject {
        id: uuid::Uuid::new_v4().to_string(),
        name: draft.name,
        description: draft.description,
        group: draft.group,
        icon: draft.icon,
        favorite: draft.favorite,
        node_version: draft.node_version,
        default_task_id: draft.default_task_id,
        tasks: draft.tasks,
    };
    let mut next = config.clone();
    next.projects.push(project.clone());
    validate_config(&next)?;
    Ok((next, project))
}

pub fn apply_update(
    config: &DevConfig,
    id: &str,
    draft: DevProjectDraft,
) -> Result<(DevConfig, DevProject), String> {
    let index = config
        .projects
        .iter()
        .position(|project| project.id == id)
        .ok_or_else(|| "开发项目不存在".to_string())?;
    let draft = normalize_draft(draft);
    validate_draft_fields(&draft)?;
    let new_task_ids: HashSet<&str> = draft.tasks.iter().map(|task| task.id.as_str()).collect();
    if let Some(workspace) = config.workspaces.iter().find(|workspace| {
        workspace
            .tasks
            .iter()
            .any(|task| task.project_id.trim() == id && !new_task_ids.contains(task.task_id.trim()))
    }) {
        fail!(
            "开发项目中存在被工作空间「{}」引用的任务，不能删除该任务",
            workspace.name
        );
    }
    if config
        .projects
        .iter()
        .any(|project| project.id != id && project.name.trim().eq_ignore_ascii_case(&draft.name))
    {
        return Err(format!("开发项目「{}」已存在", draft.name));
    }
    let project = DevProject {
        id: id.to_string(),
        name: draft.name,
        description: draft.description,
        group: draft.group,
        icon: draft.icon,
        favorite: draft.favorite,
        node_version: draft.node_version,
        default_task_id: draft.default_task_id,
        tasks: draft.tasks,
    };
    let mut next = config.clone();
    next.projects[index] = project.clone();
    validate_config(&next)?;
    Ok((next, project))
}

pub fn apply_delete(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    if let Some(site) = config
        .nginx_sites
        .iter()
        .find(|site| site.upstream_project_id.trim() == id)
    {
        fail!(
            "开发项目正被 Nginx 站点「{}」作为上游引用，请先修改或删除该站点",
            site.name
        );
    }
    if let Some(workspace) = config.workspaces.iter().find(|workspace| {
        workspace
            .tasks
            .iter()
            .any(|task| task.project_id.trim() == id)
    }) {
        fail!(
            "开发项目正被工作空间「{}」引用，请先修改或删除该工作空间",
            workspace.name
        );
    }
    let mut next = config.clone();
    let before = next.projects.len();
    next.projects.retain(|project| project.id != id);
    if next.projects.len() == before {
        return Err("开发项目不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn apply_favorite(
    config: &DevConfig,
    id: &str,
    favorite: bool,
) -> Result<(DevConfig, DevProject), String> {
    let mut next = config.clone();
    let project = next
        .projects
        .iter_mut()
        .find(|project| project.id == id)
        .ok_or_else(|| "开发项目不存在".to_string())?;
    project.favorite = favorite;
    let updated = project.clone();
    validate_config(&next)?;
    Ok((next, updated))
}

fn normalize_docker_host(host: &mut DockerHost) {
    if let DockerHost::Wsl { distro } = host {
        *distro = distro.trim().to_string();
    }
}

fn normalize_name_list(values: &mut Vec<String>) {
    for value in values.iter_mut() {
        *value = value.trim().to_string();
    }
    values.retain(|value| !value.is_empty());
    let mut seen = HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

pub fn normalize_container_draft(mut draft: DevContainerDraft) -> DevContainerDraft {
    draft.name = draft.name.trim().to_string();
    draft.description = draft.description.trim().to_string();
    normalize_docker_host(&mut draft.host);
    draft.container_id = draft.container_id.trim().to_string();
    draft.container_name = draft.container_name.trim().to_string();
    draft
}

pub fn normalize_compose_draft(mut draft: DevComposeDraft) -> DevComposeDraft {
    draft.name = draft.name.trim().to_string();
    draft.description = draft.description.trim().to_string();
    normalize_docker_host(&mut draft.host);
    draft.working_dir = draft.working_dir.trim().to_string();
    draft.compose_file = draft.compose_file.trim().to_string();
    draft.project_name = draft.project_name.trim().to_string();
    normalize_name_list(&mut draft.profiles);
    normalize_name_list(&mut draft.env_files);
    normalize_name_list(&mut draft.services);
    draft
}

pub fn normalize_nginx_site_draft(mut draft: DevNginxSiteDraft) -> DevNginxSiteDraft {
    draft.name = draft.name.trim().to_string();
    draft.description = draft.description.trim().to_string();
    draft.container_binding_id = draft.container_binding_id.trim().to_string();
    draft.compose_binding_id = draft.compose_binding_id.trim().to_string();
    draft.site_url = draft.site_url.trim().to_string();
    draft.upstream_url = draft.upstream_url.trim().to_string();
    draft.upstream_project_id = draft.upstream_project_id.trim().to_string();
    draft.upstream_task_id = draft.upstream_task_id.trim().to_string();
    draft
}

pub fn apply_create_container(
    config: &DevConfig,
    draft: DevContainerDraft,
) -> Result<(DevConfig, DevContainerBinding), String> {
    if config.containers.len() >= MAX_CONTAINER_BINDINGS {
        fail!("最多保存 {MAX_CONTAINER_BINDINGS} 个容器绑定");
    }
    let draft = normalize_container_draft(draft);
    let binding = DevContainerBinding {
        id: uuid::Uuid::new_v4().to_string(),
        name: draft.name,
        description: draft.description,
        host: draft.host,
        container_id: draft.container_id,
        container_name: draft.container_name,
    };
    let mut next = config.clone();
    next.containers.push(binding.clone());
    validate_config(&next)?;
    Ok((next, binding))
}

pub fn apply_update_container(
    config: &DevConfig,
    id: &str,
    draft: DevContainerDraft,
) -> Result<(DevConfig, DevContainerBinding), String> {
    let index = config
        .containers
        .iter()
        .position(|binding| binding.id == id)
        .ok_or_else(|| "容器绑定不存在".to_string())?;
    let draft = normalize_container_draft(draft);
    let binding = DevContainerBinding {
        id: id.to_string(),
        name: draft.name,
        description: draft.description,
        host: draft.host,
        container_id: draft.container_id,
        container_name: draft.container_name,
    };
    let mut next = config.clone();
    next.containers[index] = binding.clone();
    validate_config(&next)?;
    Ok((next, binding))
}

pub fn apply_delete_container(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    if let Some(site) = config
        .nginx_sites
        .iter()
        .find(|site| site.container_binding_id.trim() == id)
    {
        fail!(
            "容器绑定正被 Nginx 站点「{}」引用，请先修改或删除该站点",
            site.name
        );
    }
    let mut next = config.clone();
    let before = next.containers.len();
    next.containers.retain(|binding| binding.id != id);
    if next.containers.len() == before {
        return Err("容器绑定不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn apply_create_compose(
    config: &DevConfig,
    draft: DevComposeDraft,
) -> Result<(DevConfig, DevComposeBinding), String> {
    if config.compose_projects.len() >= MAX_COMPOSE_BINDINGS {
        fail!("最多保存 {MAX_COMPOSE_BINDINGS} 个 Compose 项目");
    }
    let draft = normalize_compose_draft(draft);
    let binding = DevComposeBinding {
        id: uuid::Uuid::new_v4().to_string(),
        name: draft.name,
        description: draft.description,
        host: draft.host,
        working_dir: draft.working_dir,
        compose_file: draft.compose_file,
        project_name: draft.project_name,
        profiles: draft.profiles,
        env_files: draft.env_files,
        services: draft.services,
    };
    let mut next = config.clone();
    next.compose_projects.push(binding.clone());
    validate_config(&next)?;
    Ok((next, binding))
}

pub fn apply_update_compose(
    config: &DevConfig,
    id: &str,
    draft: DevComposeDraft,
) -> Result<(DevConfig, DevComposeBinding), String> {
    let index = config
        .compose_projects
        .iter()
        .position(|binding| binding.id == id)
        .ok_or_else(|| "Compose 项目不存在".to_string())?;
    let draft = normalize_compose_draft(draft);
    let binding = DevComposeBinding {
        id: id.to_string(),
        name: draft.name,
        description: draft.description,
        host: draft.host,
        working_dir: draft.working_dir,
        compose_file: draft.compose_file,
        project_name: draft.project_name,
        profiles: draft.profiles,
        env_files: draft.env_files,
        services: draft.services,
    };
    let mut next = config.clone();
    next.compose_projects[index] = binding.clone();
    validate_config(&next)?;
    Ok((next, binding))
}

pub fn apply_delete_compose(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    if let Some(site) = config
        .nginx_sites
        .iter()
        .find(|site| site.compose_binding_id.trim() == id)
    {
        fail!(
            "Compose 项目正被 Nginx 站点「{}」引用，请先修改或删除该站点",
            site.name
        );
    }
    let mut next = config.clone();
    let before = next.compose_projects.len();
    next.compose_projects.retain(|binding| binding.id != id);
    if next.compose_projects.len() == before {
        return Err("Compose 项目不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn apply_create_nginx_site(
    config: &DevConfig,
    draft: DevNginxSiteDraft,
) -> Result<(DevConfig, DevNginxSite), String> {
    if config.nginx_sites.len() >= MAX_NGINX_SITES {
        fail!("最多保存 {MAX_NGINX_SITES} 个 Nginx 站点");
    }
    let draft = normalize_nginx_site_draft(draft);
    let site = DevNginxSite {
        id: uuid::Uuid::new_v4().to_string(),
        name: draft.name,
        description: draft.description,
        mode: draft.mode,
        container_binding_id: draft.container_binding_id,
        compose_binding_id: draft.compose_binding_id,
        site_url: draft.site_url,
        upstream_url: draft.upstream_url,
        upstream_project_id: draft.upstream_project_id,
        upstream_task_id: draft.upstream_task_id,
    };
    let mut next = config.clone();
    next.nginx_sites.push(site.clone());
    validate_config(&next)?;
    Ok((next, site))
}

pub fn apply_update_nginx_site(
    config: &DevConfig,
    id: &str,
    draft: DevNginxSiteDraft,
) -> Result<(DevConfig, DevNginxSite), String> {
    let index = config
        .nginx_sites
        .iter()
        .position(|site| site.id == id)
        .ok_or_else(|| "Nginx 站点不存在".to_string())?;
    let draft = normalize_nginx_site_draft(draft);
    let site = DevNginxSite {
        id: id.to_string(),
        name: draft.name,
        description: draft.description,
        mode: draft.mode,
        container_binding_id: draft.container_binding_id,
        compose_binding_id: draft.compose_binding_id,
        site_url: draft.site_url,
        upstream_url: draft.upstream_url,
        upstream_project_id: draft.upstream_project_id,
        upstream_task_id: draft.upstream_task_id,
    };
    let mut next = config.clone();
    next.nginx_sites[index] = site.clone();
    validate_config(&next)?;
    Ok((next, site))
}

pub fn apply_delete_nginx_site(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    if let Some(workspace) = config.workspaces.iter().find(|workspace| {
        workspace.tasks.iter().any(|task| {
            matches!(&task.readiness, DevReadiness::NginxSite { site_id } if site_id.trim() == id)
        })
    }) {
        fail!(
            "Nginx 站点正被工作空间「{}」的就绪检查引用，请先修改或删除该工作空间",
            workspace.name
        );
    }
    let mut next = config.clone();
    let before = next.nginx_sites.len();
    next.nginx_sites.retain(|site| site.id != id);
    if next.nginx_sites.len() == before {
        return Err("Nginx 站点不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn apply_create_scan_root(
    config: &DevConfig,
    draft: DevScanRootDraft,
) -> Result<(DevConfig, DevScanRoot), String> {
    if config.scan_roots.len() >= MAX_SCAN_ROOTS {
        fail!("最多保存 {MAX_SCAN_ROOTS} 个扫描根目录");
    }
    let mut location = draft.location;
    normalize_dev_location(&mut location);
    let root = DevScanRoot {
        id: uuid::Uuid::new_v4().to_string(),
        label: draft.label.trim().to_string(),
        path: normalize_scan_root_path(&location, &draft.path),
        location,
        max_depth: draft.max_depth,
        enabled: draft.enabled,
    };
    let mut next = config.clone();
    next.scan_roots.push(root.clone());
    validate_config(&next)?;
    Ok((next, root))
}

pub fn apply_update_scan_root(
    config: &DevConfig,
    id: &str,
    draft: DevScanRootDraft,
) -> Result<(DevConfig, DevScanRoot), String> {
    let index = config
        .scan_roots
        .iter()
        .position(|root| root.id == id)
        .ok_or_else(|| "扫描根目录不存在".to_string())?;
    let mut location = draft.location;
    normalize_dev_location(&mut location);
    let root = DevScanRoot {
        id: id.to_string(),
        label: draft.label.trim().to_string(),
        path: normalize_scan_root_path(&location, &draft.path),
        location,
        max_depth: draft.max_depth,
        enabled: draft.enabled,
    };
    let mut next = config.clone();
    next.scan_roots[index] = root.clone();
    validate_config(&next)?;
    Ok((next, root))
}

pub fn apply_set_scan_root_enabled(
    config: &DevConfig,
    id: &str,
    enabled: bool,
) -> Result<(DevConfig, DevScanRoot), String> {
    let index = config
        .scan_roots
        .iter()
        .position(|root| root.id == id)
        .ok_or_else(|| "扫描根目录不存在".to_string())?;
    let mut next = config.clone();
    next.scan_roots[index].enabled = enabled;
    validate_config(&next)?;
    let root = next.scan_roots[index].clone();
    Ok((next, root))
}

pub fn apply_delete_scan_root(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    let mut next = config.clone();
    let before = next.scan_roots.len();
    next.scan_roots.retain(|root| root.id != id);
    if next.scan_roots.len() == before {
        return Err("扫描根目录不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn normalize_workspace_draft(mut draft: DevWorkspaceDraft) -> DevWorkspaceDraft {
    draft.name = draft.name.trim().to_string();
    draft.description = draft.description.trim().to_string();
    if let Some(icon) = &mut draft.icon {
        *icon = icon.trim().to_string();
        if icon.is_empty() {
            draft.icon = None;
        }
    }
    for task in &mut draft.tasks {
        task.project_id = task.project_id.trim().to_string();
        task.task_id = task.task_id.trim().to_string();
        for dependency in &mut task.depends_on {
            dependency.project_id = dependency.project_id.trim().to_string();
            dependency.task_id = dependency.task_id.trim().to_string();
        }
        task.retry_interval_ms = task.retry_interval_ms.clamp(50, 60_000);
        if task.timeout_ms == 0 {
            task.timeout_ms = default_workspace_timeout_ms();
        }
        match &mut task.readiness {
            DevReadiness::Tcp { host, .. } => *host = host.trim().to_string(),
            DevReadiness::Http {
                url,
                expected_statuses,
            } => {
                *url = url.trim().to_string();
                expected_statuses.sort_unstable();
                expected_statuses.dedup();
            }
            DevReadiness::NginxSite { site_id } => *site_id = site_id.trim().to_string(),
            _ => {}
        }
    }
    draft
}

pub fn apply_create_workspace(
    config: &DevConfig,
    draft: DevWorkspaceDraft,
) -> Result<(DevConfig, DevWorkspace), String> {
    if config.workspaces.len() >= MAX_WORKSPACES {
        fail!("最多保存 {MAX_WORKSPACES} 个工作空间");
    }
    let draft = normalize_workspace_draft(draft);
    let workspace = DevWorkspace {
        id: uuid::Uuid::new_v4().to_string(),
        name: draft.name,
        description: draft.description,
        icon: draft.icon,
        favorite: draft.favorite,
        tasks: draft.tasks,
    };
    let mut next = config.clone();
    next.workspaces.push(workspace.clone());
    validate_config(&next)?;
    Ok((next, workspace))
}

pub fn apply_update_workspace(
    config: &DevConfig,
    id: &str,
    draft: DevWorkspaceDraft,
) -> Result<(DevConfig, DevWorkspace), String> {
    let index = config
        .workspaces
        .iter()
        .position(|workspace| workspace.id == id)
        .ok_or_else(|| "工作空间不存在".to_string())?;
    let draft = normalize_workspace_draft(draft);
    let workspace = DevWorkspace {
        id: id.to_string(),
        name: draft.name,
        description: draft.description,
        icon: draft.icon,
        favorite: draft.favorite,
        tasks: draft.tasks,
    };
    let mut next = config.clone();
    next.workspaces[index] = workspace.clone();
    validate_config(&next)?;
    Ok((next, workspace))
}

pub fn apply_delete_workspace(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    let mut next = config.clone();
    let before = next.workspaces.len();
    next.workspaces.retain(|workspace| workspace.id != id);
    if next.workspaces.len() == before {
        return Err("工作空间不存在".into());
    }
    validate_config(&next)?;
    Ok(next)
}

pub fn apply_favorite_workspace(
    config: &DevConfig,
    id: &str,
    favorite: bool,
) -> Result<(DevConfig, DevWorkspace), String> {
    let index = config
        .workspaces
        .iter()
        .position(|workspace| workspace.id == id)
        .ok_or_else(|| "工作空间不存在".to_string())?;
    let mut next = config.clone();
    next.workspaces[index].favorite = favorite;
    validate_config(&next)?;
    let workspace = next.workspaces[index].clone();
    Ok((next, workspace))
}

#[derive(Debug, Clone)]
pub struct DevStore {
    path: PathBuf,
    config: DevConfig,
    load_error: Option<String>,
}

impl DevStore {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = Self {
            path,
            config: DevConfig::default(),
            load_error: None,
        };
        store.reload();
        store
    }

    pub fn reload(&mut self) {
        match read_config(&self.path) {
            Ok(config) => {
                self.config = config;
                self.load_error = None;
            }
            Err(error) => {
                self.config = DevConfig::default();
                self.load_error = Some(error);
            }
        }
    }

    pub fn config(&self) -> &DevConfig {
        &self.config
    }

    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn replace_config(&mut self, config: DevConfig) -> Result<(), String> {
        if let Some(error) = &self.load_error {
            fail!("开发服务配置当前不可写：{error}");
        }
        validate_config(&config)?;
        persist_config(&self.path, &config)?;
        self.config = config;
        Ok(())
    }
}

fn read_config(path: &Path) -> Result<DevConfig, String> {
    if !path.exists() {
        return Ok(DevConfig::default());
    }
    let data = fs::read_to_string(path)
        .map_err(|_| "无法读取开发服务配置文件；原文件保持不变".to_string())?;
    let config: DevConfig = serde_json::from_str(&data)
        .map_err(|error| format!("开发服务配置文件无法解析（{error}）；原文件保持不变"))?;
    validate_config(&config)
        .map_err(|error| format!("开发服务配置内容无效（{error}）；原文件保持不变"))?;
    Ok(config)
}

fn persist_config(path: &Path, config: &DevConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| "无法创建开发服务配置目录".to_string())?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_path = parent.join(format!(".dev-services-{}.json.tmp", uuid::Uuid::new_v4()));
    let data = serde_json::to_string_pretty(config)
        .map_err(|error| format!("无法序列化开发服务配置：{error}"))?;
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(data.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("写入开发服务配置失败，未替换现有配置".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Directory;

    fn task(id: &str, name: &str) -> DevTask {
        DevTask {
            id: id.into(),
            name: name.into(),
            persistent: true,
            target: DevTarget::Wsl {
                distro: "Ubuntu".into(),
                working_dir: "~/projects/app".into(),
                shell: WslShell::Zsh,
                nvm_dir: None,
                program: "pnpm".into(),
                args: vec!["dev".into()],
            },
            node_version: NodeVersionPolicy::Auto,
            package_manager: PackageManagerPolicy::Auto,
        }
    }

    fn draft(name: &str) -> DevProjectDraft {
        let task_id = uuid::Uuid::new_v4().to_string();
        DevProjectDraft {
            name: name.into(),
            description: "前端开发服务".into(),
            group: "公司项目".into(),
            icon: Some("rocket".into()),
            favorite: false,
            node_version: NodeVersionPolicy::Auto,
            default_task_id: task_id.clone(),
            tasks: vec![task(&task_id, "启动开发服务")],
        }
    }

    #[test]
    fn create_update_filter_and_delete_roundtrip() {
        let (config, project) = apply_create(&DevConfig::default(), draft("商城前端")).unwrap();
        assert!(!project.id.is_empty());

        let mut second = draft("管理后台");
        second.favorite = true;
        second.tasks[0].name = "启动管理后台".into();
        let (config, second) = apply_create(&config, second).unwrap();

        let mut listed = config.projects.clone();
        sort_projects(&mut listed);
        assert_eq!(listed[0].id, second.id);
        assert!(matches_query(&listed[0], "管理后台 收藏"));
        assert!(matches_query(&listed[0], "ubuntu pnpm"));
        assert!(!matches_query(&listed[0], "不存在的条件"));

        let (config, updated) = apply_update(
            &config,
            &second.id,
            DevProjectDraft {
                name: "管理后台新版".into(),
                description: "已更新".into(),
                ..second_draft(&second)
            },
        )
        .unwrap();
        assert_eq!(updated.name, "管理后台新版");
        assert_eq!(config.projects.len(), 2);

        let (config, favored) = apply_favorite(&config, &project.id, true).unwrap();
        assert!(favored.favorite);
        let config = apply_delete(&config, &second.id).unwrap();
        assert_eq!(config.projects.len(), 1);
        assert_eq!(config.projects[0].id, project.id);
    }

    fn second_draft(project: &DevProject) -> DevProjectDraft {
        DevProjectDraft {
            name: project.name.clone(),
            description: project.description.clone(),
            group: project.group.clone(),
            icon: project.icon.clone(),
            favorite: project.favorite,
            node_version: project.node_version.clone(),
            default_task_id: project.default_task_id.clone(),
            tasks: project.tasks.clone(),
        }
    }

    #[test]
    fn validation_rejects_duplicates_invalid_tasks_and_bad_versions() {
        let config = DevConfig::default();
        assert!(apply_create(&config.clone(), draft("商城前端")).is_ok());
        let (config, _) = apply_create(&config, draft("商城前端")).unwrap();
        assert!(apply_create(&config, draft("商城前端")).is_err());

        let mut duplicate = draft("另一个");
        duplicate.tasks.push(task("task-2", "另一个名称"));
        duplicate.default_task_id = "missing".into();
        assert!(apply_create(&config, duplicate).is_err());

        let mut bad_default = draft("坏默认");
        bad_default.default_task_id = "missing".into();
        assert!(apply_create(&config, bad_default).is_err());

        let mut bad_wsl = draft("坏路径");
        if let DevTarget::Wsl { working_dir, .. } = &mut bad_wsl.tasks[0].target {
            *working_dir = "D:\\Projects\\app".into();
        }
        assert!(apply_create(&config, bad_wsl).is_err());

        let mut relative_wsl = draft("相对路径");
        if let DevTarget::Wsl { working_dir, .. } = &mut relative_wsl.tasks[0].target {
            *working_dir = "projects/app".into();
        }
        assert!(apply_create(&config, relative_wsl).is_err());

        let mut bad_version = draft("坏版本");
        bad_version.tasks[0].node_version = NodeVersionPolicy::Exact {
            version: "18.0.0 test".into(),
        };
        assert!(apply_create(&config, bad_version).is_err());

        let mut bad_version_chars = draft("带路径版本");
        bad_version_chars.tasks[0].node_version = NodeVersionPolicy::Exact {
            version: "../../18".into(),
        };
        assert!(apply_create(&config, bad_version_chars).is_err());

        let mut bad_args = draft("坏参数");
        bad_args.tasks[0].target = DevTarget::Windows {
            working_dir: "D:\\Projects\\app".into(),
            shell: WindowsShell::Powershell,
            program: "pnpm".into(),
            args: vec!["dev\nnext".into()],
        };
        assert!(apply_create(&config, bad_args).is_err());
    }

    #[test]
    fn preview_is_display_only_and_warns_about_wsl_unc_paths() {
        let mut value = task("task-1", "启动服务");
        value.target = DevTarget::Windows {
            working_dir: "\\\\wsl$\\Ubuntu\\home\\dev\\app".into(),
            shell: WindowsShell::Cmd,
            program: "pnpm".into(),
            args: vec!["dev".into(), "with space".into()],
        };
        let preview = preview_task("商城前端", &NodeVersionPolicy::Auto, &value);
        assert_eq!(preview.target, "Windows 本机 · CMD");
        assert_eq!(preview.command_line, "pnpm dev \"with space\"");
        assert_eq!(preview.warnings.len(), 2);
        assert!(preview.warnings[1].contains("Node.js 策略"));
        assert_eq!(preview.node_version, NodeVersionPolicy::Auto.label());
    }

    #[test]
    fn store_roundtrips_and_preserves_unrelated_proxy_config() {
        let dir = Directory::new();
        let proxy_path = dir.0.join("config.json");
        let proxy_bytes = b"{\"projects\":{}}\n";
        fs::write(&proxy_path, proxy_bytes).unwrap();
        let dev_path = dir.0.join("dev-services.json");

        let mut store = DevStore::open(&dev_path);
        assert!(store.load_error().is_none());
        let (config, project) = apply_create(store.config(), draft("商城前端")).unwrap();
        store.replace_config(config).unwrap();
        assert_eq!(fs::read(&proxy_path).unwrap(), proxy_bytes);

        let reopened = DevStore::open(&dev_path);
        assert!(reopened.load_error().is_none());
        assert_eq!(reopened.config().projects, vec![project]);
        let leftovers = fs::read_dir(&dir.0)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".dev-services-")
            })
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn corrupt_store_is_preserved_and_cannot_be_overwritten() {
        let dir = Directory::new();
        let path = dir.0.join("dev-services.json");
        fs::write(&path, b"{not valid json").unwrap();
        let mut store = DevStore::open(&path);
        assert!(store.load_error().is_some());
        assert!(store.replace_config(DevConfig::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{not valid json");

        fs::write(&path, serde_json::to_string(&DevConfig::default()).unwrap()).unwrap();
        store.reload();
        assert!(store.load_error().is_none());
        store.replace_config(DevConfig::default()).unwrap();
    }

    #[tokio::test]
    async fn service_persists_projects_without_editing_proxy_store() {
        let dir = Directory::new();
        let proxy_path = dir.0.join("config.json");
        let proxy = crate::model::Config::default();
        fs::write(&proxy_path, serde_json::to_string_pretty(&proxy).unwrap()).unwrap();
        let before = fs::read(&proxy_path).unwrap();
        let downloads = dir.0.join("downloads");
        fs::create_dir_all(&downloads).unwrap();
        let paths = crate::paths::Paths::custom(dir.0.clone(), dir.0.clone(), downloads);
        let state = crate::AppState::create(paths, crate::events::EventHub::new()).unwrap();

        let created = crate::service::create_dev_project(&state, draft("商城前端"))
            .await
            .unwrap();
        assert_eq!(
            crate::service::list_dev_projects(&state)
                .await
                .unwrap()
                .projects[0]
                .id,
            created.id
        );
        let reopened = DevStore::open(dir.0.join("dev-services.json"));
        assert_eq!(reopened.config().projects[0].id, created.id);
        assert_eq!(fs::read(&proxy_path).unwrap(), before);

        let mut updated_draft = second_draft(&created);
        updated_draft.name = "商城前端新版".into();
        updated_draft.tasks[0].name = "启动商城前端".into();
        let updated = crate::service::update_dev_project(&state, created.id.clone(), updated_draft)
            .await
            .unwrap();
        assert_eq!(updated.name, "商城前端新版");

        let second = crate::service::create_dev_project(&state, draft("管理后台"))
            .await
            .unwrap();
        let favored = crate::service::set_dev_project_favorite(&state, second.id.clone(), true)
            .await
            .unwrap();
        assert!(favored.favorite);
        let listed = crate::service::list_dev_projects(&state).await.unwrap();
        assert_eq!(listed.projects[0].id, second.id);
        assert_eq!(listed.projects[1].name, "商城前端新版");

        crate::service::delete_dev_project(&state, second.id.clone())
            .await
            .unwrap();
        let listed = crate::service::list_dev_projects(&state).await.unwrap();
        assert_eq!(listed.projects.len(), 1);
        assert_eq!(listed.projects[0].id, created.id);
        let reopened = DevStore::open(dir.0.join("dev-services.json"));
        assert_eq!(reopened.config().projects[0].name, "商城前端新版");
        assert_eq!(fs::read(&proxy_path).unwrap(), before);
    }

    #[test]
    fn legacy_config_defaults_new_toolchain_fields_and_project_inherit_is_rejected() {
        let legacy = r#"{
            "schema_version": 1,
            "projects": [{
                "id": "legacy-project",
                "name": "旧项目",
                "default_task_id": "task-1",
                "tasks": [{
                    "id": "task-1",
                    "name": "启动",
                    "target": {
                        "kind": "wsl",
                        "distro": "Ubuntu",
                        "working_dir": "~/app",
                        "shell": "bash",
                        "program": "node"
                    }
                }]
            }]
        }"#;
        let config: DevConfig = serde_json::from_str(legacy).unwrap();
        validate_config(&config).unwrap();
        let project = &config.projects[0];
        assert_eq!(project.node_version, NodeVersionPolicy::Auto);
        let task = &project.tasks[0];
        assert_eq!(task.node_version, NodeVersionPolicy::Auto);
        assert_eq!(task.package_manager, PackageManagerPolicy::Auto);
        assert!(task.persistent);
        assert!(matches!(&task.target, DevTarget::Wsl { nvm_dir: None, .. }));

        let mut invalid = config.clone();
        invalid.projects[0].node_version = NodeVersionPolicy::Inherit;
        assert!(validate_config(&invalid).is_err());
        invalid.projects[0].node_version = NodeVersionPolicy::Auto;
        invalid.projects[0].tasks[0].node_version = NodeVersionPolicy::Inherit;
        validate_config(&invalid).unwrap();
        let mut bad_nvm = invalid.clone();
        if let DevTarget::Wsl { nvm_dir, .. } = &mut bad_nvm.projects[0].tasks[0].target {
            *nvm_dir = Some("relative/nvm".into());
        }
        assert!(validate_config(&bad_nvm).is_err());
    }

    fn container_draft(name: &str) -> DevContainerDraft {
        DevContainerDraft {
            name: name.into(),
            description: "容器说明".into(),
            host: DockerHost::Wsl {
                distro: " Ubuntu ".into(),
            },
            container_id: " abc123def456 ".into(),
            container_name: " nginx ".into(),
        }
    }

    fn compose_draft(name: &str) -> DevComposeDraft {
        DevComposeDraft {
            name: name.into(),
            description: " Compose 说明 ".into(),
            host: DockerHost::Wsl {
                distro: "Ubuntu".into(),
            },
            working_dir: " ~/projects/app ".into(),
            compose_file: " compose.yaml ".into(),
            project_name: " mall ".into(),
            profiles: vec![" web ".into(), "web".into(), " ".into()],
            env_files: vec![" .env ".into(), " ".into()],
            services: vec![" web ".into(), " api ".into(), " ".into()],
        }
    }

    fn nginx_draft(name: &str, mode: NginxMode) -> DevNginxSiteDraft {
        DevNginxSiteDraft {
            name: name.into(),
            description: " 站点说明 ".into(),
            mode,
            container_binding_id: String::new(),
            compose_binding_id: String::new(),
            site_url: " http://shop.localhost:8080/ ".into(),
            upstream_url: String::new(),
            upstream_project_id: String::new(),
            upstream_task_id: String::new(),
        }
    }

    #[test]
    fn docker_resource_crud_normalization_and_reference_guards() {
        let (config, project) = apply_create(&DevConfig::default(), draft("商城后端")).unwrap();
        let task_id = project.default_task_id.clone();

        let (config, container) =
            apply_create_container(&config, container_draft(" 共享 Nginx ")).unwrap();
        assert_eq!(container.name, "共享 Nginx");
        assert_eq!(
            container.host,
            DockerHost::Wsl {
                distro: "Ubuntu".into()
            }
        );
        assert_eq!(container.container_id, "abc123def456");
        assert_eq!(container.container_name, "nginx");

        let (config, compose) =
            apply_create_compose(&config, compose_draft(" 商城 Compose ")).unwrap();
        assert_eq!(compose.name, "商城 Compose");
        assert_eq!(compose.description, "Compose 说明");
        assert_eq!(compose.working_dir, "~/projects/app");
        assert_eq!(compose.compose_file, "compose.yaml");
        assert_eq!(compose.project_name, "mall");
        assert_eq!(compose.profiles, vec!["web"]);
        assert_eq!(compose.env_files, vec![".env"]);
        assert_eq!(compose.services, vec!["web", "api"]);

        let mut shared = nginx_draft(" 商城前台 ", NginxMode::SharedContainer);
        shared.container_binding_id = format!(" {} ", container.id);
        let (config, shared_site) = apply_create_nginx_site(&config, shared).unwrap();
        assert_eq!(shared_site.name, "商城前台");
        assert_eq!(shared_site.container_binding_id, container.id);
        assert_eq!(shared_site.site_url, "http://shop.localhost:8080/");

        let mut compose_site = nginx_draft("商城 Compose 站点", NginxMode::Compose);
        compose_site.compose_binding_id = compose.id.clone();
        compose_site.site_url = "http://compose.localhost:8081/".into();
        let (config, compose_site) = apply_create_nginx_site(&config, compose_site).unwrap();

        let mut reverse = nginx_draft("商城 API 入口", NginxMode::ReverseProxy);
        reverse.container_binding_id = container.id.clone();
        reverse.upstream_url = " http://127.0.0.1:3000/ ".into();
        reverse.upstream_project_id = project.id.clone();
        reverse.upstream_task_id = task_id;
        let (config, reverse_site) = apply_create_nginx_site(&config, reverse).unwrap();
        assert_eq!(reverse_site.upstream_url, "http://127.0.0.1:3000/");
        validate_config(&config).unwrap();

        let (config, updated) = apply_update_container(
            &config,
            &container.id,
            DevContainerDraft {
                name: "共享 Nginx 新名".into(),
                ..container_draft("ignored")
            },
        )
        .unwrap();
        assert_eq!(updated.name, "共享 Nginx 新名");
        let (config, updated_compose) = apply_update_compose(
            &config,
            &compose.id,
            DevComposeDraft {
                services: vec!["api".into()],
                ..compose_draft("商城 Compose 新名")
            },
        )
        .unwrap();
        assert_eq!(updated_compose.services, vec!["api"]);
        let (config, updated_site) = apply_update_nginx_site(
            &config,
            &shared_site.id,
            DevNginxSiteDraft {
                name: "商城前台独立".into(),
                mode: NginxMode::IndependentContainer,
                container_binding_id: container.id.clone(),
                site_url: "https://shop.localhost:8443/".into(),
                ..nginx_draft("ignored", NginxMode::SharedContainer)
            },
        )
        .unwrap();
        assert_eq!(updated_site.mode, NginxMode::IndependentContainer);

        // Names are unique per resource kind, case-insensitively.
        let mut duplicate = container_draft("共享 nginx 新名");
        duplicate.container_id = "other".into();
        assert!(apply_create_container(&config, duplicate).is_err());
        let mut duplicate = compose_draft("商城 compose 新名");
        assert!(apply_create_compose(&config, duplicate.clone()).is_err());
        duplicate.name = "另一个 Compose".into();
        duplicate.project_name = "Bad Name".into();
        assert!(apply_create_compose(&config, duplicate).is_err());

        // Referential integrity protects resources still used by sites or upstream tasks.
        let err = apply_delete_container(&config, &container.id).unwrap_err();
        assert!(err.contains("商城前台独立"));
        let err = apply_delete_compose(&config, &compose.id).unwrap_err();
        assert!(err.contains("商城 Compose 站点"));
        let err = apply_delete(&config, &project.id).unwrap_err();
        assert!(err.contains("商城 API 入口"));
        let mut without_task = second_draft(&project);
        without_task.tasks.clear();
        without_task.default_task_id.clear();
        assert!(apply_update(&config, &project.id, without_task).is_err());

        // Site validation enforces mode-specific fields and URL safety.
        let mut bad = nginx_draft("缺容器", NginxMode::SharedContainer);
        bad.container_binding_id = "missing".into();
        assert!(apply_create_nginx_site(&config, bad).is_err());
        let mut bad = nginx_draft("混合字段", NginxMode::SharedContainer);
        bad.container_binding_id = container.id.clone();
        bad.compose_binding_id = compose.id.clone();
        assert!(apply_create_nginx_site(&config, bad).is_err());
        let mut bad = nginx_draft("缺上游", NginxMode::ReverseProxy);
        bad.container_binding_id = container.id.clone();
        assert!(apply_create_nginx_site(&config, bad).is_err());
        let mut bad = nginx_draft("坏上游任务", NginxMode::ReverseProxy);
        bad.container_binding_id = container.id.clone();
        bad.upstream_url = "http://127.0.0.1:3000/".into();
        bad.upstream_project_id = project.id.clone();
        bad.upstream_task_id = "missing-task".into();
        assert!(apply_create_nginx_site(&config, bad).is_err());
        let mut bad = nginx_draft("不完整上游任务", NginxMode::ReverseProxy);
        bad.container_binding_id = container.id.clone();
        bad.upstream_url = "http://127.0.0.1:3000/".into();
        bad.upstream_project_id = project.id.clone();
        assert!(apply_create_nginx_site(&config, bad).is_err());
        for url in [
            "ftp://shop.localhost/",
            "http://user:pass@shop.localhost/",
            "http://shop.localhost/#fragment",
            "not-a-url",
        ] {
            let mut bad = nginx_draft("坏站点 URL", NginxMode::SharedContainer);
            bad.container_binding_id = container.id.clone();
            bad.site_url = url.into();
            assert!(apply_create_nginx_site(&config, bad).is_err(), "{url}");
        }
        let mut bad = nginx_draft("坏上游 URL", NginxMode::ReverseProxy);
        bad.container_binding_id = container.id.clone();
        bad.upstream_url = "ws://127.0.0.1:3000/".into();
        assert!(apply_create_nginx_site(&config, bad).is_err());

        // Compose paths must match their execution environment.
        let mut bad = compose_draft("Windows 相对路径");
        bad.host = DockerHost::Windows;
        bad.working_dir = "projects\\app".into();
        assert!(apply_create_compose(&config, bad).is_err());
        let mut bad = compose_draft("Windows UNC 路径");
        bad.host = DockerHost::Windows;
        bad.working_dir = "\\\\server\\share\\app".into();
        assert!(apply_create_compose(&config, bad).is_err());
        let mut bad = compose_draft("WSL 相对路径");
        bad.host = DockerHost::Wsl {
            distro: "Ubuntu".into(),
        };
        bad.working_dir = "projects/app".into();
        assert!(apply_create_compose(&config, bad).is_err());
        let mut bad = compose_draft("坏容器 ID");
        bad.name = "未知".into();
        assert!(apply_create_container(
            &config,
            DevContainerDraft {
                container_id: "bad id/with spaces".into(),
                ..container_draft("坏容器 ID")
            }
        )
        .is_err());

        let config = apply_delete_nginx_site(&config, &reverse_site.id).unwrap();
        let config = apply_delete_nginx_site(&config, &compose_site.id).unwrap();
        let config = apply_delete_nginx_site(&config, &shared_site.id).unwrap();
        let config = apply_delete_compose(&config, &compose.id).unwrap();
        let config = apply_delete_container(&config, &container.id).unwrap();
        let config = apply_delete(&config, &project.id).unwrap();
        assert!(config.containers.is_empty());
        assert!(config.compose_projects.is_empty());
        assert!(config.nginx_sites.is_empty());
        assert!(config.projects.is_empty());
    }

    #[test]
    fn scan_root_crud_validates_location_path_depth_and_duplicates() {
        let config = DevConfig::default();
        let (config, windows_root) = apply_create_scan_root(
            &config,
            DevScanRootDraft {
                label: "  Windows 项目  ".into(),
                location: DevLocation::Windows,
                path: "D:/Work/Projects/".into(),
                max_depth: 4,
                enabled: true,
            },
        )
        .unwrap();
        assert_eq!(windows_root.label, "Windows 项目");
        assert_eq!(windows_root.path, "D:\\Work\\Projects");
        assert!(windows_root.enabled);

        let (config, wsl_root) = apply_create_scan_root(
            &config,
            DevScanRootDraft {
                label: "WSL".into(),
                location: DevLocation::Wsl {
                    distro: " Ubuntu ".into(),
                },
                path: "~/projects/".into(),
                max_depth: 6,
                enabled: false,
            },
        )
        .unwrap();
        assert_eq!(
            wsl_root.location,
            DevLocation::Wsl {
                distro: "Ubuntu".into()
            }
        );
        assert_eq!(wsl_root.path, "~/projects");
        assert!(!wsl_root.enabled);
        assert_eq!(config.scan_roots.len(), 2);

        // Same location + normalized path duplicate is rejected.
        assert!(apply_create_scan_root(
            &config,
            DevScanRootDraft {
                label: "重复".into(),
                location: DevLocation::Windows,
                path: "d:\\work\\projects\\".into(),
                ..DevScanRootDraft::default()
            }
        )
        .is_err());
        // Same path in another location is distinct.
        assert!(apply_create_scan_root(
            &config,
            DevScanRootDraft {
                label: "WSL 绝对路径".into(),
                location: DevLocation::Wsl {
                    distro: "Ubuntu".into(),
                },
                path: "/work/projects".into(),
                ..DevScanRootDraft::default()
            },
        )
        .is_ok());
        let (config, other_location) = apply_create_scan_root(
            &config,
            DevScanRootDraft {
                label: "另一个发行版".into(),
                location: DevLocation::Wsl {
                    distro: "Debian".into(),
                },
                path: "~/projects".into(),
                ..DevScanRootDraft::default()
            },
        )
        .unwrap();
        assert_eq!(other_location.path, "~/projects");

        for (location, path) in [
            (DevLocation::Windows, "relative\\dir"),
            (DevLocation::Windows, "\\\\server\\share"),
            (DevLocation::Windows, "D:\\work\\..\\secret"),
            (
                DevLocation::Wsl {
                    distro: "Ubuntu".into(),
                },
                "relative/path",
            ),
            (
                DevLocation::Wsl {
                    distro: "Ubuntu".into(),
                },
                "/home/../root",
            ),
            (DevLocation::Wsl { distro: " ".into() }, "/home/me"),
        ] {
            assert!(
                apply_create_scan_root(
                    &config,
                    DevScanRootDraft {
                        label: "坏路径".into(),
                        location,
                        path: path.into(),
                        ..DevScanRootDraft::default()
                    }
                )
                .is_err(),
                "{path}"
            );
        }
        for depth in [0, 9] {
            assert!(apply_create_scan_root(
                &config,
                DevScanRootDraft {
                    label: "坏深度".into(),
                    location: DevLocation::Wsl {
                        distro: "Ubuntu".into()
                    },
                    path: "/opt/apps".into(),
                    max_depth: depth,
                    enabled: true,
                }
            )
            .is_err());
        }

        let (config, updated) = apply_update_scan_root(
            &config,
            &windows_root.id,
            DevScanRootDraft {
                label: "Windows 新目录".into(),
                location: DevLocation::Windows,
                path: "E:\\Code\\".into(),
                max_depth: 5,
                enabled: true,
            },
        )
        .unwrap();
        assert_eq!(updated.path, "E:\\Code");
        assert_eq!(updated.max_depth, 5);
        let (config, disabled) = apply_set_scan_root_enabled(&config, &wsl_root.id, true).unwrap();
        assert!(disabled.enabled);
        let config = apply_delete_scan_root(&config, &wsl_root.id).unwrap();
        assert!(!config.scan_roots.iter().any(|root| root.id == wsl_root.id));
        assert!(apply_delete_scan_root(&config, &wsl_root.id).is_err());
        validate_config(&config).unwrap();
    }

    #[test]
    fn workspace_crud_validates_references_and_protects_shared_tasks() {
        let (config, project) = apply_create(
            &DevConfig::default(),
            DevProjectDraft {
                name: "API".into(),
                description: String::new(),
                group: String::new(),
                icon: None,
                favorite: false,
                node_version: NodeVersionPolicy::Auto,
                default_task_id: "api".into(),
                tasks: vec![task("api", "API"), task("build", "构建")],
            },
        )
        .unwrap();
        let (config, container) = apply_create_container(
            &config,
            DevContainerDraft {
                name: "Nginx".into(),
                host: DockerHost::Windows,
                container_id: "cid".into(),
                container_name: "nginx".into(),
                ..DevContainerDraft::default()
            },
        )
        .unwrap();
        let mut site_draft = DevNginxSiteDraft::default();
        site_draft.name = "前台".into();
        site_draft.mode = NginxMode::SharedContainer;
        site_draft.container_binding_id = container.id.clone();
        site_draft.site_url = "http://shop.localhost:8080/".into();
        let (config, site) = apply_create_nginx_site(&config, site_draft).unwrap();
        let api_ref = DevTaskRef {
            project_id: project.id.clone(),
            task_id: "api".into(),
        };
        let build_ref = DevTaskRef {
            project_id: project.id.clone(),
            task_id: "build".into(),
        };
        let make_task = |task_id: &str, depends_on: Vec<DevTaskRef>, readiness: DevReadiness| {
            DevWorkspaceTask {
                project_id: project.id.clone(),
                task_id: task_id.into(),
                depends_on,
                readiness,
                timeout_ms: 30_000,
                retry_count: 1,
                retry_interval_ms: 500,
            }
        };
        let draft = DevWorkspaceDraft {
            name: " 商城系统 ".into(),
            description: " 并行启动 ".into(),
            icon: Some(" layers ".into()),
            favorite: true,
            tasks: vec![
                make_task(
                    "api",
                    vec![],
                    DevReadiness::Http {
                        url: " http://127.0.0.1:8080/health ".into(),
                        expected_statuses: vec![204, 200, 200],
                    },
                ),
                make_task(
                    "build",
                    vec![api_ref.clone()],
                    DevReadiness::NginxSite {
                        site_id: site.id.clone(),
                    },
                ),
            ],
        };
        let (config, workspace) = apply_create_workspace(&config, draft.clone()).unwrap();
        assert_eq!(workspace.name, "商城系统");
        assert_eq!(workspace.icon.as_deref(), Some("layers"));
        assert!(workspace.favorite);
        assert_eq!(
            workspace.tasks[0].readiness,
            DevReadiness::Http {
                url: "http://127.0.0.1:8080/health".into(),
                expected_statuses: vec![200, 204],
            }
        );
        assert_eq!(workspace.tasks[1].depends_on, vec![api_ref.clone()]);

        assert!(apply_create_workspace(&config, draft.clone()).is_err());
        let mut duplicate = draft.clone();
        duplicate.name = "其他".into();
        duplicate
            .tasks
            .push(make_task("api", vec![], DevReadiness::Auto));
        assert!(apply_create_workspace(&config, duplicate).is_err());
        let mut bad_dep = draft.clone();
        bad_dep.name = "坏依赖".into();
        bad_dep.tasks[0].depends_on = vec![DevTaskRef {
            project_id: project.id.clone(),
            task_id: "missing".into(),
        }];
        assert!(apply_create_workspace(&config, bad_dep).is_err());

        let mut self_dep = draft.clone();
        self_dep.name = "自依赖".into();
        self_dep.tasks[1].depends_on = vec![build_ref.clone()];
        let (config, _self_workspace) = apply_create_workspace(&config, self_dep).unwrap();

        assert!(apply_delete(&config, &project.id)
            .unwrap_err()
            .contains("工作空间"));
        let mut without_build = second_draft(&project);
        without_build.tasks.retain(|task| task.id == "api");
        without_build.default_task_id = "api".into();
        assert!(apply_update(&config, &project.id, without_build)
            .unwrap_err()
            .contains("工作空间"));
        assert!(apply_delete_nginx_site(&config, &site.id)
            .unwrap_err()
            .contains("工作空间"));

        let (config, renamed) = apply_update_workspace(
            &config,
            &workspace.id,
            DevWorkspaceDraft {
                name: "商城系统新版".into(),
                ..draft
            },
        )
        .unwrap();
        assert_eq!(renamed.name, "商城系统新版");
        let (config, favorite) = apply_favorite_workspace(&config, &workspace.id, false).unwrap();
        assert!(!favorite.favorite);
        let config = apply_delete_workspace(&config, &workspace.id).unwrap();
        assert!(config
            .workspaces
            .iter()
            .all(|workspace| workspace.name != "商城系统新版"));
        validate_config(&config).unwrap();
    }

    #[test]
    fn docker_config_defaults_for_legacy_json_and_persists_resources() {
        let legacy: DevConfig =
            serde_json::from_str(r#"{"schema_version":1,"projects":[]}"#).unwrap();
        assert!(legacy.containers.is_empty());
        assert!(legacy.compose_projects.is_empty());
        assert!(legacy.nginx_sites.is_empty());
        assert!(legacy.scan_roots.is_empty());
        assert!(legacy.workspaces.is_empty());
        validate_config(&legacy).unwrap();
        let serialized = serde_json::to_string(&legacy).unwrap();
        let roundtrip: DevConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip, legacy);

        let dir = Directory::new();
        let path = dir.0.join("dev-services.json");
        let (config, container) =
            apply_create_container(&DevConfig::default(), container_draft("共享 Nginx")).unwrap();
        let (config, compose) =
            apply_create_compose(&config, compose_draft("商城 Compose")).unwrap();
        let mut site = nginx_draft("共享站点", NginxMode::SharedContainer);
        site.container_binding_id = container.id.clone();
        let (config, site) = apply_create_nginx_site(&config, site).unwrap();
        DevStore::open(&path)
            .replace_config(config.clone())
            .unwrap();
        let reopened = DevStore::open(&path);
        assert!(reopened.load_error().is_none());
        assert_eq!(reopened.config(), &config);
        assert_eq!(reopened.config().containers[0].id, container.id);
        assert_eq!(reopened.config().compose_projects[0].id, compose.id);
        assert_eq!(reopened.config().nginx_sites[0].id, site.id);
    }
}
