use crate::domain::{format_header_rules, has_proxy_route, parse_header_rules, parse_status_codes};
use crate::model::{Environment, HealthOverride, Project, ProxyOptions};

#[derive(Debug, Clone, Default)]
pub struct IconPickerState {
    pub value: Option<String>,
    pub query: String,
    pub emoji_tab: bool,
    pub custom_emoji: String,
}

impl IconPickerState {
    pub fn new(value: Option<String>) -> Self {
        Self {
            value,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProxyForm {
    pub connect_timeout_ms: String,
    pub response_timeout_ms: String,
    pub host: String,
    pub request_headers: String,
    pub response_headers: String,
}

fn parse_optional_u64(
    text: &str,
    min: u64,
    max: u64,
    message: &str,
) -> Result<Option<u64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value: u64 = text.parse().map_err(|_| message.to_string())?;
    if !(min..=max).contains(&value) {
        return Err(message.to_string());
    }
    Ok(Some(value))
}

impl ProxyForm {
    pub fn from_options(options: &ProxyOptions) -> Self {
        Self {
            connect_timeout_ms: options
                .connect_timeout_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            response_timeout_ms: options
                .response_timeout_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            host: options.host.clone().unwrap_or_default(),
            request_headers: format_header_rules(&options.request_headers),
            response_headers: format_header_rules(&options.response_headers),
        }
    }

    pub fn read(&self) -> Result<ProxyOptions, String> {
        Ok(ProxyOptions {
            connect_timeout_ms: parse_optional_u64(
                &self.connect_timeout_ms,
                100,
                300_000,
                "连接超时须为 100–300000 毫秒",
            )?,
            response_timeout_ms: parse_optional_u64(
                &self.response_timeout_ms,
                0,
                3_600_000,
                "响应头超时须为 0–3600000 毫秒",
            )?,
            host: {
                let host = self.host.trim();
                (!host.is_empty()).then(|| host.to_string())
            },
            request_headers: parse_header_rules(&self.request_headers)?,
            response_headers: parse_header_rules(&self.response_headers)?,
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct HealthForm {
    pub enabled: Option<bool>,
    pub path: String,
    pub timeout_ms: String,
    pub custom_statuses: bool,
    pub expected_statuses: String,
    pub fallback_to_root: Option<bool>,
}

impl HealthForm {
    pub fn from_override(value: &HealthOverride) -> Self {
        Self {
            enabled: value.enabled,
            path: value.path.clone().unwrap_or_default(),
            timeout_ms: value
                .timeout_ms
                .map(|value| value.to_string())
                .unwrap_or_default(),
            custom_statuses: value.expected_statuses.is_some(),
            expected_statuses: value
                .expected_statuses
                .as_ref()
                .map(|values| {
                    values
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default(),
            fallback_to_root: value.fallback_to_root,
        }
    }

    pub fn read(&self) -> Result<HealthOverride, String> {
        let timeout = parse_optional_u64(
            &self.timeout_ms,
            100,
            60_000,
            "健康检查超时须为 100–60000 毫秒",
        )?;
        let path = self.path.trim();
        Ok(HealthOverride {
            enabled: self.enabled,
            timeout_ms: timeout,
            path: (!path.is_empty()).then(|| path.to_string()),
            expected_statuses: self
                .custom_statuses
                .then(|| parse_status_codes(&self.expected_statuses))
                .transpose()?,
            fallback_to_root: self.fallback_to_root,
        })
    }
}

#[derive(Debug, Clone)]
pub struct ProjectForm {
    pub original: Option<Project>,
    pub name: String,
    pub listen: String,
    pub desc: String,
    pub icon: IconPickerState,
    pub enabled: bool,
    pub path_prefix: bool,
    pub strip_prefix: bool,
    pub route_prefix: String,
    pub rewrite_prefix: String,
    pub proxy: ProxyForm,
    pub health: HealthForm,
    pub preview_env: String,
    pub preview_path: String,
    pub error: Option<String>,
    pub saving: bool,
}

impl ProjectForm {
    pub fn new(project: Option<&Project>) -> Self {
        let environments = project
            .map(|project| project.environments.clone())
            .unwrap_or_default();
        let preview_env = project
            .map(|project| {
                if project.current.is_empty() || !environments.contains_key(&project.current) {
                    environments.keys().next().cloned().unwrap_or_default()
                } else {
                    project.current.clone()
                }
            })
            .unwrap_or_default();
        let preview_path = project
            .map(|project| {
                let entry = crate::domain::project_entry_url(project);
                let stripped = entry
                    .split_once("://")
                    .and_then(|(_, rest)| rest.split_once('/').map(|(_, path)| format!("/{path}")))
                    .unwrap_or_else(|| "/".into());
                stripped
            })
            .unwrap_or_else(|| "/".into());
        Self {
            original: project.cloned(),
            name: project
                .map(|project| project.name.clone())
                .unwrap_or_default(),
            listen: project
                .map(|project| project.listen.clone())
                .unwrap_or_default(),
            desc: project
                .map(|project| project.desc.clone())
                .unwrap_or_default(),
            icon: IconPickerState::new(project.and_then(|project| project.icon.clone())),
            enabled: project.map(|project| project.enabled).unwrap_or(true),
            path_prefix: project.map(|project| project.path_prefix).unwrap_or(false),
            strip_prefix: project.map(|project| project.strip_prefix).unwrap_or(true),
            route_prefix: project
                .map(|project| project.route_prefix.clone().unwrap_or_default())
                .unwrap_or_default(),
            rewrite_prefix: project
                .map(|project| project.rewrite_prefix.clone().unwrap_or_default())
                .unwrap_or_default(),
            proxy: ProxyForm::from_options(
                project
                    .map(|project| &project.proxy)
                    .unwrap_or(&ProxyOptions::default()),
            ),
            health: HealthForm::from_override(
                project
                    .map(|project| &project.health)
                    .unwrap_or(&HealthOverride::default()),
            ),
            preview_env,
            preview_path,
            error: None,
            saving: false,
        }
    }

    pub fn editing(&self) -> bool {
        self.original.is_some()
    }

    pub fn formatted_listen(&self) -> String {
        let value = self.listen.trim();
        if value.starts_with(':') {
            value.to_string()
        } else {
            format!(":{value}")
        }
    }

    pub fn draft(&self) -> Result<Project, String> {
        let original = self.original.as_ref();
        let environments = original
            .map(|project| project.environments.clone())
            .unwrap_or_default();
        let current = if environments.contains_key(&self.preview_env) {
            self.preview_env.clone()
        } else {
            original
                .map(|project| project.current.clone())
                .unwrap_or_default()
        };
        Ok(Project {
            icon: self.icon.value.clone(),
            proxy: self.proxy.read().unwrap_or_default(),
            health: self.health.read().unwrap_or_default(),
            route_prefix: {
                let value = self.route_prefix.trim();
                (!value.is_empty()).then(|| value.to_string())
            },
            rewrite_prefix: {
                let value = self.rewrite_prefix.trim();
                (!value.is_empty()).then(|| value.to_string())
            },
            name: self.name.trim().to_string(),
            listen: self.formatted_listen(),
            enabled: self.enabled,
            pinned: original.map(|project| project.pinned).unwrap_or(false),
            path_prefix: self.path_prefix,
            strip_prefix: self.path_prefix && self.strip_prefix,
            desc: self.desc.trim().to_string(),
            environments,
            current,
        })
    }

    pub fn validate(&self, projects: &[Project]) -> Result<Project, String> {
        if self.name.trim().is_empty() {
            return Err("请输入项目名称".into());
        }
        if !self.listen.trim().is_empty() {
            let value = self.listen.trim().trim_start_matches(':');
            let port: u16 = value
                .parse()
                .map_err(|_| "监听端口必须是 1–65535 的整数".to_string())?;
            if port == 0 {
                return Err("监听端口必须是 1–65535 的整数".into());
            }
        } else {
            return Err("请输入监听端口".into());
        }
        let name = self.name.trim();
        if name.contains(['/', '?', '#']) || name.chars().any(char::is_whitespace) {
            return Err("项目名称不能包含空白、/、?、#，启用前缀时也不能包含 *、{、}".into());
        }
        if self.path_prefix && name.contains(['*', '{', '}']) {
            return Err("项目名称不能包含空白、/、?、#，启用前缀时也不能包含 *、{、}".into());
        }
        let duplicate = projects.iter().any(|project| {
            project.name == name
                && self
                    .original
                    .as_ref()
                    .is_none_or(|original| original.name != project.name)
        });
        if duplicate {
            return Err("项目名称已存在，请使用其他名称".into());
        }
        let port = self
            .listen
            .trim()
            .trim_start_matches(':')
            .parse::<u16>()
            .unwrap();
        let shared: Vec<&Project> = projects
            .iter()
            .filter(|project| {
                project.name
                    != self
                        .original
                        .as_ref()
                        .map(|p| p.name.as_str())
                        .unwrap_or("")
                    && has_proxy_route(project)
                    && project.listen.trim_start_matches(':').parse::<u16>().ok() == Some(port)
            })
            .collect();
        if self.original.as_ref().is_some_and(has_proxy_route)
            && !shared.is_empty()
            && ((!self.path_prefix && self.route_prefix.trim().is_empty())
                || shared
                    .iter()
                    .any(|project| !project.path_prefix && project.route_prefix.is_none()))
        {
            return Err(
                "监听端口已被使用，请先为该端口所有启用项目设置路径前缀，或选择其他端口".into(),
            );
        }
        let proxy = self.proxy.read()?;
        let health = self.health.read()?;
        let mut project = self.draft()?;
        project.proxy = proxy;
        project.health = health;
        Ok(project)
    }
}

#[derive(Debug, Clone)]
pub struct EnvironmentForm {
    pub original_name: Option<String>,
    pub project: String,
    pub seed_source: Option<String>,
    pub name: String,
    pub addr: String,
    pub desc: String,
    pub icon: IconPickerState,
    pub insecure_skip_verify: bool,
    pub protected: bool,
    pub proxy: ProxyForm,
    pub health: HealthForm,
    pub error: Option<String>,
    pub saving: bool,
}

impl EnvironmentForm {
    pub fn new(
        project: &str,
        editing_name: Option<&str>,
        editing: Option<&Environment>,
        seed: Option<(&str, &str, &Environment)>,
    ) -> Self {
        let source = editing.or_else(|| seed.map(|(_, _, env)| env));
        let name = editing_name
            .map(String::from)
            .or_else(|| seed.map(|(_, suggested, _)| suggested.to_string()))
            .unwrap_or_default();
        Self {
            original_name: editing_name.map(String::from),
            project: project.to_string(),
            seed_source: seed.map(|(source, _, _)| source.to_string()),
            name,
            addr: source.map(|env| env.addr.clone()).unwrap_or_default(),
            desc: source.map(|env| env.desc.clone()).unwrap_or_default(),
            icon: IconPickerState::new(source.and_then(|env| env.icon.clone())),
            insecure_skip_verify: source.map(|env| env.insecure_skip_verify).unwrap_or(true),
            protected: source.map(|env| env.protected).unwrap_or(false),
            proxy: ProxyForm::from_options(
                source
                    .map(|env| &env.proxy)
                    .unwrap_or(&ProxyOptions::default()),
            ),
            health: HealthForm::from_override(
                source
                    .map(|env| &env.health)
                    .unwrap_or(&HealthOverride::default()),
            ),
            error: None,
            saving: false,
        }
    }

    pub fn editing(&self) -> bool {
        self.original_name.is_some()
    }

    pub fn compose(&self) -> Result<Environment, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("请输入环境名称".into());
        }
        if name.contains(['/', '?', '#']) || name.chars().any(char::is_whitespace) {
            return Err("环境名称不能包含空白、/、?、#".into());
        }
        let addr = self.addr.trim();
        if addr.is_empty() {
            return Err("请输入后端地址".into());
        }
        let formatted = if addr.starts_with("http://") || addr.starts_with("https://") {
            addr.to_string()
        } else {
            format!("http://{addr}")
        };
        let url = url::Url::parse(&formatted).map_err(|_| {
            "地址格式不正确，示例: http://example.com 或 https://10.0.1.10:8080".to_string()
        })?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none_or(str::is_empty)
            || url.query().is_some()
            || url.fragment().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("后端地址支持路径，但不能包含用户名、密码、查询参数或片段".into());
        }
        Ok(Environment {
            icon: self.icon.value.clone(),
            proxy: self.proxy.read()?,
            health: self.health.read()?,
            addr: formatted,
            desc: self.desc.trim().to_string(),
            insecure_skip_verify: self.insecure_skip_verify,
            protected: self.protected,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevTaskTarget {
    Windows,
    Wsl,
}

impl DevTaskTarget {
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Wsl => "WSL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevNodeMode {
    Auto,
    Inherit,
    EnvironmentDefault,
    Exact,
}

fn node_policy_from_fields(mode: DevNodeMode, version: &str) -> crate::dev::NodeVersionPolicy {
    match mode {
        DevNodeMode::Auto => crate::dev::NodeVersionPolicy::Auto,
        DevNodeMode::Inherit => crate::dev::NodeVersionPolicy::Inherit,
        DevNodeMode::EnvironmentDefault => crate::dev::NodeVersionPolicy::EnvironmentDefault,
        DevNodeMode::Exact => crate::dev::NodeVersionPolicy::Exact {
            version: version.trim().to_string(),
        },
    }
}

fn node_fields_from_policy(policy: &crate::dev::NodeVersionPolicy) -> (DevNodeMode, String) {
    match policy {
        crate::dev::NodeVersionPolicy::Auto => (DevNodeMode::Auto, String::new()),
        crate::dev::NodeVersionPolicy::Inherit => (DevNodeMode::Inherit, String::new()),
        crate::dev::NodeVersionPolicy::EnvironmentDefault => {
            (DevNodeMode::EnvironmentDefault, String::new())
        }
        crate::dev::NodeVersionPolicy::Exact { version } => (DevNodeMode::Exact, version.clone()),
    }
}

#[derive(Debug, Clone)]
pub struct DevTaskForm {
    pub id: String,
    pub name: String,
    pub persistent: bool,
    pub target: DevTaskTarget,
    pub windows_dir: String,
    pub windows_shell: crate::dev::WindowsShell,
    pub wsl_distro: String,
    pub wsl_dir: String,
    pub wsl_shell: crate::dev::WslShell,
    pub wsl_nvm_dir: String,
    pub program: String,
    pub args_text: String,
    pub node_mode: DevNodeMode,
    pub node_version: String,
    pub package_manager: crate::dev::PackageManagerPolicy,
}

impl DevTaskForm {
    pub fn new() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: "默认任务".into(),
            persistent: true,
            target: DevTaskTarget::Windows,
            windows_dir: String::new(),
            windows_shell: crate::dev::WindowsShell::Direct,
            wsl_distro: String::new(),
            wsl_dir: String::new(),
            wsl_shell: crate::dev::WslShell::Bash,
            wsl_nvm_dir: String::new(),
            program: String::new(),
            args_text: String::new(),
            node_mode: DevNodeMode::Auto,
            node_version: String::new(),
            package_manager: crate::dev::PackageManagerPolicy::Auto,
        }
    }

    pub fn from_task(task: &crate::dev::DevTask) -> Self {
        let mut form = Self::new();
        form.id = task.id.clone();
        form.name = task.name.clone();
        form.persistent = task.persistent;
        form.program = match &task.target {
            crate::dev::DevTarget::Windows {
                working_dir,
                shell,
                program,
                args,
            } => {
                form.target = DevTaskTarget::Windows;
                form.windows_dir = working_dir.clone();
                form.windows_shell = *shell;
                form.args_text = args.join("\n");
                program.clone()
            }
            crate::dev::DevTarget::Wsl {
                distro,
                working_dir,
                shell,
                nvm_dir,
                program,
                args,
            } => {
                form.target = DevTaskTarget::Wsl;
                form.wsl_distro = distro.clone();
                form.wsl_dir = working_dir.clone();
                form.wsl_shell = *shell;
                form.wsl_nvm_dir = nvm_dir.clone().unwrap_or_default();
                form.args_text = args.join("\n");
                program.clone()
            }
        };
        let (node_mode, node_version) = node_fields_from_policy(&task.node_version);
        form.node_mode = node_mode;
        form.node_version = node_version;
        form.package_manager = task.package_manager;
        form
    }

    pub fn to_task(&self) -> Result<crate::dev::DevTask, String> {
        let args: Vec<String> = self
            .args_text
            .lines()
            .map(|line| line.trim_end_matches('\r'))
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string)
            .collect();
        let target = match self.target {
            DevTaskTarget::Windows => crate::dev::DevTarget::Windows {
                working_dir: self.windows_dir.trim().to_string(),
                shell: self.windows_shell,
                program: self.program.trim().to_string(),
                args,
            },
            DevTaskTarget::Wsl => crate::dev::DevTarget::Wsl {
                distro: self.wsl_distro.trim().to_string(),
                working_dir: self.wsl_dir.trim().to_string(),
                shell: self.wsl_shell,
                nvm_dir: {
                    let value = self.wsl_nvm_dir.trim();
                    (!value.is_empty()).then(|| value.to_string())
                },
                program: self.program.trim().to_string(),
                args,
            },
        };
        let node_version = node_policy_from_fields(self.node_mode, &self.node_version);
        let task = crate::dev::DevTask {
            id: self.id.clone(),
            name: self.name.trim().to_string(),
            persistent: self.persistent,
            target,
            node_version,
            package_manager: self.package_manager,
        };
        crate::dev::validate_task(&task)?;
        Ok(task)
    }
}

#[derive(Debug, Clone)]
pub struct DevProjectForm {
    pub original_id: Option<String>,
    pub name: String,
    pub description: String,
    pub group: String,
    pub icon: IconPickerState,
    pub favorite: bool,
    pub node_mode: DevNodeMode,
    pub node_version: String,
    pub tasks: Vec<DevTaskForm>,
    pub selected_task: usize,
    pub default_task_id: String,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevProjectForm {
    pub fn new() -> Self {
        let task = DevTaskForm::new();
        let default_task_id = task.id.clone();
        Self {
            original_id: None,
            name: String::new(),
            description: String::new(),
            group: String::new(),
            icon: IconPickerState::default(),
            favorite: false,
            node_mode: DevNodeMode::Auto,
            node_version: String::new(),
            tasks: vec![task],
            selected_task: 0,
            default_task_id,
            error: None,
            saving: false,
        }
    }

    pub fn from_project(project: &crate::dev::DevProject) -> Self {
        let mut tasks: Vec<DevTaskForm> =
            project.tasks.iter().map(DevTaskForm::from_task).collect();
        if tasks.is_empty() {
            tasks.push(DevTaskForm::new());
        }
        let default_task_id = if tasks.iter().any(|task| task.id == project.default_task_id) {
            project.default_task_id.clone()
        } else {
            tasks[0].id.clone()
        };
        let selected_task = tasks
            .iter()
            .position(|task| task.id == default_task_id)
            .unwrap_or(0);
        let (node_mode, node_version) = match &project.node_version {
            crate::dev::NodeVersionPolicy::Inherit => (DevNodeMode::Auto, String::new()),
            policy => node_fields_from_policy(policy),
        };
        Self {
            original_id: Some(project.id.clone()),
            name: project.name.clone(),
            description: project.description.clone(),
            group: project.group.clone(),
            icon: IconPickerState::new(project.icon.clone()),
            favorite: project.favorite,
            node_mode,
            node_version,
            tasks,
            selected_task,
            default_task_id,
            error: None,
            saving: false,
        }
    }

    pub fn editing(&self) -> bool {
        self.original_id.is_some()
    }

    pub fn add_task(&mut self) {
        let task = DevTaskForm::new();
        if self.default_task_id.is_empty() {
            self.default_task_id = task.id.clone();
        }
        self.selected_task = self.tasks.len();
        self.tasks.push(task);
    }

    pub fn remove_task(&mut self, index: usize) {
        if self.tasks.len() <= 1 || index >= self.tasks.len() {
            return;
        }
        let removed = self.tasks.remove(index);
        if self.default_task_id == removed.id {
            self.default_task_id = self
                .tasks
                .first()
                .map(|task| task.id.clone())
                .unwrap_or_default();
        }
        if self.selected_task >= self.tasks.len() {
            self.selected_task = self.tasks.len() - 1;
        } else if self.selected_task > index {
            self.selected_task -= 1;
        }
    }

    pub fn set_default_task(&mut self, index: usize) {
        if let Some(task) = self.tasks.get(index) {
            self.default_task_id = task.id.clone();
        }
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevProjectDraft, String> {
        let tasks: Vec<crate::dev::DevTask> = self
            .tasks
            .iter()
            .map(DevTaskForm::to_task)
            .collect::<Result<_, _>>()?;
        let default_task_id = if tasks.iter().any(|task| task.id == self.default_task_id) {
            self.default_task_id.clone()
        } else {
            tasks
                .first()
                .map(|task| task.id.clone())
                .unwrap_or_default()
        };
        let draft = crate::dev::DevProjectDraft {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            group: self.group.trim().to_string(),
            icon: self.icon.value.clone(),
            favorite: self.favorite,
            node_version: node_policy_from_fields(self.node_mode, &self.node_version),
            default_task_id,
            tasks,
        };
        crate::dev::validate_draft_fields(&draft)?;
        Ok(draft)
    }

    pub fn preview_selected(&self) -> Result<crate::dev::DevExecutionPreview, String> {
        let task = self
            .tasks
            .get(self.selected_task)
            .ok_or_else(|| "请先选择一个启动任务".to_string())?
            .to_task()?;
        let name = if self.name.trim().is_empty() {
            "未命名项目"
        } else {
            self.name.trim()
        };
        let project_node_version = node_policy_from_fields(self.node_mode, &self.node_version);
        Ok(crate::dev::preview_task(name, &project_node_version, &task))
    }
}

#[cfg(test)]
mod dev_form_tests {
    use super::*;
    use crate::dev::{DevConfig, DevProjectDraft, DevTarget, DevTask, NodeVersionPolicy, WslShell};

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
            package_manager: crate::dev::PackageManagerPolicy::Auto,
        }
    }

    #[test]
    fn form_roundtrips_multiple_tasks_default_and_args() {
        let first_id = "task-1".to_string();
        let second_id = "task-2".to_string();
        let draft = DevProjectDraft {
            name: " 商城前端 ".into(),
            description: " 前端开发 ".into(),
            group: " 公司项目 ".into(),
            icon: Some("rocket".into()),
            favorite: true,
            node_version: NodeVersionPolicy::Auto,
            default_task_id: first_id.clone(),
            tasks: vec![
                task(&first_id, "启动开发服务"),
                task(&second_id, "运行测试"),
            ],
        };
        let (_, project) = crate::dev::apply_create(&DevConfig::default(), draft.clone()).unwrap();
        let mut form = DevProjectForm::from_project(&project);
        assert_eq!(form.tasks.len(), 2);
        assert_eq!(form.default_task_id, first_id);
        let form_draft = form.to_draft().unwrap();
        assert_eq!(form_draft.name, "商城前端");
        assert_eq!(form_draft.group, "公司项目");
        assert_eq!(form_draft.default_task_id, first_id);

        form.set_default_task(1);
        assert_eq!(form.to_draft().unwrap().default_task_id, second_id);

        form.tasks[0].args_text = "dev\n--host\n\n127.0.0.1\r\n".into();
        let parsed = form.tasks[0].to_task().unwrap();
        assert_eq!(
            parsed.target.args().to_vec(),
            vec![
                "dev".to_string(),
                "--host".to_string(),
                "127.0.0.1".to_string()
            ]
        );
        form.selected_task = 0;
        assert!(form.preview_selected().is_ok());

        form.remove_task(1);
        assert_eq!(form.tasks.len(), 1);
        assert_eq!(form.default_task_id, first_id);
        form.add_task();
        assert_eq!(form.tasks.len(), 2);
        assert_eq!(form.selected_task, 1);
    }

    #[test]
    fn form_reports_incomplete_task_and_missing_wsl_distro() {
        let mut form = DevProjectForm::new();
        form.name = "demo".into();
        assert!(form.to_draft().is_err());

        form.tasks[0].name = "启动".into();
        form.tasks[0].target = DevTaskTarget::Wsl;
        form.tasks[0].wsl_dir = "~/app".into();
        form.tasks[0].program = "pnpm".into();
        form.tasks[0].args_text = "dev".into();
        assert!(form.to_draft().is_err());

        form.tasks[0].wsl_distro = "Ubuntu".into();
        assert!(form.to_draft().is_ok());
    }

    #[test]
    fn node_package_manager_and_wsl_nvm_dir_roundtrip_through_project_form() {
        let mut form = DevProjectForm::new();
        form.name = "工具链项目".into();
        form.node_mode = DevNodeMode::Exact;
        form.node_version = "18.20.8".into();
        {
            let task = &mut form.tasks[0];
            task.name = "启动前端".into();
            task.target = DevTaskTarget::Wsl;
            task.wsl_distro = "Ubuntu".into();
            task.wsl_dir = "~/projects/web".into();
            task.wsl_nvm_dir = "~/custom-nvm".into();
            task.program = "pnpm".into();
            task.args_text = "dev\n--host 127.0.0.1".into();
            task.node_mode = DevNodeMode::Inherit;
            task.package_manager = crate::dev::PackageManagerPolicy::Pnpm;
        }
        let draft = form.to_draft().unwrap();
        assert_eq!(
            draft.node_version,
            NodeVersionPolicy::Exact {
                version: "18.20.8".into()
            }
        );
        assert_eq!(draft.tasks[0].node_version, NodeVersionPolicy::Inherit);
        assert_eq!(
            draft.tasks[0].package_manager,
            crate::dev::PackageManagerPolicy::Pnpm
        );
        assert!(matches!(
            &draft.tasks[0].target,
            DevTarget::Wsl { nvm_dir: Some(dir), .. } if dir == "~/custom-nvm"
        ));
        let (_, project) = crate::dev::apply_create(&DevConfig::default(), draft.clone()).unwrap();
        let loaded = DevProjectForm::from_project(&project);
        assert_eq!(loaded.node_mode, DevNodeMode::Exact);
        assert_eq!(loaded.node_version, "18.20.8");
        assert_eq!(loaded.tasks[0].node_mode, DevNodeMode::Inherit);
        assert_eq!(loaded.tasks[0].wsl_nvm_dir, "~/custom-nvm");
        assert_eq!(
            loaded.tasks[0].package_manager,
            crate::dev::PackageManagerPolicy::Pnpm
        );
        let preview = loaded.preview_selected().unwrap();
        assert_eq!(
            preview.node_version,
            NodeVersionPolicy::Exact {
                version: "18.20.8".into()
            }
            .label()
        );
        assert!(preview
            .warnings
            .iter()
            .any(|warning| warning.contains("pnpm")));
        let roundtrip = loaded.to_draft().unwrap();
        assert_eq!(roundtrip.node_version, draft.node_version);
        assert_eq!(roundtrip.tasks[0].target, draft.tasks[0].target);
    }
}

// ---- Docker / Compose / Nginx forms ----

fn split_name_list(text: &str) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for value in text
        .split(|ch: char| ch == ',' || ch == '\n' || ch == '\r' || ch.is_whitespace())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !values.iter().any(|existing| existing == value) {
            values.push(value.to_string());
        }
    }
    values
}

fn split_line_list(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.trim().trim_end_matches('\r'))
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone)]
pub struct DevContainerFormState {
    pub original_id: Option<String>,
    pub name: String,
    pub description: String,
    pub host_wsl: bool,
    pub wsl_distro: String,
    pub container_id: String,
    pub container_name: String,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevContainerFormState {
    pub fn new() -> Self {
        Self {
            original_id: None,
            name: String::new(),
            description: String::new(),
            host_wsl: false,
            wsl_distro: String::new(),
            container_id: String::new(),
            container_name: String::new(),
            error: None,
            saving: false,
        }
    }

    pub fn from_binding(binding: &crate::dev::DevContainerBinding) -> Self {
        Self {
            original_id: Some(binding.id.clone()),
            name: binding.name.clone(),
            description: binding.description.clone(),
            host_wsl: matches!(binding.host, crate::dev::DockerHost::Wsl { .. }),
            wsl_distro: match &binding.host {
                crate::dev::DockerHost::Windows => String::new(),
                crate::dev::DockerHost::Wsl { distro } => distro.clone(),
            },
            container_id: binding.container_id.clone(),
            container_name: binding.container_name.clone(),
            error: None,
            saving: false,
        }
    }

    pub fn prefilled(
        host: crate::dev::DockerHost,
        container_id: &str,
        container_name: &str,
    ) -> Self {
        let mut form = Self::new();
        form.host_wsl = matches!(host, crate::dev::DockerHost::Wsl { .. });
        if let crate::dev::DockerHost::Wsl { distro } = host {
            form.wsl_distro = distro;
        }
        form.container_id = container_id.to_string();
        form.container_name = container_name.to_string();
        form.name = container_name.to_string();
        form
    }

    pub fn host(&self) -> crate::dev::DockerHost {
        if self.host_wsl {
            crate::dev::DockerHost::Wsl {
                distro: self.wsl_distro.trim().to_string(),
            }
        } else {
            crate::dev::DockerHost::Windows
        }
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevContainerDraft, String> {
        if self.name.trim().is_empty() {
            return Err("请输入绑定名称".into());
        }
        if self.container_id.trim().is_empty() {
            return Err("请选择或填写容器名称或完整 ID".into());
        }
        Ok(crate::dev::DevContainerDraft {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            host: self.host(),
            container_id: self.container_id.trim().to_string(),
            container_name: self.container_name.trim().to_string(),
        })
    }

    pub fn preview_label(&self) -> String {
        self.name.trim().to_string()
    }
}

#[derive(Debug, Clone)]
pub struct DevComposeFormState {
    pub original_id: Option<String>,
    pub name: String,
    pub description: String,
    pub host_wsl: bool,
    pub wsl_distro: String,
    pub working_dir: String,
    pub compose_file: String,
    pub project_name: String,
    pub profiles_text: String,
    pub env_files_text: String,
    pub services_text: String,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevComposeFormState {
    pub fn new() -> Self {
        Self {
            original_id: None,
            name: String::new(),
            description: String::new(),
            host_wsl: false,
            wsl_distro: String::new(),
            working_dir: String::new(),
            compose_file: "compose.yaml".into(),
            project_name: String::new(),
            profiles_text: String::new(),
            env_files_text: String::new(),
            services_text: String::new(),
            error: None,
            saving: false,
        }
    }

    pub fn from_binding(binding: &crate::dev::DevComposeBinding) -> Self {
        Self {
            original_id: Some(binding.id.clone()),
            name: binding.name.clone(),
            description: binding.description.clone(),
            host_wsl: matches!(binding.host, crate::dev::DockerHost::Wsl { .. }),
            wsl_distro: match &binding.host {
                crate::dev::DockerHost::Windows => String::new(),
                crate::dev::DockerHost::Wsl { distro } => distro.clone(),
            },
            working_dir: binding.working_dir.clone(),
            compose_file: binding.compose_file.clone(),
            project_name: binding.project_name.clone(),
            profiles_text: binding.profiles.join(", "),
            env_files_text: binding.env_files.join("\n"),
            services_text: binding.services.join(", "),
            error: None,
            saving: false,
        }
    }

    pub fn host(&self) -> crate::dev::DockerHost {
        if self.host_wsl {
            crate::dev::DockerHost::Wsl {
                distro: self.wsl_distro.trim().to_string(),
            }
        } else {
            crate::dev::DockerHost::Windows
        }
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevComposeDraft, String> {
        if self.name.trim().is_empty() {
            return Err("请输入 Compose 项目名称".into());
        }
        if self.working_dir.trim().is_empty() {
            return Err("请输入工作目录".into());
        }
        if self.compose_file.trim().is_empty() {
            return Err("请输入 Compose 配置文件".into());
        }
        Ok(crate::dev::DevComposeDraft {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            host: self.host(),
            working_dir: self.working_dir.trim().to_string(),
            compose_file: self.compose_file.trim().to_string(),
            project_name: self.project_name.trim().to_string(),
            profiles: split_name_list(&self.profiles_text),
            env_files: split_line_list(&self.env_files_text),
            services: split_name_list(&self.services_text),
        })
    }
}

#[derive(Debug, Clone)]
pub struct DevNginxFormState {
    pub original_id: Option<String>,
    pub name: String,
    pub description: String,
    pub mode: crate::dev::NginxMode,
    pub container_options: Vec<(String, String)>,
    pub container_binding_id: String,
    pub compose_options: Vec<(String, String)>,
    pub compose_binding_id: String,
    pub site_url: String,
    pub upstream_url: String,
    pub upstream_options: Vec<(String, String, String)>,
    pub upstream_project_id: String,
    pub upstream_task_id: String,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevNginxFormState {
    pub fn new(
        containers: Vec<(String, String)>,
        composes: Vec<(String, String)>,
        upstreams: Vec<(String, String, String)>,
    ) -> Self {
        let mut form = Self {
            original_id: None,
            name: String::new(),
            description: String::new(),
            mode: crate::dev::NginxMode::SharedContainer,
            container_options: containers,
            container_binding_id: String::new(),
            compose_options: composes,
            compose_binding_id: String::new(),
            site_url: String::new(),
            upstream_url: String::new(),
            upstream_options: upstreams,
            upstream_project_id: String::new(),
            upstream_task_id: String::new(),
            error: None,
            saving: false,
        };
        if let Some((id, _)) = form.container_options.first() {
            form.container_binding_id = id.clone();
        }
        if let Some((id, _)) = form.compose_options.first() {
            form.compose_binding_id = id.clone();
        }
        form
    }

    pub fn from_site(
        site: &crate::dev::DevNginxSite,
        containers: Vec<(String, String)>,
        composes: Vec<(String, String)>,
        upstreams: Vec<(String, String, String)>,
    ) -> Self {
        let mut form = Self::new(containers, composes, upstreams);
        form.original_id = Some(site.id.clone());
        form.name = site.name.clone();
        form.description = site.description.clone();
        form.mode = site.mode;
        if form
            .container_options
            .iter()
            .any(|(id, _)| id == &site.container_binding_id)
        {
            form.container_binding_id = site.container_binding_id.clone();
        }
        if form
            .compose_options
            .iter()
            .any(|(id, _)| id == &site.compose_binding_id)
        {
            form.compose_binding_id = site.compose_binding_id.clone();
        }
        form.site_url = site.site_url.clone();
        form.upstream_url = site.upstream_url.clone();
        if !site.upstream_project_id.is_empty()
            && !site.upstream_task_id.is_empty()
            && form.upstream_options.iter().any(|(project, task, _)| {
                project == &site.upstream_project_id && task == &site.upstream_task_id
            })
        {
            form.upstream_project_id = site.upstream_project_id.clone();
            form.upstream_task_id = site.upstream_task_id.clone();
        }
        form
    }

    pub fn uses_container(&self) -> bool {
        !matches!(self.mode, crate::dev::NginxMode::Compose)
    }

    pub fn uses_compose(&self) -> bool {
        matches!(self.mode, crate::dev::NginxMode::Compose)
    }

    pub fn uses_upstream(&self) -> bool {
        matches!(self.mode, crate::dev::NginxMode::ReverseProxy)
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevNginxSiteDraft, String> {
        if self.name.trim().is_empty() {
            return Err("请输入站点名称".into());
        }
        if self.site_url.trim().is_empty() {
            return Err("请输入站点 URL".into());
        }
        let mut draft = crate::dev::DevNginxSiteDraft {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            mode: self.mode,
            container_binding_id: String::new(),
            compose_binding_id: String::new(),
            site_url: self.site_url.trim().to_string(),
            upstream_url: String::new(),
            upstream_project_id: String::new(),
            upstream_task_id: String::new(),
        };
        if self.uses_container() {
            if self.container_binding_id.trim().is_empty() {
                return Err("请选择 Nginx 容器绑定".into());
            }
            draft.container_binding_id = self.container_binding_id.trim().to_string();
        }
        if self.uses_compose() {
            if self.compose_binding_id.trim().is_empty() {
                return Err("请选择 Compose 项目绑定".into());
            }
            draft.compose_binding_id = self.compose_binding_id.trim().to_string();
        }
        if self.uses_upstream() {
            if self.upstream_url.trim().is_empty() {
                return Err("请输入上游 URL".into());
            }
            draft.upstream_url = self.upstream_url.trim().to_string();
            draft.upstream_project_id = self.upstream_project_id.trim().to_string();
            draft.upstream_task_id = self.upstream_task_id.trim().to_string();
        }
        Ok(draft)
    }
}

#[derive(Debug, Clone)]
pub struct DevScanRootFormState {
    pub original_id: Option<String>,
    pub label: String,
    pub host_wsl: bool,
    pub wsl_distro: String,
    pub path: String,
    pub max_depth: u8,
    pub enabled: bool,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevScanRootFormState {
    pub fn new() -> Self {
        Self {
            original_id: None,
            label: String::new(),
            host_wsl: false,
            wsl_distro: String::new(),
            path: String::new(),
            max_depth: 4,
            enabled: true,
            error: None,
            saving: false,
        }
    }

    pub fn from_root(root: &crate::dev::DevScanRoot) -> Self {
        Self {
            original_id: Some(root.id.clone()),
            label: root.label.clone(),
            host_wsl: matches!(root.location, crate::dev::DevLocation::Wsl { .. }),
            wsl_distro: match &root.location {
                crate::dev::DevLocation::Windows => String::new(),
                crate::dev::DevLocation::Wsl { distro } => distro.clone(),
            },
            path: root.path.clone(),
            max_depth: root.max_depth,
            enabled: root.enabled,
            error: None,
            saving: false,
        }
    }

    pub fn host(&self) -> crate::dev::DevLocation {
        if self.host_wsl {
            crate::dev::DevLocation::Wsl {
                distro: self.wsl_distro.trim().to_string(),
            }
        } else {
            crate::dev::DevLocation::Windows
        }
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevScanRootDraft, String> {
        if self.host_wsl && self.wsl_distro.trim().is_empty() {
            return Err("请填写 WSL 发行版名称".into());
        }
        if self.path.trim().is_empty() {
            return Err("请输入要扫描的目录".into());
        }
        if !(1..=crate::dev::MAX_SCAN_DEPTH).contains(&self.max_depth) {
            return Err(format!(
                "扫描深度须在 1 到 {} 之间",
                crate::dev::MAX_SCAN_DEPTH
            ));
        }
        let location = self.host();
        let path = crate::dev::normalize_scan_root_path(&location, &self.path);
        Ok(crate::dev::DevScanRootDraft {
            label: self.label.trim().to_string(),
            location,
            path,
            max_depth: self.max_depth,
            enabled: self.enabled,
        })
    }
}

fn parse_status_list(text: &str) -> Result<Vec<u16>, String> {
    let mut statuses = Vec::new();
    for token in text
        .split(|ch: char| ch == ',' || ch == ';' || ch == ' ' || ch == '\n' || ch == '\t')
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        let value: u16 = token
            .parse()
            .map_err(|_| format!("HTTP 预期状态码无效：{token}"))?;
        if !(100..=599).contains(&value) {
            return Err(format!("HTTP 预期状态码须在 100-599 之间：{token}"));
        }
        if !statuses.contains(&value) {
            statuses.push(value);
        }
    }
    statuses.sort_unstable();
    Ok(statuses)
}

#[derive(Debug, Clone)]
pub struct DevWorkspaceTaskOption {
    pub project_id: String,
    pub task_id: String,
    pub display_name: String,
    pub persistent: bool,
}

#[derive(Debug, Clone)]
pub struct DevWorkspaceTaskForm {
    pub selected: bool,
    pub readiness_kind: u8,
    pub tcp_host: String,
    pub tcp_port: String,
    pub http_url: String,
    pub expected_statuses_text: String,
    pub nginx_site_id: String,
    pub timeout_ms_text: String,
    pub retry_count: u8,
    pub retry_interval_ms_text: String,
    pub depends_on: Vec<bool>,
}

impl DevWorkspaceTaskForm {
    fn new(dep_count: usize, default_nginx_site: &str) -> Self {
        Self {
            selected: false,
            readiness_kind: 0,
            tcp_host: "127.0.0.1".into(),
            tcp_port: String::new(),
            http_url: String::new(),
            expected_statuses_text: String::new(),
            nginx_site_id: default_nginx_site.to_string(),
            timeout_ms_text: "30000".into(),
            retry_count: 0,
            retry_interval_ms_text: "1000".into(),
            depends_on: vec![false; dep_count],
        }
    }
}

#[derive(Debug, Clone)]
pub struct DevWorkspaceFormState {
    pub original_id: Option<String>,
    pub name: String,
    pub description: String,
    pub icon: IconPickerState,
    pub favorite: bool,
    pub available: Vec<DevWorkspaceTaskOption>,
    pub tasks: Vec<DevWorkspaceTaskForm>,
    pub nginx_sites: Vec<(String, String)>,
    pub error: Option<String>,
    pub saving: bool,
}

impl DevWorkspaceFormState {
    pub fn new(projects: &[crate::dev::DevProject], nginx_sites: Vec<(String, String)>) -> Self {
        let available = collect_workspace_task_options(projects);
        let default_site = nginx_sites
            .first()
            .map(|(id, _)| id.clone())
            .unwrap_or_default();
        let tasks = available
            .iter()
            .map(|_| DevWorkspaceTaskForm::new(available.len(), &default_site))
            .collect();
        Self {
            original_id: None,
            name: String::new(),
            description: String::new(),
            icon: IconPickerState::new(None),
            favorite: false,
            available,
            tasks,
            nginx_sites,
            error: None,
            saving: false,
        }
    }

    pub fn from_workspace(
        workspace: &crate::dev::DevWorkspace,
        projects: &[crate::dev::DevProject],
        nginx_sites: Vec<(String, String)>,
    ) -> Self {
        let available = collect_workspace_task_options(projects);
        let index_by_key: std::collections::HashMap<(String, String), usize> = available
            .iter()
            .enumerate()
            .map(|(index, option)| ((option.project_id.clone(), option.task_id.clone()), index))
            .collect();
        let default_site = nginx_sites
            .first()
            .map(|(id, _)| id.clone())
            .unwrap_or_default();
        let mut tasks: Vec<DevWorkspaceTaskForm> = available
            .iter()
            .map(|_| DevWorkspaceTaskForm::new(available.len(), &default_site))
            .collect();
        for existing in &workspace.tasks {
            let key = (
                existing.project_id.trim().to_string(),
                existing.task_id.trim().to_string(),
            );
            let Some(index) = index_by_key.get(&key).copied() else {
                continue;
            };
            let form = &mut tasks[index];
            form.selected = true;
            form.timeout_ms_text = if existing.timeout_ms == 0 {
                "30000".into()
            } else {
                existing.timeout_ms.to_string()
            };
            form.retry_count = existing.retry_count;
            form.retry_interval_ms_text = if existing.retry_interval_ms == 0 {
                "1000".into()
            } else {
                existing.retry_interval_ms.to_string()
            };
            match &existing.readiness {
                crate::dev::DevReadiness::Auto => form.readiness_kind = 0,
                crate::dev::DevReadiness::ProcessAlive => form.readiness_kind = 1,
                crate::dev::DevReadiness::Tcp { host, port } => {
                    form.readiness_kind = 2;
                    form.tcp_host = host.clone();
                    form.tcp_port = port.to_string();
                }
                crate::dev::DevReadiness::Http {
                    url,
                    expected_statuses,
                } => {
                    form.readiness_kind = 3;
                    form.http_url = url.clone();
                    form.expected_statuses_text = expected_statuses
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(", ");
                }
                crate::dev::DevReadiness::OneShotSuccess => form.readiness_kind = 4,
                crate::dev::DevReadiness::NginxSite { site_id } => {
                    form.readiness_kind = 5;
                    form.nginx_site_id = site_id.clone();
                }
            }
            for dependency in &existing.depends_on {
                if let Some(dep_index) = index_by_key.get(&(
                    dependency.project_id.trim().to_string(),
                    dependency.task_id.trim().to_string(),
                )) {
                    if let Some(slot) = form.depends_on.get_mut(*dep_index) {
                        *slot = true;
                    }
                }
            }
        }
        Self {
            original_id: Some(workspace.id.clone()),
            name: workspace.name.clone(),
            description: workspace.description.clone(),
            icon: IconPickerState::new(workspace.icon.clone()),
            favorite: workspace.favorite,
            available,
            tasks,
            nginx_sites,
            error: None,
            saving: false,
        }
    }

    pub fn task_index(&self, project_id: &str, task_id: &str) -> Option<usize> {
        self.available
            .iter()
            .position(|option| option.project_id == project_id && option.task_id == task_id)
    }

    pub fn to_draft(&self) -> Result<crate::dev::DevWorkspaceDraft, String> {
        if self.name.trim().is_empty() {
            return Err("请输入工作空间名称".into());
        }
        let mut tasks = Vec::new();
        for (index, form) in self.tasks.iter().enumerate() {
            if !form.selected {
                continue;
            }
            let option = self
                .available
                .get(index)
                .ok_or_else(|| "工作空间任务选项不一致".to_string())?;
            let readiness = match form.readiness_kind {
                0 => crate::dev::DevReadiness::Auto,
                1 => crate::dev::DevReadiness::ProcessAlive,
                2 => {
                    let host = form.tcp_host.trim();
                    if host.is_empty() {
                        return Err(format!("请填写「{}」的 TCP 主机", option.display_name));
                    }
                    let port: u16 = form.tcp_port.trim().parse().map_err(|_| {
                        format!("「{}」的 TCP 端口须为 1-65535", option.display_name)
                    })?;
                    if port == 0 {
                        return Err(format!(
                            "「{}」的 TCP 端口须为 1-65535",
                            option.display_name
                        ));
                    }
                    crate::dev::DevReadiness::Tcp {
                        host: host.to_string(),
                        port,
                    }
                }
                3 => {
                    let url = form.http_url.trim();
                    if url.is_empty() {
                        return Err(format!("请填写「{}」的 HTTP 就绪 URL", option.display_name));
                    }
                    let expected_statuses = parse_status_list(&form.expected_statuses_text)?;
                    crate::dev::DevReadiness::Http {
                        url: url.to_string(),
                        expected_statuses,
                    }
                }
                4 => crate::dev::DevReadiness::OneShotSuccess,
                5 => {
                    if form.nginx_site_id.trim().is_empty() {
                        return Err(format!(
                            "请为「{}」选择 Nginx 站点或改用其他就绪检查",
                            option.display_name
                        ));
                    }
                    crate::dev::DevReadiness::NginxSite {
                        site_id: form.nginx_site_id.trim().to_string(),
                    }
                }
                _ => return Err("未知的就绪检查类型".into()),
            };
            let timeout_ms = match form.timeout_ms_text.trim() {
                "" => 30_000,
                text => text
                    .parse::<u64>()
                    .map_err(|_| format!("「{}」的超时毫秒数无效", option.display_name))?,
            };
            if timeout_ms == 0 || timeout_ms > 600_000 {
                return Err(format!(
                    "「{}」的超时须在 1-600000 毫秒之间",
                    option.display_name
                ));
            }
            let retry_interval_ms = match form.retry_interval_ms_text.trim() {
                "" => 1_000,
                text => text
                    .parse::<u64>()
                    .map_err(|_| format!("「{}」的重试间隔无效", option.display_name))?,
            };
            if retry_interval_ms < 50 || retry_interval_ms > 60_000 {
                return Err(format!(
                    "「{}」的重试间隔须在 50-60000 毫秒之间",
                    option.display_name
                ));
            }
            let mut depends_on = Vec::new();
            for (dep_index, checked) in form.depends_on.iter().enumerate() {
                if !*checked || dep_index == index {
                    continue;
                }
                let Some(target) = self.available.get(dep_index) else {
                    continue;
                };
                let Some(target_form) = self.tasks.get(dep_index) else {
                    continue;
                };
                if !target_form.selected {
                    continue;
                }
                depends_on.push(crate::dev::DevTaskRef {
                    project_id: target.project_id.clone(),
                    task_id: target.task_id.clone(),
                });
            }
            tasks.push(crate::dev::DevWorkspaceTask {
                project_id: option.project_id.clone(),
                task_id: option.task_id.clone(),
                depends_on,
                readiness,
                timeout_ms,
                retry_count: form.retry_count.min(10),
                retry_interval_ms,
            });
        }
        Ok(crate::dev::DevWorkspaceDraft {
            name: self.name.trim().to_string(),
            description: self.description.trim().to_string(),
            icon: self
                .icon
                .value
                .clone()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            favorite: self.favorite,
            tasks,
        })
    }
}

fn collect_workspace_task_options(
    projects: &[crate::dev::DevProject],
) -> Vec<DevWorkspaceTaskOption> {
    let mut options = Vec::new();
    for project in projects {
        for task in &project.tasks {
            options.push(DevWorkspaceTaskOption {
                project_id: project.id.clone(),
                task_id: task.id.clone(),
                display_name: format!("{} / {}", project.name, task.name),
                persistent: task.persistent,
            });
        }
    }
    options
}

#[derive(Debug, Clone)]
pub enum DevDockerForm {
    Container(DevContainerFormState),
    Compose(DevComposeFormState),
    Nginx(DevNginxFormState),
}

impl DevDockerForm {
    pub fn set_error(&mut self, error: String) {
        match self {
            Self::Container(form) => {
                form.saving = false;
                form.error = Some(error);
            }
            Self::Compose(form) => {
                form.saving = false;
                form.error = Some(error);
            }
            Self::Nginx(form) => {
                form.saving = false;
                form.error = Some(error);
            }
        }
    }

    pub fn begin_saving(&mut self) {
        match self {
            Self::Container(form) => {
                form.saving = true;
                form.error = None;
            }
            Self::Compose(form) => {
                form.saving = true;
                form.error = None;
            }
            Self::Nginx(form) => {
                form.saving = true;
                form.error = None;
            }
        }
    }

    pub fn set_saving(&mut self, saving: bool) {
        match self {
            Self::Container(form) => form.saving = saving,
            Self::Compose(form) => form.saving = saving,
            Self::Nginx(form) => form.saving = saving,
        }
    }

    pub fn saving(&self) -> bool {
        match self {
            Self::Container(form) => form.saving,
            Self::Compose(form) => form.saving,
            Self::Nginx(form) => form.saving,
        }
    }

    pub fn error(&self) -> Option<String> {
        match self {
            Self::Container(form) => form.error.clone(),
            Self::Compose(form) => form.error.clone(),
            Self::Nginx(form) => form.error.clone(),
        }
    }
}

#[cfg(test)]
mod dev_docker_form_tests {
    use super::*;
    use crate::dev::{
        apply_create_compose, apply_create_container, apply_create_nginx_site, DevConfig,
        DevContainerDraft, DevNginxSite, DockerHost, NginxMode,
    };

    #[test]
    fn container_form_roundtrips_host_selector_and_draft() {
        let mut form = DevContainerFormState::new();
        assert!(form.to_draft().is_err());
        form.name = " 共享 Nginx ".into();
        form.description = " 本地开发入口 ".into();
        form.host_wsl = true;
        form.wsl_distro = " Ubuntu ".into();
        form.container_id = " abc123def456 ".into();
        form.container_name = " /nginx ".into();
        let draft = form.to_draft().unwrap();
        assert_eq!(draft.name, "共享 Nginx");
        assert_eq!(draft.description, "本地开发入口");
        assert_eq!(
            draft.host,
            DockerHost::Wsl {
                distro: "Ubuntu".into()
            }
        );
        assert_eq!(draft.container_id, "abc123def456");
        assert_eq!(draft.container_name, "/nginx");

        let (config, binding) =
            apply_create_container(&DevConfig::default(), draft.clone()).unwrap();
        let loaded = DevContainerFormState::from_binding(&binding);
        assert_eq!(loaded.original_id.as_deref(), Some(binding.id.as_str()));
        assert_eq!(loaded.name, "共享 Nginx");
        assert!(loaded.host_wsl);
        assert_eq!(loaded.wsl_distro, "Ubuntu");
        assert_eq!(loaded.host(), binding.host);
        assert_eq!(loaded.to_draft().unwrap(), draft);

        let prefilled = DevContainerFormState::prefilled(
            DockerHost::Wsl {
                distro: "Debian".into(),
            },
            "deadbeef",
            "nginx",
        );
        assert!(prefilled.host_wsl);
        assert_eq!(prefilled.wsl_distro, "Debian");
        assert_eq!(prefilled.container_id, "deadbeef");
        assert_eq!(prefilled.name, "nginx");

        let mut wrapped = DevDockerForm::Container(form);
        wrapped.begin_saving();
        assert!(wrapped.saving());
        wrapped.set_error("容器不存在".into());
        assert!(!wrapped.saving());
        assert_eq!(wrapped.error().as_deref(), Some("容器不存在"));
        wrapped.set_saving(true);
        assert!(wrapped.saving());
        assert_eq!(config.containers.len(), 1);
    }

    #[test]
    fn compose_form_parses_lists_and_roundtrips_binding() {
        let mut form = DevComposeFormState::new();
        form.name = " Compose 商城 ".into();
        form.description = " 本地编排 ".into();
        form.host_wsl = true;
        form.wsl_distro = " Ubuntu ".into();
        form.working_dir = " ~/projects/app ".into();
        form.compose_file = " compose.yaml ".into();
        form.project_name = " mall-local ".into();
        form.profiles_text = "web, api\nweb".into();
        form.env_files_text = " .env \n .env.local \r\n".into();
        form.services_text = "web, api\nweb".into();
        let draft = form.to_draft().unwrap();
        assert_eq!(draft.name, "Compose 商城");
        assert_eq!(
            draft.host,
            DockerHost::Wsl {
                distro: "Ubuntu".into()
            }
        );
        assert_eq!(draft.working_dir, "~/projects/app");
        assert_eq!(draft.compose_file, "compose.yaml");
        assert_eq!(draft.project_name, "mall-local");
        assert_eq!(draft.profiles, vec!["web", "api"]);
        assert_eq!(draft.env_files, vec![".env", ".env.local"]);
        assert_eq!(draft.services, vec!["web", "api"]);

        let (config, binding) = apply_create_compose(&DevConfig::default(), draft.clone()).unwrap();
        let loaded = DevComposeFormState::from_binding(&binding);
        assert_eq!(loaded.to_draft().unwrap(), draft);
        assert_eq!(loaded.profiles_text, "web, api");
        assert_eq!(loaded.env_files_text, ".env\n.env.local");
        assert_eq!(config.compose_projects.len(), 1);

        let mut invalid = DevComposeFormState::new();
        invalid.name = "demo".into();
        assert!(invalid.to_draft().is_err());
        invalid.working_dir = "~/app".into();
        invalid.compose_file.clear();
        assert!(invalid.to_draft().is_err());
    }

    #[test]
    fn nginx_form_switches_mode_fields_and_requires_upstream_url() {
        let containers = vec![("c1".to_string(), "共享 Nginx".to_string())];
        let composes = vec![("p1".to_string(), "商城 Compose".to_string())];
        let upstreams = vec![(
            "proj".to_string(),
            "task".to_string(),
            "商城 / 启动开发服务".to_string(),
        )];
        let mut form =
            DevNginxFormState::new(containers.clone(), composes.clone(), upstreams.clone());
        assert_eq!(form.mode, NginxMode::SharedContainer);
        assert_eq!(form.container_binding_id, "c1");
        assert_eq!(form.compose_binding_id, "p1");
        assert!(form.to_draft().is_err());
        form.name = " 商城前台 ".into();
        form.site_url = " http://shop.localhost:8080/ ".into();
        let shared = form.to_draft().unwrap();
        assert_eq!(shared.name, "商城前台");
        assert_eq!(shared.container_binding_id, "c1");
        assert!(shared.compose_binding_id.is_empty());
        assert!(shared.upstream_url.is_empty());

        let site = DevNginxSite {
            id: "s1".into(),
            name: "商城中台".into(),
            description: "反向代理".into(),
            mode: NginxMode::ReverseProxy,
            container_binding_id: "c1".into(),
            compose_binding_id: String::new(),
            site_url: "http://shop.localhost:8080/".into(),
            upstream_url: "http://127.0.0.1:3000/".into(),
            upstream_project_id: "proj".into(),
            upstream_task_id: "task".into(),
        };
        let mut loaded = DevNginxFormState::from_site(
            &site,
            containers.clone(),
            composes.clone(),
            upstreams.clone(),
        );
        assert_eq!(loaded.mode, NginxMode::ReverseProxy);
        assert_eq!(loaded.container_binding_id, "c1");
        assert_eq!(loaded.upstream_project_id, "proj");
        assert_eq!(loaded.upstream_task_id, "task");
        let reverse = loaded.to_draft().unwrap();
        assert_eq!(reverse.upstream_url, "http://127.0.0.1:3000/");
        assert_eq!(reverse.upstream_project_id, "proj");
        assert_eq!(reverse.upstream_task_id, "task");

        loaded.mode = NginxMode::Compose;
        let compose = loaded.to_draft().unwrap();
        assert_eq!(compose.compose_binding_id, "p1");
        assert!(compose.container_binding_id.is_empty());
        assert!(compose.upstream_url.is_empty());
        assert!(compose.upstream_project_id.is_empty());
        assert!(compose.upstream_task_id.is_empty());

        loaded.mode = NginxMode::ReverseProxy;
        loaded.upstream_url = "   ".into();
        assert_eq!(loaded.to_draft().unwrap_err(), "请输入上游 URL");
        loaded.upstream_url = "http://127.0.0.1:3000/".into();
        let reverse_again = loaded.to_draft().unwrap();
        assert_eq!(reverse_again.container_binding_id, "c1");
        assert!(reverse_again.compose_binding_id.is_empty());

        let base = DevConfig::default();
        let (base, binding) = apply_create_container(
            &base,
            DevContainerDraft {
                name: "共享 Nginx".into(),
                host: DockerHost::Windows,
                container_id: "container-id".into(),
                ..DevContainerDraft::default()
            },
        )
        .unwrap();
        let mut valid = DevNginxFormState::new(
            vec![(binding.id.clone(), binding.name.clone())],
            Vec::new(),
            Vec::new(),
        );
        valid.name = "共享站点".into();
        valid.site_url = "http://shared.localhost:8080/".into();
        valid.container_binding_id = binding.id.clone();
        let (base, created) = apply_create_nginx_site(&base, valid.to_draft().unwrap()).unwrap();
        assert_eq!(created.mode, NginxMode::SharedContainer);
        assert_eq!(created.container_binding_id, binding.id);
        assert_eq!(base.nginx_sites.len(), 1);

        let mut missing = DevNginxFormState::new(Vec::new(), Vec::new(), Vec::new());
        missing.name = "缺少容器".into();
        missing.site_url = "http://missing.localhost:8080/".into();
        assert_eq!(missing.to_draft().unwrap_err(), "请选择 Nginx 容器绑定");
        missing.mode = NginxMode::Compose;
        assert_eq!(missing.to_draft().unwrap_err(), "请选择 Compose 项目绑定");
    }
}

#[cfg(test)]
mod dev_scan_root_form_tests {
    use super::*;
    use crate::dev::{apply_create_scan_root, DevConfig, DevLocation, DevScanRootDraft};

    #[test]
    fn scan_root_form_validates_and_roundtrips_windows_and_wsl_roots() {
        let mut form = DevScanRootFormState::new();
        assert!(!form.host_wsl);
        assert_eq!(form.max_depth, 4);
        assert!(form.enabled);
        assert!(form.to_draft().is_err());

        form.wsl_distro = "  ".into();
        form.host_wsl = true;
        form.path = "~/projects".into();
        assert_eq!(form.to_draft().unwrap_err(), "请填写 WSL 发行版名称");

        form.wsl_distro = " Ubuntu ".into();
        form.label = " 个人项目 ".into();
        form.max_depth = 6;
        form.path = " ~/projects/ ".into();
        let draft = form.to_draft().unwrap();
        assert_eq!(draft.label, "个人项目");
        assert_eq!(
            draft.location,
            DevLocation::Wsl {
                distro: "Ubuntu".into()
            }
        );
        assert_eq!(draft.path, "~/projects");
        assert_eq!(draft.max_depth, 6);
        assert!(draft.enabled);

        let (config, root) = apply_create_scan_root(&DevConfig::default(), draft.clone()).unwrap();
        assert_eq!(root.path, "~/projects");
        let loaded = DevScanRootFormState::from_root(&root);
        assert_eq!(loaded.original_id.as_deref(), Some(root.id.as_str()));
        assert!(loaded.host_wsl);
        assert_eq!(loaded.wsl_distro, "Ubuntu");
        assert_eq!(loaded.label, "个人项目");
        assert_eq!(loaded.max_depth, 6);
        assert_eq!(loaded.to_draft().unwrap(), draft);

        let windows = DevScanRootFormState::from_root(
            &apply_create_scan_root(
                &config,
                DevScanRootDraft {
                    label: String::new(),
                    location: DevLocation::Windows,
                    path: "D:\\Work\\".into(),
                    max_depth: 3,
                    enabled: false,
                },
            )
            .unwrap()
            .1,
        );
        assert!(!windows.host_wsl);
        assert_eq!(windows.path, "D:\\Work");
        assert!(!windows.enabled);
    }
}

#[cfg(test)]
mod dev_workspace_form_tests {
    use super::*;
    use crate::dev::{
        apply_create, apply_create_nginx_site, apply_create_workspace, DevConfig,
        DevContainerDraft, DevNginxSiteDraft, DevProjectDraft, DevReadiness, DevTask, DevTaskRef,
        DevWorkspaceDraft, DockerHost, NginxMode, WindowsShell,
    };

    fn project(name: &str, tasks: Vec<(&str, &str, bool)>) -> (DevConfig, crate::dev::DevProject) {
        let task_models = tasks
            .iter()
            .map(|(id, task_name, persistent)| DevTask {
                id: (*id).into(),
                name: (*task_name).into(),
                persistent: *persistent,
                target: crate::dev::DevTarget::Windows {
                    working_dir: "D:\\Work\\demo".into(),
                    shell: WindowsShell::Direct,
                    program: "node".into(),
                    args: vec!["server.js".into()],
                },
                node_version: crate::dev::NodeVersionPolicy::Auto,
                package_manager: crate::dev::PackageManagerPolicy::Auto,
            })
            .collect::<Vec<_>>();
        let draft = DevProjectDraft {
            name: name.into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: crate::dev::NodeVersionPolicy::Auto,
            default_task_id: task_models[0].id.clone(),
            tasks: task_models,
        };
        apply_create(&DevConfig::default(), draft).unwrap()
    }

    #[test]
    fn workspace_form_roundtrips_tasks_readiness_dependencies_and_retries() {
        let (config, api) = project(
            "API",
            vec![("api", "Go API", true), ("migrate", "Migrate", false)],
        );
        let (config, web) = {
            let draft = DevProjectDraft {
                name: "Web".into(),
                description: String::new(),
                group: String::new(),
                icon: None,
                favorite: false,
                node_version: crate::dev::NodeVersionPolicy::Auto,
                default_task_id: "web".into(),
                tasks: vec![DevTask {
                    id: "web".into(),
                    name: "Vite".into(),
                    persistent: true,
                    target: crate::dev::DevTarget::Windows {
                        working_dir: "D:\\Work\\web".into(),
                        shell: WindowsShell::Direct,
                        program: "pnpm".into(),
                        args: vec!["dev".into()],
                    },
                    node_version: crate::dev::NodeVersionPolicy::Auto,
                    package_manager: crate::dev::PackageManagerPolicy::Auto,
                }],
            };
            apply_create(&config, draft).unwrap()
        };
        let (config, container) = crate::dev::apply_create_container(
            &config,
            DevContainerDraft {
                name: "Nginx".into(),
                host: DockerHost::Windows,
                container_id: "cid".into(),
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

        let mut form =
            DevWorkspaceFormState::new(&config.projects, vec![(site.id.clone(), "前台".into())]);
        assert_eq!(form.available.len(), 3);
        assert!(form.to_draft().is_err());
        form.name = " 商城系统 ".into();
        form.description = " 并行启动 ".into();
        form.favorite = true;
        form.icon.value = Some("rocket".into());
        let api_index = form.task_index(&api.id, "api").unwrap();
        let migrate_index = form.task_index(&api.id, "migrate").unwrap();
        let web_index = form.task_index(&web.id, "web").unwrap();
        form.tasks[api_index].selected = true;
        form.tasks[migrate_index].selected = true;
        form.tasks[migrate_index].readiness_kind = 4;
        form.tasks[api_index].readiness_kind = 3;
        form.tasks[api_index].http_url = " http://127.0.0.1:8080/health ".into();
        form.tasks[api_index].expected_statuses_text = "200, 204, 200".into();
        form.tasks[api_index].timeout_ms_text = "45000".into();
        form.tasks[api_index].retry_count = 2;
        form.tasks[api_index].retry_interval_ms_text = "1500".into();
        form.tasks[api_index].depends_on[migrate_index] = true;
        form.tasks[web_index].selected = true;
        form.tasks[web_index].readiness_kind = 5;
        form.tasks[web_index].nginx_site_id = site.id.clone();
        form.tasks[web_index].depends_on[api_index] = true;
        let draft = form.to_draft().unwrap();
        assert_eq!(draft.name, "商城系统");
        assert_eq!(draft.favorite, true);
        assert_eq!(draft.icon.as_deref(), Some("rocket"));
        assert_eq!(draft.tasks.len(), 3);
        let api_task = draft
            .tasks
            .iter()
            .find(|task| task.task_id == "api")
            .unwrap();
        assert_eq!(
            api_task.readiness,
            DevReadiness::Http {
                url: "http://127.0.0.1:8080/health".into(),
                expected_statuses: vec![200, 204],
            }
        );
        assert_eq!(api_task.timeout_ms, 45_000);
        assert_eq!(api_task.retry_count, 2);
        assert_eq!(api_task.retry_interval_ms, 1500);
        assert_eq!(
            api_task.depends_on,
            vec![DevTaskRef {
                project_id: api.id.clone(),
                task_id: "migrate".into()
            }]
        );
        let web_task = draft
            .tasks
            .iter()
            .find(|task| task.task_id == "web")
            .unwrap();
        assert_eq!(
            web_task.readiness,
            DevReadiness::NginxSite {
                site_id: site.id.clone()
            }
        );
        assert_eq!(
            web_task.depends_on,
            vec![DevTaskRef {
                project_id: api.id.clone(),
                task_id: "api".into()
            }]
        );

        let (config, workspace) = apply_create_workspace(&config, draft.clone()).unwrap();
        let loaded = DevWorkspaceFormState::from_workspace(
            &workspace,
            &config.projects,
            vec![(site.id.clone(), "前台".into())],
        );
        assert_eq!(loaded.original_id.as_deref(), Some(workspace.id.as_str()));
        assert_eq!(loaded.name, "商城系统");
        assert_eq!(loaded.tasks[api_index].readiness_kind, 3);
        assert_eq!(loaded.tasks[api_index].expected_statuses_text, "200, 204");
        assert_eq!(loaded.tasks[api_index].timeout_ms_text, "45000");
        assert_eq!(loaded.tasks[web_index].readiness_kind, 5);
        assert!(loaded.tasks[api_index].depends_on[migrate_index]);
        assert!(loaded.tasks[web_index].depends_on[api_index]);
        assert_eq!(
            loaded.to_draft().unwrap(),
            workspace_to_draft(&loaded, &workspace)
        );
    }

    fn workspace_to_draft(
        form: &DevWorkspaceFormState,
        workspace: &crate::dev::DevWorkspace,
    ) -> DevWorkspaceDraft {
        let _ = workspace;
        form.to_draft().unwrap()
    }

    #[test]
    fn workspace_form_rejects_invalid_readiness_timeout_and_retry_values() {
        let (config, project) = project("API", vec![("api", "API", true)]);
        let mut form = DevWorkspaceFormState::new(&config.projects, Vec::new());
        form.name = "demo".into();
        let index = form.task_index(&project.id, "api").unwrap();
        form.tasks[index].selected = true;
        form.tasks[index].readiness_kind = 2;
        form.tasks[index].tcp_port = "0".into();
        assert!(form.to_draft().unwrap_err().contains("TCP 端口"));
        form.tasks[index].tcp_port = "abc".into();
        assert!(form.to_draft().is_err());
        form.tasks[index].tcp_port = "8080".into();
        form.tasks[index].readiness_kind = 3;
        form.tasks[index].http_url = "http://127.0.0.1:8080".into();
        form.tasks[index].expected_statuses_text = "999".into();
        assert!(form.to_draft().unwrap_err().contains("100-599"));
        form.tasks[index].expected_statuses_text.clear();
        form.tasks[index].timeout_ms_text = "0".into();
        assert!(form.to_draft().unwrap_err().contains("超时"));
        form.tasks[index].timeout_ms_text = "30000".into();
        form.tasks[index].retry_interval_ms_text = "10".into();
        assert!(form.to_draft().unwrap_err().contains("重试间隔"));
        form.tasks[index].retry_interval_ms_text = "1000".into();
        form.tasks[index].readiness_kind = 5;
        form.tasks[index].nginx_site_id.clear();
        assert!(form.to_draft().unwrap_err().contains("Nginx 站点"));
        form.tasks[index].readiness_kind = 0;
        // Dependencies on unselected or self tasks are ignored.
        form.tasks[index].depends_on[index] = true;
        assert!(form.to_draft().unwrap().tasks[0].depends_on.is_empty());
    }
}
