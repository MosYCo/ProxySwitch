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
