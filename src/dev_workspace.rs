use crate::dev::{
    DevConfig, DevProject, DevReadiness, DevTarget, DevTask, DevTaskRef, DevWorkspaceTask,
};
use crate::dev_ports::PortLocationView;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspacePreflightStatus {
    Start,
    Reuse,
    Unavailable,
}

impl WorkspacePreflightStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "将启动",
            Self::Reuse => "将复用",
            Self::Unavailable => "不可用",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePreflightTask {
    pub project_id: String,
    pub task_id: String,
    pub display_name: String,
    pub project_name: String,
    pub task_name: String,
    pub persistent: bool,
    pub readiness_label: String,
    pub depends_on: Vec<DevTaskRef>,
    pub timeout_ms: u64,
    pub retry_count: u8,
    pub retry_interval_ms: u64,
    pub status: WorkspacePreflightStatus,
    pub issues: Vec<String>,
}

impl WorkspacePreflightTask {
    pub fn key(&self) -> DevTaskRef {
        DevTaskRef {
            project_id: self.project_id.clone(),
            task_id: self.task_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspacePreflight {
    pub workspace_id: String,
    pub workspace_name: String,
    pub tasks: Vec<WorkspacePreflightTask>,
    pub layers: Vec<Vec<DevTaskRef>>,
    pub issues: Vec<String>,
    pub can_start: bool,
}

fn target_location(target: &DevTarget) -> crate::dev::DevLocation {
    match target {
        DevTarget::Windows { .. } => crate::dev::DevLocation::Windows,
        DevTarget::Wsl { distro, .. } => crate::dev::DevLocation::Wsl {
            distro: distro.trim().to_string(),
        },
    }
}

fn find_project_task<'a>(
    config: &'a DevConfig,
    reference: &DevTaskRef,
) -> Option<(&'a DevProject, &'a DevTask)> {
    let project = config
        .projects
        .iter()
        .find(|project| project.id == reference.project_id.trim())?;
    let task = project
        .tasks
        .iter()
        .find(|task| task.id == reference.task_id.trim())?;
    Some((project, task))
}

fn normalized_ref(project_id: &str, task_id: &str) -> DevTaskRef {
    DevTaskRef {
        project_id: project_id.trim().to_string(),
        task_id: task_id.trim().to_string(),
    }
}

fn task_display_name(config: &DevConfig, reference: &DevTaskRef) -> String {
    match find_project_task(config, reference) {
        Some((project, task)) => format!("{} / {}", project.name, task.name),
        None => format!("{} / {}", reference.project_id, reference.task_id),
    }
}

fn effective_readiness_label(task: &DevTask, readiness: &DevReadiness) -> String {
    match readiness {
        DevReadiness::Auto => {
            if task.persistent {
                "自动：进程存活".into()
            } else {
                "自动：一次性任务成功退出".into()
            }
        }
        other => other.label(),
    }
}

fn collect_cycles(
    nodes: &BTreeSet<DevTaskRef>,
    edges: &BTreeMap<DevTaskRef, Vec<DevTaskRef>>,
    config: &DevConfig,
    issues: &mut Vec<String>,
) {
    fn visit(
        node: &DevTaskRef,
        nodes: &BTreeSet<DevTaskRef>,
        edges: &BTreeMap<DevTaskRef, Vec<DevTaskRef>>,
        config: &DevConfig,
        colors: &mut HashMap<DevTaskRef, u8>,
        stack: &mut Vec<DevTaskRef>,
        reported: &mut HashSet<String>,
        issues: &mut Vec<String>,
    ) {
        colors.insert(node.clone(), 1);
        stack.push(node.clone());
        if let Some(dependencies) = edges.get(node) {
            for dependency in dependencies {
                if !nodes.contains(dependency) {
                    continue;
                }
                match colors.get(dependency).copied().unwrap_or(0) {
                    0 => visit(
                        dependency, nodes, edges, config, colors, stack, reported, issues,
                    ),
                    1 => {
                        if let Some(position) = stack.iter().position(|item| item == dependency) {
                            let mut cycle: Vec<DevTaskRef> = stack[position..].to_vec();
                            cycle.push(dependency.clone());
                            let names = cycle
                                .iter()
                                .map(|item| task_display_name(config, item))
                                .collect::<Vec<_>>()
                                .join(" → ");
                            let mut canonical: Vec<String> = cycle
                                .iter()
                                .map(|item| format!("{}/{}", item.project_id, item.task_id))
                                .collect();
                            canonical.sort();
                            let key = canonical.join("|");
                            if reported.insert(key) {
                                issues.push(format!("循环依赖：{names}"));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        stack.pop();
        colors.insert(node.clone(), 2);
    }

    let mut colors = HashMap::new();
    let mut stack = Vec::new();
    let mut reported = HashSet::new();
    for node in nodes {
        if colors.get(node).copied().unwrap_or(0) == 0 {
            visit(
                node,
                nodes,
                edges,
                config,
                &mut colors,
                &mut stack,
                &mut reported,
                issues,
            );
        }
    }
}

fn compute_layers(
    nodes: &BTreeSet<DevTaskRef>,
    dependencies: &BTreeMap<DevTaskRef, Vec<DevTaskRef>>,
) -> Vec<Vec<DevTaskRef>> {
    let mut indegree: BTreeMap<DevTaskRef, usize> =
        nodes.iter().map(|node| (node.clone(), 0usize)).collect();
    let mut dependents: BTreeMap<DevTaskRef, Vec<DevTaskRef>> = BTreeMap::new();
    for node in nodes {
        if let Some(deps) = dependencies.get(node) {
            for dependency in deps {
                if nodes.contains(dependency) {
                    *indegree.entry(node.clone()).or_insert(0) += 1;
                    dependents
                        .entry(dependency.clone())
                        .or_default()
                        .push(node.clone());
                }
            }
        }
    }
    let mut layers = Vec::new();
    let mut remaining: BTreeSet<DevTaskRef> = nodes.clone();
    loop {
        let layer: Vec<DevTaskRef> = remaining
            .iter()
            .filter(|node| indegree.get(*node).copied().unwrap_or(0) == 0)
            .cloned()
            .collect();
        if layer.is_empty() {
            break;
        }
        for node in &layer {
            remaining.remove(node);
            if let Some(children) = dependents.get(node) {
                for child in children {
                    if let Some(value) = indegree.get_mut(child) {
                        *value = value.saturating_sub(1);
                    }
                }
            }
        }
        layers.push(layer);
    }
    layers
}

fn reaches(
    from: &DevTaskRef,
    target: &DevTaskRef,
    edges: &BTreeMap<DevTaskRef, Vec<DevTaskRef>>,
    visited: &mut HashSet<DevTaskRef>,
) -> bool {
    let Some(deps) = edges.get(from) else {
        return false;
    };
    for dependency in deps {
        if dependency == target {
            return true;
        }
        if visited.insert(dependency.clone()) && reaches(dependency, target, edges, visited) {
            return true;
        }
    }
    false
}

fn related_by_dependency(
    a: &DevTaskRef,
    b: &DevTaskRef,
    edges: &BTreeMap<DevTaskRef, Vec<DevTaskRef>>,
) -> bool {
    let mut visited = HashSet::new();
    reaches(a, b, edges, &mut visited) || {
        visited.clear();
        reaches(b, a, edges, &mut visited)
    }
}

fn readiness_port(
    task: &DevTask,
    reference: &DevTaskRef,
    workspace_task: &DevWorkspaceTask,
) -> Option<(crate::dev::DevLocation, u16)> {
    let location = target_location(&task.target);
    match &workspace_task.readiness {
        DevReadiness::Tcp { port, .. } if *port > 0 => Some((location, *port)),
        DevReadiness::Http { url, .. } => {
            let url = url::Url::parse(url.trim()).ok()?;
            let port = url.port_or_known_default()?;
            Some((location, port))
        }
        _ => {
            let _ = reference;
            None
        }
    }
}

pub fn preflight_workspace(
    config: &DevConfig,
    workspace_id: &str,
    running_tasks: &[DevTaskRef],
    occupied_ports: &[PortLocationView],
) -> Result<WorkspacePreflight, String> {
    let workspace = config
        .workspaces
        .iter()
        .find(|workspace| workspace.id == workspace_id)
        .ok_or_else(|| "工作空间不存在".to_string())?;
    let running_set: HashSet<DevTaskRef> = running_tasks
        .iter()
        .map(|item| normalized_ref(&item.project_id, &item.task_id))
        .collect();

    let mut issues: Vec<String> = Vec::new();
    let mut preflight_tasks: Vec<WorkspacePreflightTask> = Vec::new();
    let mut nodes: BTreeSet<DevTaskRef> = BTreeSet::new();
    let mut edges: BTreeMap<DevTaskRef, Vec<DevTaskRef>> = BTreeMap::new();
    let mut task_by_key: HashMap<DevTaskRef, DevWorkspaceTask> = HashMap::new();
    let mut duplicate_keys: HashSet<DevTaskRef> = HashSet::new();

    for workspace_task in &workspace.tasks {
        let key = normalized_ref(&workspace_task.project_id, &workspace_task.task_id);
        if task_by_key
            .insert(key.clone(), workspace_task.clone())
            .is_some()
        {
            if duplicate_keys.insert(key.clone()) {
                issues.push(format!(
                    "工作空间任务引用重复：{}",
                    task_display_name(config, &key)
                ));
            }
            continue;
        }
        nodes.insert(key.clone());
        edges.insert(
            key.clone(),
            workspace_task
                .depends_on
                .iter()
                .map(|dependency| normalized_ref(&dependency.project_id, &dependency.task_id))
                .collect(),
        );
        let found = find_project_task(config, &key);
        let mut task_issues = Vec::new();
        let (project_name, task_name, persistent, readiness_label, status) = match found {
            Some((project, task)) => {
                let mut status = if running_set.contains(&key) {
                    WorkspacePreflightStatus::Reuse
                } else {
                    WorkspacePreflightStatus::Start
                };
                if let DevReadiness::NginxSite { site_id } = &workspace_task.readiness {
                    if !config
                        .nginx_sites
                        .iter()
                        .any(|site| site.id == site_id.trim())
                    {
                        task_issues.push(format!(
                            "就绪检查引用的 Nginx 站点不存在：{}",
                            site_id.trim()
                        ));
                    }
                }
                if !task_issues.is_empty() {
                    status = WorkspacePreflightStatus::Unavailable;
                }
                (
                    project.name.clone(),
                    task.name.clone(),
                    task.persistent,
                    effective_readiness_label(task, &workspace_task.readiness),
                    status,
                )
            }
            None => {
                task_issues.push(format!("缺少任务：{} / {}", key.project_id, key.task_id));
                if let DevReadiness::NginxSite { site_id } = &workspace_task.readiness {
                    if !config
                        .nginx_sites
                        .iter()
                        .any(|site| site.id == site_id.trim())
                    {
                        task_issues.push(format!(
                            "就绪检查引用的 Nginx 站点不存在：{}",
                            site_id.trim()
                        ));
                    }
                }
                (
                    key.project_id.clone(),
                    key.task_id.clone(),
                    false,
                    workspace_task.readiness.label(),
                    WorkspacePreflightStatus::Unavailable,
                )
            }
        };
        for dependency in &edges[&key] {
            if !nodes.contains(dependency)
                && !workspace.tasks.iter().any(|thread| {
                    normalized_ref(&thread.project_id, &thread.task_id) == *dependency
                })
            {
                task_issues.push(format!(
                    "依赖的任务不在工作空间中：{} / {}",
                    dependency.project_id, dependency.task_id
                ));
            }
        }
        for issue in &task_issues {
            issues.push(format!(
                "{}：{issue}",
                format!("{project_name} / {task_name}")
            ));
        }
        preflight_tasks.push(WorkspacePreflightTask {
            project_id: key.project_id.clone(),
            task_id: key.task_id.clone(),
            display_name: format!("{project_name} / {task_name}"),
            project_name,
            task_name,
            persistent,
            readiness_label,
            depends_on: edges[&key].clone(),
            timeout_ms: if workspace_task.timeout_ms == 0 {
                30_000
            } else {
                workspace_task.timeout_ms
            },
            retry_count: workspace_task.retry_count,
            retry_interval_ms: if workspace_task.retry_interval_ms == 0 {
                1_000
            } else {
                workspace_task.retry_interval_ms
            },
            status,
            issues: task_issues,
        });
    }

    // Missing dependency targets are issues too; deps pointing outside workspace are skipped in graph.
    let mut filtered_edges: BTreeMap<DevTaskRef, Vec<DevTaskRef>> = BTreeMap::new();
    for (key, deps) in &edges {
        let filtered: Vec<DevTaskRef> = deps
            .iter()
            .filter(|dependency| nodes.contains(*dependency))
            .cloned()
            .collect();
        filtered_edges.insert(key.clone(), filtered);
    }
    collect_cycles(&nodes, &filtered_edges, config, &mut issues);

    let workspace_running_names: HashSet<String> = running_tasks
        .iter()
        .map(|item| normalized_ref(&item.project_id, &item.task_id))
        .filter(|key| nodes.contains(key))
        .map(|key| task_display_name(config, &key))
        .collect();

    // Port collisions: explicitly declared readiness ports and currently occupied host ports.
    let mut declared: BTreeMap<(String, u16), Vec<DevTaskRef>> = BTreeMap::new();
    for workspace_task in &workspace.tasks {
        let key = normalized_ref(&workspace_task.project_id, &workspace_task.task_id);
        if duplicate_keys.contains(&key) {
            continue;
        }
        let Some((project, task)) = find_project_task(config, &key) else {
            continue;
        };
        let _ = project;
        if let Some((location, port)) = readiness_port(task, &key, workspace_task) {
            let display = task_display_name(config, &key);
            let entries = declared.entry((location.label(), port)).or_default();
            let mut duplicate_task = false;
            for existing in entries.iter() {
                if existing == &key {
                    duplicate_task = true;
                    break;
                }
                if !related_by_dependency(&key, existing, &filtered_edges) {
                    issues.push(format!(
                        "端口冲突：{} 端口 {port} 同时被任务「{}」与「{}」用于就绪检查",
                        location.label(),
                        display,
                        task_display_name(config, existing)
                    ));
                }
            }
            if !duplicate_task {
                entries.push(key.clone());
            }
            if !running_set.contains(&key) {
                if let Some(location_view) =
                    occupied_ports.iter().find(|view| view.location == location)
                {
                    if let Some(view_error) = &location_view.error {
                        issues.push(format!(
                            "无法确认 {} 端口 {port} 是否可用：{view_error}",
                            location.label()
                        ));
                    } else {
                        for entry in &location_view.entries {
                            if entry.port != port {
                                continue;
                            }
                            if entry
                                .associated_task
                                .as_deref()
                                .is_some_and(|name| workspace_running_names.contains(name))
                            {
                                continue;
                            }
                            issues.push(format!(
                                "端口冲突：{} 端口 {port} 已被 {}（{}）占用，任务「{}」无法使用该就绪端口",
                                location.label(),
                                entry.display_process(),
                                entry.display_address(),
                                display
                            ));
                            break;
                        }
                    }
                }
            }
        }
    }

    let layers = compute_layers(&nodes, &filtered_edges);
    let covered: usize = layers.iter().map(Vec::len).sum();
    let has_cycle = issues.iter().any(|issue| issue.starts_with("循环依赖："));
    if covered < nodes.len() && !has_cycle && !nodes.is_empty() {
        issues.push("工作空间依赖图存在无法排序的任务（可能涉及缺失依赖或循环）".into());
    }
    if nodes.is_empty() {
        issues.push("工作空间尚未添加任务".into());
    }
    issues.sort();
    issues.dedup();
    let can_start = issues.is_empty()
        && !preflight_tasks.is_empty()
        && preflight_tasks
            .iter()
            .all(|task| task.status != WorkspacePreflightStatus::Unavailable);
    Ok(WorkspacePreflight {
        workspace_id: workspace.id.clone(),
        workspace_name: workspace.name.clone(),
        tasks: preflight_tasks,
        layers,
        issues,
        can_start,
    })
}

pub fn release_order_from_layers(
    layers: &[Vec<DevTaskRef>],
    tasks: &[DevWorkspaceTask],
) -> Vec<DevTaskRef> {
    let mut order: Vec<DevTaskRef> = layers
        .iter()
        .rev()
        .flat_map(|layer| layer.iter().cloned())
        .collect();
    let mut seen: HashSet<DevTaskRef> = order.iter().cloned().collect();
    for task in tasks.iter().rev() {
        let key = normalized_ref(&task.project_id, &task.task_id);
        if seen.insert(key.clone()) {
            order.push(key);
        }
    }
    order
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceRunPhase {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Released,
}

impl WorkspaceRunPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "启动中",
            Self::Succeeded => "已就绪",
            Self::Failed => "部分失败",
            Self::Cancelled => "已取消",
            Self::Released => "已释放",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTaskPhase {
    Pending,
    Starting,
    WaitingReady,
    Ready,
    Reused,
    Failed,
    Skipped,
    Cancelled,
    Stopped,
    Released,
}

impl WorkspaceTaskPhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "等待",
            Self::Starting => "启动中",
            Self::WaitingReady => "等待就绪",
            Self::Ready => "已就绪",
            Self::Reused => "已复用",
            Self::Failed => "失败",
            Self::Skipped => "已跳过",
            Self::Cancelled => "已取消",
            Self::Stopped => "已停止",
            Self::Released => "已释放",
        }
    }

    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready | Self::Reused)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceTaskRun {
    pub project_id: String,
    pub task_id: String,
    pub display_name: String,
    pub phase: WorkspaceTaskPhase,
    pub message: String,
    pub attempts: u8,
    pub readiness_label: String,
    pub owned: bool,
    pub started_unix_ms: Option<i64>,
    pub ready_unix_ms: Option<i64>,
}

impl WorkspaceTaskRun {
    pub fn key(&self) -> DevTaskRef {
        DevTaskRef {
            project_id: self.project_id.clone(),
            task_id: self.task_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRunState {
    pub run_id: u64,
    pub workspace_id: String,
    pub workspace_name: String,
    pub phase: WorkspaceRunPhase,
    pub message: String,
    pub tasks: Vec<WorkspaceTaskRun>,
    pub layers: Vec<Vec<DevTaskRef>>,
    pub started_unix_ms: i64,
    pub finished_unix_ms: Option<i64>,
}

impl WorkspaceRunState {
    pub fn task(&self, key: &DevTaskRef) -> Option<&WorkspaceTaskRun> {
        self.tasks
            .iter()
            .find(|task| task.project_id == key.project_id && task.task_id == key.task_id)
    }

    pub fn task_mut(&mut self, key: &DevTaskRef) -> Option<&mut WorkspaceTaskRun> {
        self.tasks
            .iter_mut()
            .find(|task| task.project_id == key.project_id && task.task_id == key.task_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeaseRelease {
    pub removed: bool,
    pub last_lease: bool,
    pub owned: bool,
}

#[derive(Debug, Clone)]
pub struct ActiveWorkspaceRun {
    pub run_id: u64,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevWorkspacesView {
    pub workspaces: Vec<crate::dev::DevWorkspace>,
    pub runs: Vec<WorkspaceRunState>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceRuntimeState {
    pub runs: HashMap<String, WorkspaceRunState>,
    pub active: HashMap<String, ActiveWorkspaceRun>,
    pub leases: HashMap<DevTaskRef, Vec<String>>,
    pub owned_tasks: HashSet<DevTaskRef>,
    pub next_run_id: u64,
}

impl WorkspaceRuntimeState {
    pub fn is_active(&self, workspace_id: &str) -> bool {
        self.active.contains_key(workspace_id)
    }

    pub fn add_lease(&mut self, task: DevTaskRef, workspace_id: &str, owned: bool) {
        if owned {
            self.owned_tasks.insert(task.clone());
        }
        let leases = self.leases.entry(task).or_default();
        if !leases.iter().any(|existing| existing == workspace_id) {
            leases.push(workspace_id.to_string());
        }
    }

    pub fn leases_for(&self, task: &DevTaskRef) -> Vec<String> {
        self.leases.get(task).cloned().unwrap_or_default()
    }

    pub fn inspect_lease_release(&self, task: &DevTaskRef, workspace_id: &str) -> LeaseRelease {
        let Some(leases) = self.leases.get(task) else {
            return LeaseRelease {
                removed: false,
                last_lease: false,
                owned: self.owned_tasks.contains(task),
            };
        };
        let present = leases.iter().any(|item| item == workspace_id);
        if !present {
            return LeaseRelease {
                removed: false,
                last_lease: false,
                owned: self.owned_tasks.contains(task),
            };
        }
        LeaseRelease {
            removed: true,
            last_lease: leases.len() == 1,
            owned: self.owned_tasks.contains(task),
        }
    }

    pub fn remove_lease(&mut self, task: &DevTaskRef, workspace_id: &str) -> LeaseRelease {
        let inspection = self.inspect_lease_release(task, workspace_id);
        if !inspection.removed {
            return inspection;
        }
        let mut remove_entry = false;
        if let Some(leases) = self.leases.get_mut(task) {
            leases.retain(|item| item != workspace_id);
            if leases.is_empty() {
                remove_entry = true;
            }
        }
        if remove_entry {
            self.leases.remove(task);
        }
        if inspection.last_lease && inspection.owned {
            self.owned_tasks.remove(task);
        }
        inspection
    }

    pub fn workspace_has_leases(&self, workspace_id: &str) -> bool {
        self.leases
            .values()
            .any(|leases| leases.iter().any(|item| item == workspace_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{
        apply_create, apply_create_workspace, DevConfig, DevProjectDraft, DevReadiness, DevTask,
        DevWorkspaceDraft, WindowsShell,
    };
    use crate::dev_ports::HostPortEntry;
    use crate::dev_ports::PortLocationView;

    fn task(id: &str, name: &str, persistent: bool) -> DevTask {
        DevTask {
            id: id.into(),
            name: name.into(),
            persistent,
            target: DevTarget::Windows {
                working_dir: "D:\\Work\\demo".into(),
                shell: WindowsShell::Direct,
                program: "node".into(),
                args: vec!["server.js".into()],
            },
            node_version: crate::dev::NodeVersionPolicy::Auto,
            package_manager: crate::dev::PackageManagerPolicy::Auto,
        }
    }

    fn project_with_tasks(name: &str, tasks: Vec<DevTask>) -> (DevConfig, DevProject) {
        let default_task_id = tasks[0].id.clone();
        let draft = DevProjectDraft {
            name: name.into(),
            description: String::new(),
            group: String::new(),
            icon: None,
            favorite: false,
            node_version: crate::dev::NodeVersionPolicy::Auto,
            default_task_id,
            tasks,
        };
        apply_create(&DevConfig::default(), draft).unwrap()
    }

    fn workspace_task(
        project_id: &str,
        task_id: &str,
        depends_on: Vec<DevTaskRef>,
        readiness: DevReadiness,
    ) -> DevWorkspaceTask {
        DevWorkspaceTask {
            project_id: project_id.into(),
            task_id: task_id.into(),
            depends_on,
            readiness,
            timeout_ms: 500,
            retry_count: 0,
            retry_interval_ms: 50,
        }
    }

    fn reference(project: &DevProject, task_id: &str) -> DevTaskRef {
        DevTaskRef {
            project_id: project.id.clone(),
            task_id: task_id.into(),
        }
    }

    #[test]
    fn preflight_builds_layers_and_marks_running_tasks_as_reuse() {
        let (config, api) = project_with_tasks("API", vec![task("api", "Go API", true)]);
        let (config, redis) = {
            let draft = DevProjectDraft {
                name: "Redis".into(),
                description: String::new(),
                group: String::new(),
                icon: None,
                favorite: false,
                node_version: crate::dev::NodeVersionPolicy::Auto,
                default_task_id: "redis".into(),
                tasks: vec![task("redis", "Redis", true)],
            };
            let (config, project) = apply_create(&config, draft).unwrap();
            (config, project)
        };
        let (config, _) = apply_create(&config, {
            DevProjectDraft {
                name: "Frontend".into(),
                description: String::new(),
                group: String::new(),
                icon: None,
                favorite: false,
                node_version: crate::dev::NodeVersionPolicy::Auto,
                default_task_id: "web".into(),
                tasks: vec![task("web", "Web", true)],
            }
        })
        .unwrap();
        let frontend_id = config.projects.last().unwrap().id.clone();
        let api_ref = reference(&api, "api");
        let redis_ref = reference(&redis, "redis");
        let frontend_ref = DevTaskRef {
            project_id: frontend_id,
            task_id: "web".into(),
        };
        let (config, workspace) = apply_create_workspace(
            &config,
            DevWorkspaceDraft {
                name: "商城系统".into(),
                description: String::new(),
                icon: None,
                favorite: false,
                tasks: vec![
                    workspace_task(
                        &redis_ref.project_id,
                        &redis_ref.task_id,
                        vec![],
                        DevReadiness::Auto,
                    ),
                    workspace_task(
                        &api_ref.project_id,
                        &api_ref.task_id,
                        vec![redis_ref.clone()],
                        DevReadiness::Http {
                            url: "http://127.0.0.1:8080/health".into(),
                            expected_statuses: vec![200],
                        },
                    ),
                    workspace_task(
                        &frontend_ref.project_id,
                        &frontend_ref.task_id,
                        vec![api_ref.clone()],
                        DevReadiness::Auto,
                    ),
                ],
            },
        )
        .unwrap();
        let preflight =
            preflight_workspace(&config, &workspace.id, &[redis_ref.clone()], &[]).unwrap();
        assert!(preflight.can_start, "{:?}", preflight.issues);
        assert_eq!(preflight.layers.len(), 3);
        assert_eq!(preflight.layers[0], vec![redis_ref.clone()]);
        assert_eq!(preflight.layers[1], vec![api_ref]);
        assert_eq!(preflight.layers[2], vec![frontend_ref]);
        let redis_task = preflight
            .tasks
            .iter()
            .find(|task| task.project_id == redis_ref.project_id)
            .unwrap();
        assert_eq!(redis_task.status, WorkspacePreflightStatus::Reuse);
        assert_eq!(preflight.tasks[1].status, WorkspacePreflightStatus::Start);
        assert!(preflight.tasks[1]
            .readiness_label
            .contains("http://127.0.0.1:8080/health"));
    }

    #[test]
    fn preflight_reports_full_cycle_missing_tasks_and_nginx_site_issue() {
        let (config, project) = project_with_tasks(
            "Demo",
            vec![
                task("a", "A", true),
                task("b", "B", true),
                task("c", "C", true),
            ],
        );
        let a = reference(&project, "a");
        let b = reference(&project, "b");
        let c = reference(&project, "c");
        let missing = DevTaskRef {
            project_id: project.id.clone(),
            task_id: "missing".into(),
        };
        let (config, workspace) = apply_create_workspace(
            &config,
            DevWorkspaceDraft {
                name: "循环工作空间".into(),
                description: String::new(),
                icon: None,
                favorite: false,
                tasks: vec![
                    workspace_task(
                        &a.project_id,
                        &a.task_id,
                        vec![b.clone()],
                        DevReadiness::Auto,
                    ),
                    workspace_task(
                        &b.project_id,
                        &b.task_id,
                        vec![c.clone()],
                        DevReadiness::Auto,
                    ),
                    workspace_task(
                        &c.project_id,
                        &c.task_id,
                        vec![a.clone()],
                        DevReadiness::Auto,
                    ),
                    workspace_task(
                        &missing.project_id,
                        &missing.task_id,
                        vec![],
                        DevReadiness::NginxSite {
                            site_id: "missing-site".into(),
                        },
                    ),
                ],
            },
        )
        .unwrap();
        let preflight = preflight_workspace(&config, &workspace.id, &[], &[]).unwrap();
        assert!(!preflight.can_start);
        let cycle = preflight
            .issues
            .iter()
            .find(|issue| issue.starts_with("循环依赖："))
            .expect("cycle issue");
        assert!(cycle.contains("Demo / A → Demo / B → Demo / C → Demo / A"));
        assert!(preflight
            .issues
            .iter()
            .any(|issue| issue.contains("缺少任务")));
        assert!(preflight
            .issues
            .iter()
            .any(|issue| issue.contains("Nginx 站点不存在")));
        let missing_task = preflight
            .tasks
            .iter()
            .find(|task| task.task_id == "missing")
            .unwrap();
        assert_eq!(missing_task.status, WorkspacePreflightStatus::Unavailable);
    }

    #[test]
    fn preflight_detects_ports_occupied_by_other_processes_and_allows_workspace_tasks() {
        let (config, project) =
            project_with_tasks("API", vec![task("a", "A", true), task("b", "B", true)]);
        let a = reference(&project, "a");
        let b = reference(&project, "b");
        let (config, workspace) = apply_create_workspace(
            &config,
            DevWorkspaceDraft {
                name: "端口测试".into(),
                description: String::new(),
                icon: None,
                favorite: false,
                tasks: vec![
                    workspace_task(
                        &a.project_id,
                        &a.task_id,
                        vec![],
                        DevReadiness::Tcp {
                            host: "127.0.0.1".into(),
                            port: 3000,
                        },
                    ),
                    workspace_task(
                        &b.project_id,
                        &b.task_id,
                        vec![a.clone()],
                        DevReadiness::Tcp {
                            host: "127.0.0.1".into(),
                            port: 3000,
                        },
                    ),
                ],
            },
        )
        .unwrap();
        // Related tasks may reuse a port sequentially.
        let preflight = preflight_workspace(&config, &workspace.id, &[], &[]).unwrap();
        assert!(preflight.can_start, "{:?}", preflight.issues);

        let occupied = vec![PortLocationView {
            location: crate::dev::DevLocation::Windows,
            entries: vec![HostPortEntry {
                address: "127.0.0.1".into(),
                port: 3000,
                pid: Some(99),
                process: Some("node".into()),
                protocol: "tcp".into(),
                associated_task: None,
            }],
            error: None,
        }];
        let blocked = preflight_workspace(&config, &workspace.id, &[], &occupied).unwrap();
        assert!(!blocked.can_start);
        assert!(blocked
            .issues
            .iter()
            .any(|issue| issue.contains("端口冲突") && issue.contains("node")));

        // If the listener belongs to a running task of this workspace, reuse is accepted.
        let mut allowed_ports = occupied.clone();
        allowed_ports[0].entries[0].associated_task = Some("API / A".into());
        let allowed =
            preflight_workspace(&config, &workspace.id, &[a.clone()], &allowed_ports).unwrap();
        assert!(allowed.can_start, "{:?}", allowed.issues);
    }

    #[test]
    fn workspace_lease_tracking_keeps_last_reference_and_ownership() {
        let mut state = WorkspaceRuntimeState::default();
        let key = DevTaskRef {
            project_id: "p".into(),
            task_id: "t".into(),
        };
        state.add_lease(key.clone(), "ws-a", true);
        state.add_lease(key.clone(), "ws-b", false);
        assert_eq!(state.leases_for(&key).len(), 2);
        let first = state.remove_lease(&key, "ws-a");
        assert!(first.removed && !first.last_lease && first.owned);
        assert!(state.owned_tasks.contains(&key));
        assert_eq!(state.leases_for(&key), vec!["ws-b".to_string()]);
        let second = state.remove_lease(&key, "ws-b");
        assert!(second.removed && second.last_lease && second.owned);
        assert!(!state.owned_tasks.contains(&key));
        assert!(!state.workspace_has_leases("ws-b"));
    }
}
