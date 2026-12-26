use crate::dev::{DevConfig, DevLocation, DevNginxSite, DevTarget, DockerHost};
use crate::dev_docker::{DockerPublishedPort, DockerRuntime};
use crate::dev_runtime::{DevRunPhase, DevTaskSnapshot};
pub use backswitch_dev_toolchain::ports::HostPortEntry;
use std::collections::{BTreeMap, HashMap, HashSet};
#[cfg(windows)]
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExposedPort {
    pub port: u16,
    pub protocol: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerPortMapping {
    pub host: DockerHost,
    pub container_id: String,
    pub container_name: String,
    pub image: String,
    pub running: bool,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub published: Vec<DockerPublishedPort>,
    pub exposed: Vec<ExposedPort>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortLocationView {
    pub location: DevLocation,
    pub entries: Vec<HostPortEntry>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortInsightKind {
    Conflict,
    SharedNginx,
    Info,
}

impl PortInsightKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Conflict => "端口冲突",
            Self::SharedNginx => "共享 Nginx 入口",
            Self::Info => "说明",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortInsight {
    pub kind: PortInsightKind,
    pub port: Option<u16>,
    pub location: Option<DevLocation>,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevPortsView {
    pub locations: Vec<PortLocationView>,
    pub containers: Vec<ContainerPortMapping>,
    pub insights: Vec<PortInsight>,
    pub warnings: Vec<String>,
    pub checked_unix_ms: i64,
}

pub trait DevPortBackend: Send + Sync {
    fn list_locations(&self) -> Vec<DevLocation> {
        vec![DevLocation::Windows]
    }

    fn host_ports(&self, location: &DevLocation) -> Result<Vec<HostPortEntry>, String>;
}

pub struct PlatformPortBackend;

impl DevPortBackend for PlatformPortBackend {
    fn list_locations(&self) -> Vec<DevLocation> {
        #[allow(unused_mut)]
        let mut locations = vec![DevLocation::Windows];
        #[cfg(windows)]
        {
            if let Ok(distros) = crate::dev_daemon::list_wsl_distros() {
                for distro in distros {
                    let location = DevLocation::Wsl { distro };
                    if !locations.contains(&location) {
                        locations.push(location);
                    }
                }
            }
        }
        locations
    }

    fn host_ports(&self, location: &DevLocation) -> Result<Vec<HostPortEntry>, String> {
        match location {
            DevLocation::Windows => {
                #[cfg(windows)]
                {
                    platform_windows_ports()
                }
                #[cfg(not(windows))]
                {
                    Err("当前平台未接入 Windows 端口枚举；请在 Windows 版本中查看监听端口".into())
                }
            }
            DevLocation::Wsl { distro } => {
                #[cfg(windows)]
                {
                    let output = crate::dev_daemon::run_helper_port_list(distro)?;
                    let mut entries: Vec<HostPortEntry> = serde_json::from_str(&output)
                        .map_err(|error| format!("解析 WSL 端口列表失败：{error}"))?;
                    sort_host_entries(&mut entries);
                    Ok(entries)
                }
                #[cfg(not(windows))]
                {
                    let _ = distro;
                    Err("当前平台未接入 WSL 端口枚举；请在 Windows 版本中使用".into())
                }
            }
        }
    }
}

#[cfg(windows)]
fn platform_windows_ports() -> Result<Vec<HostPortEntry>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|error| format!("无法执行 netstat 枚举监听端口：{error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "netstat 枚举监听端口失败（退出码 {}）：{}",
            output.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }
    let mut entries = parse_windows_netstat(&String::from_utf8_lossy(&output.stdout));
    let names = Command::new("tasklist")
        .args(["/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| parse_windows_tasklist(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default();
    for entry in &mut entries {
        if let Some(pid) = entry.pid {
            if let Some(name) = names.get(&pid) {
                entry.process = Some(name.clone());
            }
        }
    }
    sort_host_entries(&mut entries);
    Ok(entries)
}

fn sort_host_entries(entries: &mut Vec<HostPortEntry>) {
    entries.sort_by(|a, b| {
        a.port
            .cmp(&b.port)
            .then_with(|| a.protocol.cmp(&b.protocol))
            .then_with(|| a.address.cmp(&b.address))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    entries.dedup_by(|a, b| {
        a.address == b.address && a.port == b.port && a.pid == b.pid && a.protocol == b.protocol
    });
}

fn parse_endpoint_port(value: &str) -> Option<u16> {
    let (_, port) = value.rsplit_once(':')?;
    port.trim().parse::<u16>().ok()
}

fn parse_windows_local(value: &str) -> Option<(String, u16)> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let port = rest[end + 1..].strip_prefix(':')?.parse::<u16>().ok()?;
        return Some((host.to_string(), port));
    }
    let (host, port) = value.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    Some((host.to_string(), port))
}

pub fn parse_windows_netstat(output: &str) -> Vec<HostPortEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 5 || !tokens[0].eq_ignore_ascii_case("TCP") {
            continue;
        }
        let Some((address, port)) = parse_windows_local(tokens[1]) else {
            continue;
        };
        if port == 0 {
            continue;
        }
        let foreign_port = parse_endpoint_port(tokens[2]);
        let is_listening = tokens[3].eq_ignore_ascii_case("LISTENING") || foreign_port == Some(0);
        if !is_listening {
            continue;
        }
        let pid = tokens.last().and_then(|value| value.parse::<u32>().ok());
        let protocol = tokens[0].to_ascii_lowercase();
        entries.push(HostPortEntry {
            address,
            port,
            pid,
            process: None,
            protocol,
            associated_task: None,
        });
    }
    sort_host_entries(&mut entries);
    entries
}

fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    current.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                current.push(ch);
            }
        } else if ch == '"' {
            in_quotes = true;
        } else if ch == ',' {
            fields.push(std::mem::take(&mut current).trim().to_string());
        } else {
            current.push(ch);
        }
    }
    fields.push(current.trim().to_string());
    fields
}

pub fn parse_windows_tasklist(output: &str) -> HashMap<u32, String> {
    let mut names = HashMap::new();
    for line in output.lines() {
        let fields = csv_fields(line);
        if fields.len() < 2 {
            continue;
        }
        let image = fields[0].trim();
        if image.is_empty() || image.eq_ignore_ascii_case("image name") {
            continue;
        }
        if let Ok(pid) = fields[1].trim().parse::<u32>() {
            names.insert(pid, image.to_string());
        }
    }
    names
}

fn parse_port_proto(value: &str) -> Option<(u16, String)> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let (port_text, protocol) = match value.split_once('/') {
        Some((port, protocol)) => (port, protocol.trim().to_ascii_lowercase()),
        None => (value, "tcp".to_string()),
    };
    let port = port_text.trim().parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    Some((
        port,
        if protocol.is_empty() {
            "tcp".into()
        } else {
            protocol
        },
    ))
}

fn parse_host_binding_left(value: &str) -> Option<(String, u16)> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let port = rest[end + 1..].strip_prefix(':')?.parse::<u16>().ok()?;
        return Some((host.to_string(), port));
    }
    let (host, port) = value.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    let host = if host.is_empty() { "0.0.0.0" } else { host };
    Some((host.to_string(), port))
}

pub fn parse_docker_ports_text(text: &str) -> (Vec<DockerPublishedPort>, Vec<ExposedPort>) {
    let mut published = Vec::new();
    let mut exposed = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if let Some((left, right)) = token.split_once("->") {
            let Some((container_port, protocol)) = parse_port_proto(right) else {
                continue;
            };
            exposed.push(ExposedPort {
                port: container_port,
                protocol: protocol.clone(),
            });
            let Some((host_ip, host_port)) = parse_host_binding_left(left) else {
                continue;
            };
            published.push(DockerPublishedPort {
                host_ip,
                host_port,
                container_port,
                protocol,
            });
        } else if let Some((port, protocol)) = parse_port_proto(token) {
            exposed.push(ExposedPort { port, protocol });
        }
    }
    published.sort_by(|a, b| {
        a.host_port
            .cmp(&b.host_port)
            .then_with(|| a.container_port.cmp(&b.container_port))
            .then_with(|| a.host_ip.cmp(&b.host_ip))
    });
    published.dedup();
    exposed.sort();
    exposed.dedup();
    (published, exposed)
}

fn docker_host_location(host: &DockerHost) -> DevLocation {
    match host {
        DockerHost::Windows => DevLocation::Windows,
        DockerHost::Wsl { distro } => DevLocation::Wsl {
            distro: distro.trim().to_string(),
        },
    }
}

fn target_location(target: &DevTarget) -> DevLocation {
    match target {
        DevTarget::Windows { .. } => DevLocation::Windows,
        DevTarget::Wsl { distro, .. } => DevLocation::Wsl {
            distro: distro.trim().to_string(),
        },
    }
}

fn collect_container_port_mappings(
    runtime: &DockerRuntime,
    hosts: &[DockerHost],
) -> (Vec<ContainerPortMapping>, Vec<String>) {
    let mut containers = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for host in hosts {
        let discovery = match runtime.discover(host) {
            Ok(discovery) => discovery,
            Err(error) => {
                warnings.push(format!(
                    "无法读取 {} 的 Docker 端口映射：{error}",
                    host.label()
                ));
                continue;
            }
        };
        for summary in discovery.containers {
            if !summary.state.trim().is_empty() && !summary.state.eq_ignore_ascii_case("running") {
                continue;
            }
            let (parsed_published, exposed) = parse_docker_ports_text(&summary.ports);
            let detail = match runtime.inspect_reference(host, &summary.id) {
                Ok(detail) => Some(detail),
                Err(error) => {
                    warnings.push(format!(
                        "无法检查容器「{}」的端口映射：{error}",
                        summary.name
                    ));
                    None
                }
            };
            let running = detail.as_ref().map(|detail| detail.running).unwrap_or(true);
            if !running {
                continue;
            }
            let container_id = detail
                .as_ref()
                .map(|detail| detail.id.clone())
                .filter(|id| !id.trim().is_empty())
                .unwrap_or_else(|| summary.id.clone());
            let dedupe_key = format!(
                "{}|{}",
                discovery.engine.engine_id,
                container_id.to_ascii_lowercase()
            );
            if !seen.insert(dedupe_key) {
                continue;
            }
            let container_name = detail
                .as_ref()
                .map(|detail| detail.name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| summary.name.clone());
            let image = detail
                .as_ref()
                .map(|detail| detail.image.clone())
                .filter(|image| !image.trim().is_empty())
                .unwrap_or_else(|| summary.image.clone());
            let published = detail
                .as_ref()
                .map(|detail| detail.ports.clone())
                .filter(|ports| !ports.is_empty())
                .unwrap_or(parsed_published);
            let compose_project = detail
                .as_ref()
                .and_then(|detail| detail.compose_project.clone())
                .or(summary.compose_project);
            let compose_service = detail
                .as_ref()
                .and_then(|detail| detail.compose_service.clone())
                .or(summary.compose_service);
            containers.push(ContainerPortMapping {
                host: host.clone(),
                container_id,
                container_name,
                image,
                running,
                compose_project,
                compose_service,
                published,
                exposed,
            });
        }
    }
    containers.sort_by(|a, b| {
        docker_host_location(&a.host)
            .label()
            .cmp(&docker_host_location(&b.host).label())
            .then_with(|| a.container_name.cmp(&b.container_name))
            .then_with(|| a.container_id.cmp(&b.container_id))
    });
    (containers, warnings)
}

fn is_docker_managed(entry: &HostPortEntry) -> bool {
    let process = entry.process.as_deref().unwrap_or("").to_ascii_lowercase();
    process.contains("docker")
        || process.contains("wslrelay")
        || process.contains("vpnkit")
        || process.contains("containerd")
        || process.contains("com.docker")
}

fn entry_description(entry: &HostPortEntry) -> String {
    let mut text = format!("{} {}", entry.display_address(), entry.display_process());
    if let Some(task) = entry.associated_task.as_deref() {
        text.push_str(&format!("（关联任务：{task}）"));
    }
    text
}

pub fn analyze_port_insights(
    locations: &[PortLocationView],
    containers: &[ContainerPortMapping],
    config: &DevConfig,
) -> Vec<PortInsight> {
    let mut insights = Vec::new();

    // Host listening conflicts: same port with different PIDs in the same execution location.
    for view in locations {
        let mut by_port: BTreeMap<u16, Vec<&HostPortEntry>> = BTreeMap::new();
        for entry in &view.entries {
            by_port.entry(entry.port).or_default().push(entry);
        }
        for (port, entries) in by_port {
            if entries.len() <= 1 {
                continue;
            }
            let unique_pids: HashSet<Option<u32>> = entries.iter().map(|entry| entry.pid).collect();
            if unique_pids.len() <= 1 {
                continue;
            }
            if entries.iter().all(|entry| is_docker_managed(entry)) {
                continue;
            }
            let detail = entries
                .iter()
                .map(|entry| entry_description(entry))
                .collect::<Vec<_>>()
                .join("；");
            insights.push(PortInsight {
                kind: PortInsightKind::Conflict,
                port: Some(port),
                location: Some(view.location.clone()),
                title: format!("{} 端口 {port} 存在多个监听进程", view.location.label()),
                detail: format!(
                    "同一执行环境端口 {port} 被多个不同进程监听：{detail}。BackSwitch 不会按端口结束进程；请核对占用来源并调整配置或手动处理。"
                ),
            });
        }
    }

    // Shared Nginx bindings are legitimate multi-site entries, not port conflicts.
    for binding in &config.containers {
        let sites: Vec<&DevNginxSite> = config
            .nginx_sites
            .iter()
            .filter(|site| site.container_binding_id.trim() == binding.id)
            .collect();
        if sites.len() < 2 {
            continue;
        }
        let mapping = containers.iter().find(|mapping| {
            (!binding.container_id.trim().is_empty()
                && mapping
                    .container_id
                    .eq_ignore_ascii_case(binding.container_id.trim()))
                || (!binding.container_name.trim().is_empty()
                    && mapping
                        .container_name
                        .eq_ignore_ascii_case(binding.container_name.trim()))
        });
        let port = mapping
            .and_then(|mapping| mapping.published.iter().map(|port| port.host_port).min())
            .or_else(|| {
                sites
                    .iter()
                    .filter_map(|site| {
                        url::Url::parse(site.site_url.trim())
                            .ok()
                            .and_then(|url| url.port_or_known_default())
                    })
                    .min()
            });
        let names = sites
            .iter()
            .map(|site| site.name.clone())
            .collect::<Vec<_>>()
            .join("、");
        let port_text = match port {
            Some(port) => format!("主机端口 {port}"),
            None => "未发现已发布端口".into(),
        };
        insights.push(PortInsight {
            kind: PortInsightKind::SharedNginx,
            port,
            location: mapping.map(|mapping| docker_host_location(&mapping.host)),
            title: format!("共享 Nginx 入口：{}（{} 个站点）", binding.name, sites.len()),
            detail: format!(
                "共享容器「{}」被 {} 个 Nginx 站点复用（{names}），{port_text}属于合法共用入口，不视为端口冲突；释放一个站点不会自动停止共享容器。",
                binding.name,
                sites.len()
            ),
        });
    }

    // Two containers publishing the same host port on the same Docker host.
    let mut published_groups: HashMap<(String, u16, String), Vec<&ContainerPortMapping>> =
        HashMap::new();
    for mapping in containers {
        for port in &mapping.published {
            published_groups
                .entry((
                    mapping.host.label(),
                    port.host_port,
                    port.protocol.to_ascii_lowercase(),
                ))
                .or_default()
                .push(mapping);
        }
    }
    let mut groups: Vec<_> = published_groups.into_iter().collect();
    groups.sort_by(|a, b| a.0.cmp(&b.0));
    for ((host_label, host_port, protocol), mappings) in groups {
        let unique_containers: HashSet<&str> = mappings
            .iter()
            .map(|mapping| mapping.container_id.as_str())
            .collect();
        if unique_containers.len() <= 1 {
            continue;
        }
        let names = mappings
            .iter()
            .map(|mapping| mapping.container_name.clone())
            .collect::<Vec<_>>()
            .join("、");
        insights.push(PortInsight {
            kind: PortInsightKind::Conflict,
            port: Some(host_port),
            location: None,
            title: format!("{host_label} 主机端口 {host_port}/{protocol} 被多个容器映射"),
            detail: format!(
                "Docker 主机 {host_label} 上容器 {names} 都映射主机端口 {host_port}/{protocol}；请核对 Compose 或容器端口映射配置，BackSwitch 不会自动停止或修改容器。"
            ),
        });
    }

    // A container publishing a host port already held by a non-Docker process.
    let mut seen_mapping_conflicts: HashSet<(String, String, u16)> = HashSet::new();
    for mapping in containers {
        let location = docker_host_location(&mapping.host);
        let Some(view) = locations.iter().find(|view| view.location == location) else {
            continue;
        };
        for port in &mapping.published {
            let occupying: Vec<&HostPortEntry> = view
                .entries
                .iter()
                .filter(|entry| {
                    entry.port == port.host_port
                        && entry.protocol.eq_ignore_ascii_case(&port.protocol)
                        && !is_docker_managed(entry)
                })
                .collect();
            if occupying.is_empty() {
                continue;
            }
            let key = (
                mapping.container_id.clone(),
                location.label(),
                port.host_port,
            );
            if !seen_mapping_conflicts.insert(key) {
                continue;
            }
            let detail = occupying
                .iter()
                .map(|entry| entry_description(entry))
                .collect::<Vec<_>>()
                .join("；");
            insights.push(PortInsight {
                kind: PortInsightKind::Conflict,
                port: Some(port.host_port),
                location: Some(location.clone()),
                title: format!("容器端口映射冲突：主机端口 {}", port.host_port),
                detail: format!(
                    "容器「{}」将主机端口 {} 映射到容器端口 {}/{}，但{}已有非 Docker 进程监听：{detail}。请核对端口占用；BackSwitch 不会结束该进程或改写容器映射。",
                    mapping.container_name,
                    port.host_port,
                    port.container_port,
                    port.protocol,
                    location.label(),
                ),
            });
        }
    }

    insights.sort_by(|a, b| {
        let rank = |kind: PortInsightKind| match kind {
            PortInsightKind::Conflict => 0,
            PortInsightKind::SharedNginx => 1,
            PortInsightKind::Info => 2,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| a.port.cmp(&b.port))
            .then_with(|| a.title.cmp(&b.title))
    });
    insights.dedup_by(|a, b| a.kind == b.kind && a.title == b.title && a.detail == b.detail);
    insights
}

pub fn build_dev_ports_view(
    config: &DevConfig,
    runs: &[DevTaskSnapshot],
    backend: &dyn DevPortBackend,
    runtime: &DockerRuntime,
    checked_unix_ms: i64,
) -> DevPortsView {
    let mut locations = backend.list_locations();
    for project in &config.projects {
        for task in &project.tasks {
            let location = target_location(&task.target);
            if !locations.contains(&location) {
                locations.push(location);
            }
        }
    }
    locations.sort_by_key(crate::dev_scan::environment_sort_key);
    locations.dedup();
    if locations.is_empty() {
        locations.push(DevLocation::Windows);
    }

    let mut associations: Vec<(DevLocation, u32, String)> = Vec::new();
    for project in &config.projects {
        for task in &project.tasks {
            let location = target_location(&task.target);
            for run in runs {
                if run.project_id == project.id
                    && run.task_id == task.id
                    && matches!(run.phase, DevRunPhase::Running | DevRunPhase::Starting)
                {
                    if let Some(pid) = run.pid {
                        associations.push((
                            location.clone(),
                            pid,
                            format!("{} / {}", project.name, task.name),
                        ));
                    }
                }
            }
        }
    }

    let mut warnings = Vec::new();
    let mut location_views = Vec::new();
    for location in &locations {
        match backend.host_ports(location) {
            Ok(mut entries) => {
                for entry in &mut entries {
                    if let Some(pid) = entry.pid {
                        let mut names: Vec<&str> = associations
                            .iter()
                            .filter(|(assoc_location, assoc_pid, _)| {
                                assoc_location == location && *assoc_pid == pid
                            })
                            .map(|(_, _, name)| name.as_str())
                            .collect();
                        names.sort();
                        names.dedup();
                        if !names.is_empty() {
                            entry.associated_task = Some(names.join("、"));
                        }
                    }
                }
                sort_host_entries(&mut entries);
                location_views.push(PortLocationView {
                    location: location.clone(),
                    entries,
                    error: None,
                });
            }
            Err(error) => location_views.push(PortLocationView {
                location: location.clone(),
                entries: Vec::new(),
                error: Some(error),
            }),
        }
    }

    let mut docker_hosts = Vec::new();
    for location in &locations {
        let host = match location {
            DevLocation::Windows => DockerHost::Windows,
            DevLocation::Wsl { distro } => DockerHost::Wsl {
                distro: distro.clone(),
            },
        };
        if !docker_hosts.contains(&host) {
            docker_hosts.push(host);
        }
    }
    if docker_hosts.is_empty() {
        docker_hosts.push(DockerHost::Windows);
    }
    let (containers, docker_warnings) = collect_container_port_mappings(runtime, &docker_hosts);
    warnings.extend(docker_warnings);
    let insights = analyze_port_insights(&location_views, &containers, config);

    DevPortsView {
        locations: location_views,
        containers,
        insights,
        warnings,
        checked_unix_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{
        apply_create, apply_create_container, apply_create_nginx_site, DevConfig,
        DevContainerDraft, DevNginxSiteDraft, DevTask, NginxMode, WindowsShell,
    };
    use crate::dev_runtime::DevRunPhase;

    fn entry(address: &str, port: u16, pid: Option<u32>, process: &str) -> HostPortEntry {
        HostPortEntry {
            address: address.into(),
            port,
            pid,
            process: Some(process.into()),
            protocol: "tcp".into(),
            associated_task: None,
        }
    }

    fn view_with_entries(entries: Vec<HostPortEntry>) -> Vec<PortLocationView> {
        vec![PortLocationView {
            location: DevLocation::Windows,
            entries,
            error: None,
        }]
    }

    #[test]
    fn parses_docker_ps_ports_into_published_and_exposed() {
        let (published, exposed) = parse_docker_ports_text(
            "0.0.0.0:8080->80/tcp, :::8080->80/tcp, 127.0.0.1:5432->5432/tcp, 443/tcp, 443/tcp",
        );
        assert_eq!(published.len(), 3);
        assert!(published.iter().any(|port| port.host_port == 5432
            && port.host_ip == "127.0.0.1"
            && port.container_port == 5432));
        assert!(published
            .iter()
            .any(|port| port.host_ip == "::" && port.host_port == 8080));
        assert_eq!(
            exposed,
            vec![
                ExposedPort {
                    port: 80,
                    protocol: "tcp".into()
                },
                ExposedPort {
                    port: 443,
                    protocol: "tcp".into()
                },
                ExposedPort {
                    port: 5432,
                    protocol: "tcp".into()
                },
            ]
        );
        let (published, exposed) =
            parse_docker_ports_text("53/udp, garbage, 127.0.0.1:abc->80/tcp");
        assert!(published.is_empty());
        assert_eq!(
            exposed,
            vec![
                ExposedPort {
                    port: 53,
                    protocol: "udp".into()
                },
                ExposedPort {
                    port: 80,
                    protocol: "tcp".into()
                }
            ]
        );
    }

    #[test]
    fn parses_windows_netstat_and_tasklist_outputs() {
        let netstat = "活动连接\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  TCP    0.0.0.0:3000           0.0.0.0:0              LISTENING       4321\r\n  TCP    127.0.0.1:5432         0.0.0.0:0              LISTENING       123\r\n  TCP    [::]:8080              [::]:0                 LISTENING       4321\r\n  TCP    127.0.0.1:5000         127.0.0.1:3000         ESTABLISHED     4321\r\n  TCP    0.0.0.0:9229           0.0.0.0:0              LISTENING       0\r\n";
        let entries = parse_windows_netstat(netstat);
        assert_eq!(entries.len(), 4);
        assert!(entries
            .iter()
            .any(|e| e.address == "0.0.0.0" && e.port == 3000 && e.pid == Some(4321)));
        assert!(entries
            .iter()
            .any(|e| e.address == "::" && e.port == 8080 && e.pid == Some(4321)));
        assert!(entries
            .iter()
            .any(|e| e.address == "0.0.0.0" && e.port == 9229 && e.pid == Some(0)));
        let tasklist = "\"node.exe\",\"4321\",\"Console\",\"1\",\"12,345 K\"\r\n\"postgres.exe\",\"123\",\"Services\",\"0\",\"8,000 K\"\r\n\"INFO: No tasks are running\",\"\"\r\n";
        let names = parse_windows_tasklist(tasklist);
        assert_eq!(names.get(&4321).map(String::as_str), Some("node.exe"));
        assert_eq!(names.get(&123).map(String::as_str), Some("postgres.exe"));
        assert!(!names.contains_key(&0));
    }

    #[test]
    fn detects_true_conflicts_but_not_dual_stack_or_shared_nginx_entries() {
        let config = DevConfig::default();
        // Dual-stack same PID is not a conflict.
        let dual = view_with_entries(vec![
            entry("0.0.0.0", 3000, Some(10), "node"),
            entry("::", 3000, Some(10), "node"),
        ]);
        assert!(analyze_port_insights(&dual, &[], &config).is_empty());

        // Different processes on the same port are a conflict.
        let conflict = view_with_entries(vec![
            entry("127.0.0.1", 3000, Some(10), "node"),
            entry("0.0.0.0", 3000, Some(20), "python"),
        ]);
        let insights = analyze_port_insights(&conflict, &[], &config);
        assert_eq!(insights.len(), 1);
        assert_eq!(insights[0].kind, PortInsightKind::Conflict);
        assert_eq!(insights[0].port, Some(3000));
        assert!(insights[0].detail.contains("node"));
        assert!(insights[0].detail.contains("python"));

        // Docker proxy listeners alone are not treated as conflicts.
        let docker_only = view_with_entries(vec![
            entry("0.0.0.0", 8080, Some(10), "com.docker.backend"),
            entry("::", 8080, Some(11), "docker-proxy"),
        ]);
        assert!(analyze_port_insights(&docker_only, &[], &config).is_empty());

        // Shared container used by two Nginx sites is a legitimate shared entry.
        let config = DevConfig::default();
        let (config, container) = apply_create_container(
            &config,
            DevContainerDraft {
                name: "共享 Nginx".into(),
                container_id: "cid-nginx".into(),
                ..DevContainerDraft::default()
            },
        )
        .unwrap();
        let make_site = |name: &str, url: &str| {
            let mut draft = DevNginxSiteDraft::default();
            draft.name = name.into();
            draft.mode = NginxMode::SharedContainer;
            draft.container_binding_id = container.id.clone();
            draft.site_url = url.into();
            draft
        };
        let (config, _) =
            apply_create_nginx_site(&config, make_site("前台", "http://a.localhost:8080/"))
                .unwrap();
        let (config, _) =
            apply_create_nginx_site(&config, make_site("管理端", "http://b.localhost:8080/"))
                .unwrap();
        let containers = vec![ContainerPortMapping {
            host: DockerHost::Windows,
            container_id: "cid-nginx".into(),
            container_name: "shared-nginx".into(),
            image: "nginx:latest".into(),
            running: true,
            compose_project: None,
            compose_service: None,
            published: vec![DockerPublishedPort {
                host_ip: "127.0.0.1".into(),
                host_port: 8080,
                container_port: 80,
                protocol: "tcp".into(),
            }],
            exposed: vec![ExposedPort {
                port: 80,
                protocol: "tcp".into(),
            }],
        }];
        let docker_entries = view_with_entries(vec![entry(
            "127.0.0.1",
            8080,
            Some(99),
            "com.docker.backend",
        )]);
        let insights = analyze_port_insights(&docker_entries, &containers, &config);
        assert_eq!(insights.len(), 1);
        assert_eq!(insights[0].kind, PortInsightKind::SharedNginx);
        assert_eq!(insights[0].port, Some(8080));
        assert!(insights[0].detail.contains("合法共用入口"));
        assert!(insights[0].detail.contains("不会自动停止共享容器"));
    }

    #[test]
    fn detects_container_mapping_conflicts_with_host_processes_and_between_containers() {
        let config = DevConfig::default();
        let containers = vec![
            ContainerPortMapping {
                host: DockerHost::Windows,
                container_id: "cid-1".into(),
                container_name: "web-a".into(),
                image: "nginx".into(),
                running: true,
                compose_project: None,
                compose_service: None,
                published: vec![DockerPublishedPort {
                    host_ip: "0.0.0.0".into(),
                    host_port: 8080,
                    container_port: 80,
                    protocol: "tcp".into(),
                }],
                exposed: vec![],
            },
            ContainerPortMapping {
                host: DockerHost::Windows,
                container_id: "cid-2".into(),
                container_name: "web-b".into(),
                image: "nginx".into(),
                running: true,
                compose_project: None,
                compose_service: None,
                published: vec![DockerPublishedPort {
                    host_ip: "0.0.0.0".into(),
                    host_port: 8080,
                    container_port: 80,
                    protocol: "tcp".into(),
                }],
                exposed: vec![],
            },
        ];
        let host = view_with_entries(vec![entry("0.0.0.0", 8080, Some(77), "node")]);
        let insights = analyze_port_insights(&host, &containers, &config);
        assert!(insights
            .iter()
            .any(|insight| insight.kind == PortInsightKind::Conflict
                && insight.title.contains("被多个容器映射")));
        assert!(insights
            .iter()
            .any(|insight| insight.kind == PortInsightKind::Conflict
                && insight.title.contains("容器端口映射冲突")
                && insight.detail.contains("node")));
    }

    #[test]
    fn build_view_associates_running_task_and_keeps_location_errors() {
        struct FakeBackend;
        impl DevPortBackend for FakeBackend {
            fn list_locations(&self) -> Vec<DevLocation> {
                vec![
                    DevLocation::Windows,
                    DevLocation::Wsl {
                        distro: "Ubuntu".into(),
                    },
                ]
            }

            fn host_ports(&self, location: &DevLocation) -> Result<Vec<HostPortEntry>, String> {
                match location {
                    DevLocation::Windows => Ok(vec![entry("127.0.0.1", 5173, Some(55), "node")]),
                    DevLocation::Wsl { .. } => Err("模拟不可达".into()),
                }
            }
        }
        struct EmptyDocker;
        impl crate::dev_docker::DockerBackend for EmptyDocker {
            fn info(
                &self,
                _host: &DockerHost,
            ) -> Result<crate::dev_docker::DockerEngineInfo, String> {
                Err("docker unavailable in test".into())
            }
            fn list_containers(
                &self,
                _host: &DockerHost,
                _all: bool,
            ) -> Result<Vec<crate::dev_docker::DockerContainerSummary>, String> {
                Err("docker unavailable in test".into())
            }
            fn inspect_container(
                &self,
                _host: &DockerHost,
                _selector: &str,
            ) -> Result<crate::dev_docker::DockerContainerDetail, String> {
                Err("docker unavailable in test".into())
            }
            fn start_container(&self, _host: &DockerHost, _id: &str) -> Result<(), String> {
                Err("unused".into())
            }
            fn stop_container(&self, _host: &DockerHost, _id: &str) -> Result<(), String> {
                Err("unused".into())
            }
            fn container_logs(
                &self,
                _host: &DockerHost,
                _id: &str,
                _tail: u32,
            ) -> Result<String, String> {
                Err("unused".into())
            }
            fn compose_config(
                &self,
                _spec: &crate::dev_docker::ComposeSpec,
            ) -> Result<crate::dev_docker::ComposeConfigInfo, String> {
                Err("unused".into())
            }
            fn compose_ps(
                &self,
                _spec: &crate::dev_docker::ComposeSpec,
            ) -> Result<Vec<crate::dev_docker::ComposeContainer>, String> {
                Err("unused".into())
            }
            fn compose_up(
                &self,
                _spec: &crate::dev_docker::ComposeSpec,
                _services: &[String],
            ) -> Result<(), String> {
                Err("unused".into())
            }
            fn compose_logs(
                &self,
                _spec: &crate::dev_docker::ComposeSpec,
                _services: &[String],
                _tail: u32,
            ) -> Result<String, String> {
                Err("unused".into())
            }
        }
        struct EmptyHttp;
        impl crate::dev_docker::HttpChecker for EmptyHttp {
            fn probe<'a>(
                &'a self,
                url: &'a str,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = crate::dev_docker::HttpProbe> + Send + 'a>,
            > {
                Box::pin(async move {
                    crate::dev_docker::HttpProbe {
                        url: url.to_string(),
                        ok: false,
                        status: None,
                        error: Some("unused".into()),
                    }
                })
            }
        }
        let runtime = DockerRuntime::with_backend(
            std::sync::Arc::new(EmptyDocker),
            std::sync::Arc::new(EmptyHttp),
        );
        let task_id = "task-1".to_string();
        let draft = crate::dev::DevProjectDraft {
            name: "前端".into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: crate::dev::NodeVersionPolicy::Auto,
            default_task_id: task_id.clone(),
            tasks: vec![DevTask {
                id: task_id.clone(),
                name: "启动".into(),
                persistent: true,
                target: DevTarget::Windows {
                    working_dir: "D:\\Work\\web".into(),
                    shell: WindowsShell::Direct,
                    program: "npm".into(),
                    args: vec!["run".into(), "dev".into()],
                },
                node_version: crate::dev::NodeVersionPolicy::Auto,
                package_manager: crate::dev::PackageManagerPolicy::Auto,
            }],
        };
        let (config, project) = apply_create(&DevConfig::default(), draft).unwrap();
        let runs = vec![DevTaskSnapshot {
            project_id: project.id.clone(),
            task_id: task_id.clone(),
            run_id: 1,
            phase: DevRunPhase::Running,
            pid: Some(55),
            exit_code: None,
            message: "运行中".into(),
            started_at: None,
            finished_at: None,
        }];
        let view = build_dev_ports_view(&config, &runs, &FakeBackend, &runtime, 123);
        assert_eq!(view.locations.len(), 2);
        let windows = view
            .locations
            .iter()
            .find(|item| item.location == DevLocation::Windows)
            .unwrap();
        assert_eq!(
            windows.entries[0].associated_task.as_deref(),
            Some("前端 / 启动")
        );
        let wsl = view
            .locations
            .iter()
            .find(|item| {
                item.location
                    == DevLocation::Wsl {
                        distro: "Ubuntu".into(),
                    }
            })
            .unwrap();
        assert!(wsl.error.is_some());
        assert!(view
            .warnings
            .iter()
            .any(|warning| warning.contains("Docker")));
    }
}
