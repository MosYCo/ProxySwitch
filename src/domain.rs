use crate::model::{AppSettings, Environment, Project, ProxyStatus, RouteStatus, SwitchRecord};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    Disabled,
    Unconfigured,
    Checking,
    Stopped,
    Unconfirmed,
    Unmatched,
    Unknown,
    Running,
}

impl ProjectState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "已停用",
            Self::Unconfigured => "待配置环境",
            Self::Checking => "正在确认状态",
            Self::Stopped => "等待引擎启动",
            Self::Unconfirmed => "尚未核实转发",
            Self::Unmatched => "配置未生效",
            Self::Unknown => "转发状态未确认",
            Self::Running => "代理运行中",
        }
    }
}

fn describes(persisted: &Project, status: &ProxyStatus) -> bool {
    let route_path = persisted.route_prefix.clone().or_else(|| {
        persisted
            .path_prefix
            .then(|| format!("/{}", persisted.name))
    });
    let backend = persisted
        .environments
        .get(&persisted.current)
        .map(|env| env.addr.as_str())
        .unwrap_or("");
    status.name == persisted.name
        && status.listen == persisted.listen
        && status.current_env == persisted.current
        && status.backend_addr == backend
        && status.route_path == route_path
        && status.strip_prefix
            == (route_path.is_some()
                && (persisted.strip_prefix || persisted.rewrite_prefix.is_some()))
        && status.rewrite_prefix == persisted.rewrite_prefix
}

pub fn project_state(
    project: &Project,
    engine_active: bool,
    status_known: bool,
    status: Option<&ProxyStatus>,
) -> ProjectState {
    if !project.enabled {
        return ProjectState::Disabled;
    }
    if !project.environments.contains_key(&project.current) {
        return ProjectState::Unconfigured;
    }
    if !status_known {
        return ProjectState::Checking;
    }
    if !engine_active {
        return ProjectState::Stopped;
    }
    let Some(status) = status else {
        return ProjectState::Unknown;
    };
    if !describes(project, status) {
        return ProjectState::Unconfirmed;
    }
    match status.route_status {
        RouteStatus::Matched => ProjectState::Running,
        RouteStatus::Unmatched => ProjectState::Unmatched,
        RouteStatus::Unknown => ProjectState::Unknown,
    }
}

pub fn has_proxy_route(project: &Project) -> bool {
    project.enabled && project.environments.contains_key(&project.current)
}

pub fn project_entry_url(project: &Project) -> String {
    let prefix = if let Some(route) = &project.route_prefix {
        route
            .split('/')
            .map(|part| encode_part(part))
            .collect::<Vec<_>>()
            .join("/")
    } else if project.path_prefix {
        format!("/{}", encode_part(&project.name))
    } else {
        String::new()
    };
    format!("http://localhost{}{}/", project.listen, prefix)
}

fn encode_part(part: &str) -> String {
    url::form_urlencoded::byte_serialize(part.as_bytes()).collect()
}

pub fn health_check_enabled(
    settings: &AppSettings,
    project: &Project,
    name: &str,
    environment: &Environment,
) -> bool {
    project.enabled
        && settings.health.enabled
        && (!settings.health.only_current || project.current == name)
        && environment
            .health
            .enabled
            .or(project.health.enabled)
            .unwrap_or(true)
}

pub fn parse_status_codes(text: &str) -> Result<Vec<u16>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut codes = Vec::new();
    for part in text.split(|ch: char| ch == ',' || ch == '，' || ch.is_whitespace()) {
        if part.is_empty() {
            continue;
        }
        let code: u16 = part
            .parse()
            .map_err(|_| "状态码须为 100–599 的整数，以逗号分隔".to_string())?;
        if !(100..=599).contains(&code) {
            return Err("状态码须为 100–599 的整数，以逗号分隔".into());
        }
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    Ok(codes)
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

pub fn parse_header_rules(text: &str) -> Result<BTreeMap<String, Option<String>>, String> {
    let mut rules = BTreeMap::new();
    for line in text.lines().filter(|value| !value.trim().is_empty()) {
        let trimmed = line.trim();
        let colon = trimmed.find(':');
        let remove = trimmed.starts_with('-') && colon.is_none();
        let name = if remove {
            trimmed[1..].trim()
        } else {
            match colon {
                Some(index) if index >= 1 => trimmed[..index].trim(),
                _ => {
                    return Err(format!(
                        "Header 格式无效：{line}。使用 名称: 值，删除时使用 -名称"
                    ));
                }
            }
        }
        .to_ascii_lowercase();
        if !valid_header_name(&name) {
            return Err(format!(
                "Header 格式无效：{line}。使用 名称: 值，删除时使用 -名称"
            ));
        }
        if rules.contains_key(&name) {
            return Err(format!("Header 重复：{name}"));
        }
        if name == "host" {
            return Err("请使用专用 Host 字段设置主机名".into());
        }
        let value = if remove {
            None
        } else {
            Some(trimmed[colon.unwrap() + 1..].trim().to_string())
        };
        rules.insert(name, value);
    }
    Ok(rules)
}

pub fn format_header_rules(rules: &BTreeMap<String, Option<String>>) -> String {
    rules
        .iter()
        .map(|(name, value)| match value {
            None => format!("-{name}"),
            Some(value) => format!("{name}: {value}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn resolve_proxy_defaults(
    rules: &BTreeMap<String, Option<String>>,
) -> BTreeMap<String, Option<String>> {
    rules
        .iter()
        .map(|(key, value)| (key.to_lowercase(), value.clone()))
        .collect()
}

pub fn previous_switch<'a>(
    project: &Project,
    records: &'a [SwitchRecord],
) -> Option<&'a SwitchRecord> {
    records.iter().find(|record| {
        record.project == project.name
            && record.to == project.current
            && !record.from.is_empty()
            && record.from != record.to
            && project.environments.contains_key(&record.from)
    })
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ProtectedSwitchPreview {
    pub project: String,
    pub environment: String,
    pub from: String,
    pub to: String,
    pub addr: String,
}

pub fn protected_switch_preview(error: &str) -> Option<ProtectedSwitchPreview> {
    let marker = "PROTECTED_SWITCH:";
    let index = error.find(marker)?;
    serde_json::from_str(&error[index + marker.len()..]).ok()
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct ExternalWritePreview {
    pub token: String,
    pub operation: String,
    pub target: String,
    pub current_admin: String,
    pub next_admin: String,
    pub projects: usize,
}

pub fn external_write_preview(error: &str) -> Option<ExternalWritePreview> {
    let marker = "EXTERNAL_WRITE:";
    let index = error.find(marker)?;
    serde_json::from_str(&error[index + marker.len()..]).ok()
}

pub fn format_latency(value: Option<f64>) -> String {
    match value {
        None => "耗时未记录".into(),
        Some(value) if value >= 1000.0 => format!("{:.2} s", value / 1000.0),
        Some(value) if value < 10.0 => format!("{value:.1} ms"),
        Some(value) => format!("{value:.0} ms"),
    }
}

pub fn format_bytes_short(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
}

// ---- Entity and emoji icons ----

#[derive(Debug, Clone)]
pub struct EntityVisual {
    pub icon: cpui::IconName,
    pub emoji: Option<String>,
    pub label: String,
}

pub const ENTITY_ICONS: &[(&str, &str, cpui::IconName)] = &[
    ("folder", "文件夹", cpui::IconName::Folder),
    ("code", "代码", cpui::IconName::Code),
    ("globe", "地球", cpui::IconName::Globe),
    ("flask", "实验", cpui::IconName::Flask),
    ("server", "服务器", cpui::IconName::Server),
    ("shopping-bag", "购物袋", cpui::IconName::ShoppingBag),
    ("credit-card", "银行卡", cpui::IconName::CreditCard),
    ("database", "数据库", cpui::IconName::Database),
    ("cloud", "云端", cpui::IconName::Cloud),
    ("monitor", "电脑", cpui::IconName::Monitor),
    ("smartphone", "手机", cpui::IconName::Smartphone),
    ("terminal", "终端", cpui::IconName::Terminal),
    ("box", "应用", cpui::IconName::Cube),
    ("git-branch", "分支", cpui::IconName::GitBranch),
    ("layers", "图层", cpui::IconName::Layers),
    ("zap", "闪电", cpui::IconName::Zap),
    ("rocket", "火箭", cpui::IconName::Rocket),
    ("shield", "盾牌", cpui::IconName::Shield),
    ("briefcase", "公文包", cpui::IconName::Building),
    ("palette", "调色板", cpui::IconName::Palette),
    ("wrench", "工具", cpui::IconName::Wrench),
    ("package", "包裹", cpui::IconName::Package),
    ("activity", "脉搏", cpui::IconName::Heart),
    ("network", "网络", cpui::IconName::Diagram),
];

pub const EMOJI_ICONS: &[&str] = &[
    "🚀", "🛒", "💳", "📦", "🧪", "💻", "🌍", "☁️", "🔧", "⚡", "🎨", "🎯", "📊", "🔒", "🌱", "🦊",
    "🐳", "🤖", "🔥", "🏠", "🏢", "🎮", "💡", "⭐",
];

pub fn normalize_emoji(value: &str) -> Option<String> {
    let text = value.trim();
    if text.is_empty() || text.len() > 32 || text.chars().any(char::is_control) {
        return None;
    }
    // Require a single non-whitespace grapheme-like cluster: allow variation
    // selectors, joiners and combining marks after the first character.
    let mut chars = text.chars();
    let first = chars.next()?;
    if first.is_whitespace() || !(first as u32 >= 0x2000) {
        return None;
    }
    if chars.clone().count() > 8 {
        return None;
    }
    Some(text.to_string())
}

pub fn resolve_entity_icon(value: Option<&str>, fallback: &str) -> EntityVisual {
    if let Some(custom) = value.and_then(|value| value.strip_prefix("emoji:")) {
        if let Some(emoji) = normalize_emoji(custom) {
            let fallback_entry = ENTITY_ICONS
                .iter()
                .find(|(id, _, _)| *id == fallback)
                .or_else(|| ENTITY_ICONS.first())
                .unwrap();
            return EntityVisual {
                icon: fallback_entry.2,
                emoji: Some(emoji.clone()),
                label: emoji,
            };
        }
    }
    let entry = value
        .and_then(|value| ENTITY_ICONS.iter().find(|(id, _, _)| *id == value))
        .or_else(|| ENTITY_ICONS.iter().find(|(id, _, _)| *id == fallback))
        .unwrap_or(&ENTITY_ICONS[0]);
    EntityVisual {
        icon: entry.2,
        emoji: None,
        label: entry.1.to_string(),
    }
}

pub fn environment_fallback(name: &str) -> &'static str {
    let value = name.to_lowercase();
    if value.contains("prod") || value.contains("production") || value.contains("生产") {
        "globe"
    } else if value.contains("test")
        || value.contains("stag")
        || value.contains("qa")
        || value.contains("uat")
        || value.contains("测试")
        || value.contains("预发")
    {
        "flask"
    } else if value.contains("dev")
        || value.contains("local")
        || value.contains("开发")
        || value.contains("本地")
    {
        "code"
    } else {
        "server"
    }
}

pub fn environment_visual(name: &str) -> EntityVisual {
    let fallback = environment_fallback(name);
    let entry = ENTITY_ICONS
        .iter()
        .find(|(id, _, _)| *id == fallback)
        .unwrap_or(&ENTITY_ICONS[0]);
    EntityVisual {
        icon: entry.2,
        emoji: None,
        label: entry.1.to_string(),
    }
}

pub fn entity_icon_label(value: Option<&str>, fallback: &str) -> String {
    resolve_entity_icon(value, fallback).label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_rules_merge_case_insensitively_and_support_deletion() {
        let parsed = parse_header_rules("X-Client: desktop\n-Host-Key\n").unwrap();
        assert_eq!(parsed["x-client"].as_deref(), Some("desktop"));
        assert_eq!(parsed["host-key"], None);
        assert_eq!(format_header_rules(&parsed), "-host-key\nx-client: desktop");
        assert!(parse_header_rules("host: example.com").is_err());
        assert!(parse_header_rules("X-Test: a\nx-test: b").is_err());
        assert!(parse_header_rules("bad line").is_err());
    }

    #[test]
    fn status_code_lists_reject_non_http_values() {
        assert_eq!(parse_status_codes("200, 204，200").unwrap(), vec![200, 204]);
        assert!(parse_status_codes("99").is_err());
        assert!(parse_status_codes("abc").is_err());
        assert!(parse_status_codes("").unwrap().is_empty());
    }

    #[test]
    fn entry_url_includes_encoded_prefix() {
        let project = Project {
            icon: None,
            proxy: Default::default(),
            health: Default::default(),
            route_prefix: None,
            rewrite_prefix: None,
            name: "shop".into(),
            listen: ":8080".into(),
            enabled: true,
            pinned: false,
            path_prefix: true,
            strip_prefix: false,
            desc: String::new(),
            environments: Default::default(),
            current: String::new(),
        };
        assert_eq!(project_entry_url(&project), "http://localhost:8080/shop/");
    }

    #[test]
    fn project_state_requires_a_matching_live_status() {
        let mut project = Project {
            icon: None,
            proxy: Default::default(),
            health: Default::default(),
            route_prefix: None,
            rewrite_prefix: None,
            name: "demo".into(),
            listen: ":8080".into(),
            enabled: true,
            pinned: false,
            path_prefix: false,
            strip_prefix: false,
            desc: String::new(),
            environments: Default::default(),
            current: "dev".into(),
        };
        project.environments.insert(
            "dev".into(),
            Environment {
                icon: None,
                proxy: Default::default(),
                health: Default::default(),
                addr: "http://127.0.0.1:3000".into(),
                desc: String::new(),
                insecure_skip_verify: false,
                protected: false,
            },
        );
        assert_eq!(
            project_state(&project, true, true, None),
            ProjectState::Unknown
        );
        let status = ProxyStatus {
            name: "demo".into(),
            listen: ":8080".into(),
            enabled: true,
            current_env: "dev".into(),
            backend_addr: "http://127.0.0.1:3000".into(),
            route_path: None,
            strip_prefix: false,
            rewrite_prefix: None,
            route_status: RouteStatus::Matched,
        };
        assert_eq!(
            project_state(&project, true, true, Some(&status)),
            ProjectState::Running
        );
        let mut stale = status;
        stale.current_env = "prod".into();
        assert_eq!(
            project_state(&project, true, true, Some(&stale)),
            ProjectState::Unconfirmed
        );
    }
}
