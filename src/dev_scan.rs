use crate::dev::{
    apply_create, apply_create_scan_root, apply_delete_scan_root, apply_set_scan_root_enabled,
    apply_update, apply_update_scan_root, normalize_scan_root_path, validate_draft_fields,
    DevConfig, DevLocation, DevProject, DevProjectDraft, DevScanRoot, DevScanRootDraft, DevTarget,
    DevTask, NodeVersionPolicy, WindowsShell, WslShell,
};
pub use backswitch_dev_toolchain::scan::{
    detect_local_environment, scan_root_cached, EnvNodeReport, EnvToolReport, EnvironmentReport,
    LocalScanFs, ScanOptions, ScanRootResult, ScannedComposeFile, ScannedProject, ScannedTask,
    WorkspaceInfo, DEFAULT_MAX_CANDIDATES, DEFAULT_MAX_ENTRIES,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedProjectEntry {
    pub key: String,
    pub root_id: String,
    pub root_label: String,
    pub location: DevLocation,
    pub project: ScannedProject,
}

impl ScannedProjectEntry {
    pub fn label(&self) -> String {
        self.root_label.clone()
    }

    pub fn target_working_dir(&self) -> String {
        target_working_dir(&self.location, &self.project.path)
    }

    pub fn default_task(&self) -> Option<&ScannedTask> {
        let key = self.project.default_task_key.as_deref()?;
        self.project.tasks.iter().find(|task| task.key == key)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevScanStore {
    pub root_results: HashMap<String, ScanRootResult>,
    pub candidates: HashMap<String, ScannedProjectEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevScanRootsView {
    pub roots: Vec<DevScanRoot>,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevScanRootOutcome {
    pub root_id: String,
    pub label: String,
    pub path: String,
    pub projects: usize,
    pub scanned_dirs: usize,
    pub scanned_entries: usize,
    pub truncated: bool,
    pub reused_candidates: usize,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevScanBatch {
    pub roots: Vec<DevScanRootOutcome>,
    pub entries: Vec<ScannedProjectEntry>,
    pub warnings: Vec<String>,
    pub cancelled: bool,
    pub truncated: bool,
    pub reused_candidates: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevImportStatus {
    New,
    Existing,
    Conflict,
    NeedsInput,
}

impl DevImportStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::New => "新增",
            Self::Existing => "已有配置",
            Self::Conflict => "冲突",
            Self::NeedsInput => "待补字段",
        }
    }

    pub fn tone(self) -> cpui::Tone {
        match self {
            Self::New => cpui::Tone::Success,
            Self::Existing => cpui::Tone::Accent,
            Self::Conflict => cpui::Tone::Danger,
            Self::NeedsInput => cpui::Tone::Warning,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevImportItem {
    pub entry: ScannedProjectEntry,
    pub status: DevImportStatus,
    pub existing_project_id: Option<String>,
    pub existing_project_name: Option<String>,
    pub notes: Vec<String>,
    pub name_conflict: bool,
    pub needs_default: bool,
    pub selected_by_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevImportPreview {
    pub items: Vec<DevImportItem>,
    pub new_count: usize,
    pub existing_count: usize,
    pub conflict_count: usize,
    pub needs_input_count: usize,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevImportSelection {
    pub key: String,
    pub name: Option<String>,
    pub default_task_key: String,
    pub overwrite_existing: bool,
    pub expected_existing_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DevImportReport {
    pub imported: Vec<String>,
    pub updated: Vec<String>,
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevEnvironmentView {
    pub location: DevLocation,
    pub label: String,
    pub report: Result<EnvironmentReport, String>,
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn scan_project_key(location: &DevLocation, raw_path: &str) -> String {
    let mut bytes = Vec::new();
    match location {
        DevLocation::Windows => bytes.extend_from_slice(b"windows|"),
        DevLocation::Wsl { distro } => {
            bytes.extend_from_slice(b"wsl|");
            bytes.extend_from_slice(distro.trim().as_bytes());
            bytes.push(b'|');
        }
    }
    bytes.extend_from_slice(raw_path.trim().as_bytes());
    format!("{:016x}", fnv1a64(&bytes))
}

pub fn root_label(root: &DevScanRoot) -> String {
    let label = root.label.trim();
    if label.is_empty() {
        root.path.trim().to_string()
    } else {
        label.to_string()
    }
}

pub fn target_working_dir(location: &DevLocation, raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    match location {
        DevLocation::Windows => trimmed.replace('/', "\\"),
        DevLocation::Wsl { .. } => trimmed.to_string(),
    }
}

pub fn normalized_dir(location: &DevLocation, dir: &str) -> String {
    let trimmed = dir.trim();
    match location {
        DevLocation::Windows => {
            let replaced = trimmed.replace('/', "\\");
            let mut value = replaced.trim_end_matches('\\').to_string();
            if value.is_empty() && replaced.starts_with('\\') {
                value = "\\".into();
            }
            value.to_lowercase()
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

fn same_location(a: &DevLocation, b: &DevLocation) -> bool {
    match (a, b) {
        (DevLocation::Windows, DevLocation::Windows) => true,
        (DevLocation::Wsl { distro: left }, DevLocation::Wsl { distro: right }) => {
            left.trim() == right.trim()
        }
        _ => false,
    }
}

fn target_location_dir(target: &DevTarget) -> (DevLocation, String) {
    match target {
        DevTarget::Windows { working_dir, .. } => {
            (DevLocation::Windows, working_dir.trim().to_string())
        }
        DevTarget::Wsl {
            distro,
            working_dir,
            ..
        } => (
            DevLocation::Wsl {
                distro: distro.trim().to_string(),
            },
            working_dir.trim().to_string(),
        ),
    }
}

pub fn find_existing_project<'a>(
    config: &'a DevConfig,
    location: &DevLocation,
    raw_path: &str,
) -> Option<&'a DevProject> {
    let wanted = normalized_dir(location, raw_path);
    config.projects.iter().find(|project| {
        project.tasks.iter().any(|task| {
            let (task_location, task_dir) = target_location_dir(&task.target);
            same_location(&task_location, location)
                && normalized_dir(&task_location, &task_dir) == wanted
        })
    })
}

fn existing_task_matches_candidate(
    existing: &DevTask,
    entry: &ScannedProjectEntry,
    candidate: &ScannedTask,
) -> bool {
    let (task_location, task_dir) = target_location_dir(&existing.target);
    if !same_location(&task_location, &entry.location) {
        return false;
    }
    if normalized_dir(&task_location, &task_dir)
        != normalized_dir(&entry.location, &entry.project.path)
    {
        return false;
    }
    existing.persistent == candidate.persistent
        && existing.target.program().trim() == candidate.program.trim()
        && existing.target.args() == candidate.args.as_slice()
        && existing.package_manager == candidate.package_manager
        && existing.node_version == candidate.node_version
}

fn candidate_matches_existing(entry: &ScannedProjectEntry, existing: &DevProject) -> bool {
    if entry.project.tasks.is_empty() {
        return false;
    }
    let all_tasks_present = entry.project.tasks.iter().all(|candidate| {
        existing
            .tasks
            .iter()
            .any(|task| existing_task_matches_candidate(task, entry, candidate))
    });
    if !all_tasks_present {
        return false;
    }
    match entry
        .project
        .default_task_key
        .as_deref()
        .and_then(|key| entry.project.tasks.iter().find(|task| task.key == key))
    {
        Some(candidate_default) => existing
            .default_task()
            .is_some_and(|task| existing_task_matches_candidate(task, entry, candidate_default)),
        None => true,
    }
}

pub fn build_import_preview(
    config: &DevConfig,
    entries: &[ScannedProjectEntry],
) -> DevImportPreview {
    let mut items = Vec::new();
    for entry in entries {
        let existing = find_existing_project(config, &entry.location, &entry.project.path);
        let mut notes = Vec::new();
        let mut name_conflict = false;
        let (status, existing_project_id, existing_project_name) = if let Some(existing) = existing
        {
            if candidate_matches_existing(entry, existing) {
                if existing.tasks.len() > entry.project.tasks.len() {
                    notes.push(format!(
                        "目录与执行位置已有项目「{}」，包含额外自定义任务，将保留现有配置",
                        existing.name
                    ));
                } else {
                    notes.push(format!("目录与执行位置已有项目「{}」", existing.name));
                }
                (
                    DevImportStatus::Existing,
                    Some(existing.id.clone()),
                    Some(existing.name.clone()),
                )
            } else {
                notes.push(format!(
                    "已有项目「{}」位于同一执行位置和目录，但任务或默认项与扫描结果不同；默认保留当前配置，更新前需要确认",
                    existing.name
                ));
                (
                    DevImportStatus::Conflict,
                    Some(existing.id.clone()),
                    Some(existing.name.clone()),
                )
            }
        } else if entry.project.tasks.is_empty() {
            notes.push("缺少可导入的启动任务，请先在项目目录补充配置或手动添加项目".into());
            (DevImportStatus::NeedsInput, None, None)
        } else {
            let conflict = config.projects.iter().find(|project| {
                project.name.trim().to_lowercase() == entry.project.name.trim().to_lowercase()
            });
            if let Some(project) = conflict {
                name_conflict = true;
                notes.push(format!(
                    "项目名称「{}」已被其他目录的项目使用，请修改名称后再导入",
                    project.name
                ));
                (
                    DevImportStatus::Conflict,
                    Some(project.id.clone()),
                    Some(project.name.clone()),
                )
            } else {
                (DevImportStatus::New, None, None)
            }
        };
        for field in &entry.project.missing_fields {
            if !notes.iter().any(|note| note == field) {
                notes.push(format!("待补字段：{field}"));
            }
        }
        let needs_default = status == DevImportStatus::New
            && !entry.project.tasks.is_empty()
            && entry.project.default_task_key.is_none();
        if needs_default {
            notes.push("存在多个或未明确的启动入口，导入前请选择默认任务".into());
        }
        items.push(DevImportItem {
            entry: entry.clone(),
            status,
            existing_project_id,
            existing_project_name,
            notes,
            name_conflict,
            needs_default,
            selected_by_default: false,
        });
    }

    let mut names: HashMap<String, usize> = HashMap::new();
    for item in &items {
        let name = item.entry.project.name.trim().to_lowercase();
        *names.entry(name).or_insert(0) += 1;
    }
    for item in items.iter_mut() {
        if item.status == DevImportStatus::New {
            let name = item.entry.project.name.trim().to_lowercase();
            if names.get(&name).copied().unwrap_or(0) > 1 {
                item.name_conflict = true;
                item.notes.push(format!(
                    "本次扫描有多个项目使用名称「{}」，请分别修改名称后再导入",
                    item.entry.project.name
                ));
            }
        }
        item.selected_by_default = item.status == DevImportStatus::New
            && !item.name_conflict
            && !item.needs_default
            && !item.entry.project.tasks.is_empty()
            && item.entry.project.default_task_key.is_some();
    }

    DevImportPreview {
        new_count: items
            .iter()
            .filter(|item| item.status == DevImportStatus::New)
            .count(),
        existing_count: items
            .iter()
            .filter(|item| item.status == DevImportStatus::Existing)
            .count(),
        conflict_count: items
            .iter()
            .filter(|item| item.status == DevImportStatus::Conflict)
            .count(),
        needs_input_count: items
            .iter()
            .filter(|item| item.status == DevImportStatus::NeedsInput)
            .count(),
        items,
        notes: if entries.is_empty() {
            vec!["本次扫描没有发现可导入的项目".into()]
        } else {
            Vec::new()
        },
    }
}

pub fn candidate_to_draft(
    entry: &ScannedProjectEntry,
    name_override: Option<&str>,
    default_task_key: &str,
) -> Result<DevProjectDraft, String> {
    if entry.project.tasks.is_empty() {
        return Err("扫描结果缺少可导入的启动任务".into());
    }
    let name = match name_override {
        Some(value) => value.trim().to_string(),
        None => entry.project.name.trim().to_string(),
    };
    if name.is_empty() {
        return Err("项目名称不能为空".into());
    }
    let default_task_key = default_task_key.trim();
    if default_task_key.is_empty() {
        return Err("请选择默认启动任务".into());
    }
    if !entry
        .project
        .tasks
        .iter()
        .any(|task| task.key == default_task_key)
    {
        return Err("默认启动任务不在扫描候选中".into());
    }
    let working_dir = target_working_dir(&entry.location, &entry.project.path);
    let mut tasks = Vec::new();
    let mut default_task_id = String::new();
    for candidate in &entry.project.tasks {
        let id = uuid::Uuid::new_v4().to_string();
        if candidate.key == default_task_key {
            default_task_id = id.clone();
        }
        let target = match &entry.location {
            DevLocation::Windows => DevTarget::Windows {
                working_dir: working_dir.clone(),
                shell: WindowsShell::Direct,
                program: candidate.program.trim().to_string(),
                args: candidate.args.clone(),
            },
            DevLocation::Wsl { distro } => DevTarget::Wsl {
                distro: distro.trim().to_string(),
                working_dir: working_dir.clone(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: candidate.program.trim().to_string(),
                args: candidate.args.clone(),
            },
        };
        tasks.push(DevTask {
            id,
            name: candidate.name.trim().to_string(),
            persistent: candidate.persistent,
            target,
            node_version: candidate.node_version.clone(),
            package_manager: candidate.package_manager,
        });
    }
    let draft = DevProjectDraft {
        name,
        description: entry.project.description.clone(),
        group: entry
            .project
            .workspace_name
            .clone()
            .unwrap_or_else(|| entry.project.group.clone()),
        icon: entry.project.icon.clone(),
        favorite: false,
        node_version: NodeVersionPolicy::Auto,
        default_task_id,
        tasks,
    };
    validate_draft_fields(&draft)?;
    Ok(draft)
}

pub fn apply_scan_imports(
    config: &DevConfig,
    candidates: &HashMap<String, ScannedProjectEntry>,
    selections: &[DevImportSelection],
) -> Result<(DevConfig, DevImportReport), String> {
    if selections.is_empty() {
        return Err("没有选择要导入的项目".into());
    }
    if selections.len() > 200 {
        return Err("一次最多导入 200 个项目".into());
    }
    let mut next = config.clone();
    let mut report = DevImportReport::default();
    let mut seen_keys = HashSet::new();
    for selection in selections {
        if !seen_keys.insert(selection.key.clone()) {
            return Err("导入选择中包含重复项目".into());
        }
        let entry = candidates
            .get(&selection.key)
            .ok_or_else(|| "扫描结果已过期，请重新扫描后再导入".to_string())?;
        let existing = find_existing_project(&next, &entry.location, &entry.project.path);
        if let Some(existing) = existing {
            let existing_id = existing.id.clone();
            let existing_name = existing.name.clone();
            let existing_favorite = existing.favorite;
            if candidate_matches_existing(entry, existing) {
                report.skipped.push(existing_name);
                continue;
            }
            if !selection.overwrite_existing {
                return Err(format!(
                    "项目「{existing_name}」与已有配置冲突，需要确认后才能更新"
                ));
            }
            if selection.expected_existing_id.as_deref() != Some(existing_id.as_str()) {
                return Err(format!(
                    "已有项目「{existing_name}」在预览后发生变化，请重新扫描并确认"
                ));
            }
            let mut draft = candidate_to_draft(
                entry,
                selection.name.as_deref(),
                &selection.default_task_key,
            )?;
            draft.favorite = existing_favorite;
            let (updated_config, project) = apply_update(&next, &existing_id, draft)?;
            next = updated_config;
            report.updated.push(project.name);
            continue;
        }
        let draft = candidate_to_draft(
            entry,
            selection.name.as_deref(),
            &selection.default_task_key,
        )?;
        let conflicting_name = next
            .projects
            .iter()
            .find(|project| project.name.trim().to_lowercase() == draft.name.trim().to_lowercase());
        if let Some(project) = conflicting_name {
            return Err(format!(
                "项目名称「{}」已被其他目录的项目使用，请修改名称后再导入",
                project.name
            ));
        }
        let (created_config, project) = apply_create(&next, draft)?;
        next = created_config;
        report.imported.push(project.name);
    }
    Ok((next, report))
}

pub trait DevScanBackend: Send + Sync {
    fn scan_root(
        &self,
        root: &DevScanRoot,
        options: &ScanOptions,
        previous: Option<&ScanRootResult>,
        cancel: &AtomicBool,
    ) -> Result<ScanRootResult, String>;
    fn probe_environment(&self, location: &DevLocation) -> Result<EnvironmentReport, String>;
    fn list_locations(&self) -> Vec<DevLocation> {
        vec![DevLocation::Windows]
    }
}

pub struct PlatformScanBackend;

impl DevScanBackend for PlatformScanBackend {
    fn scan_root(
        &self,
        root: &DevScanRoot,
        options: &ScanOptions,
        previous: Option<&ScanRootResult>,
        cancel: &AtomicBool,
    ) -> Result<ScanRootResult, String> {
        if cancel.load(Ordering::Acquire) {
            return Err("扫描已取消".into());
        }
        match &root.location {
            DevLocation::Windows => {
                let mut scan_options = options.clone();
                scan_options.windows_paths = cfg!(windows);
                scan_options.max_depth = root.max_depth;
                let cancelled = || cancel.load(Ordering::Acquire);
                let result = scan_root_cached(
                    &LocalScanFs,
                    &root.path,
                    &scan_options,
                    &cancelled,
                    previous,
                )?;
                if cancel.load(Ordering::Acquire) {
                    Err("扫描已取消".into())
                } else {
                    Ok(result)
                }
            }
            DevLocation::Wsl { distro } => {
                #[cfg(windows)]
                {
                    let previous_json = previous
                        .map(serde_json::to_vec)
                        .transpose()
                        .map_err(|error| format!("编码扫描缓存失败：{error}"))?;
                    let output = crate::dev_daemon::run_helper_scan_root(
                        distro,
                        &root.path,
                        root.max_depth,
                        options.max_entries,
                        options.max_candidates,
                        previous_json.as_deref(),
                    )?;
                    if cancel.load(Ordering::Acquire) {
                        return Err("扫描已取消".into());
                    }
                    serde_json::from_str(&output)
                        .map_err(|error| format!("解析 WSL 扫描结果失败：{error}"))
                }
                #[cfg(not(windows))]
                {
                    let _ = (distro, options, previous);
                    Err("当前平台未接入 WSL 目录扫描；请在 Windows 版本中使用".into())
                }
            }
        }
    }

    fn probe_environment(&self, location: &DevLocation) -> Result<EnvironmentReport, String> {
        match location {
            DevLocation::Windows => {
                let mut report = detect_local_environment(now_unix_ms());
                report.label = location.label();
                Ok(report)
            }
            DevLocation::Wsl { distro } => {
                #[cfg(windows)]
                {
                    let output = crate::dev_daemon::run_helper_scan_env(distro)?;
                    let mut report: EnvironmentReport = serde_json::from_str(&output)
                        .map_err(|error| format!("解析 WSL 环境探测结果失败：{error}"))?;
                    report.label = location.label();
                    Ok(report)
                }
                #[cfg(not(windows))]
                {
                    let _ = distro;
                    Err("当前平台未接入 WSL 环境探测；请在 Windows 版本中使用".into())
                }
            }
        }
    }

    fn list_locations(&self) -> Vec<DevLocation> {
        #[allow(unused_mut)]
        let mut locations = vec![DevLocation::Windows];
        #[cfg(windows)]
        {
            if let Ok(distroes) = crate::dev_daemon::list_wsl_distros() {
                for distro in distroes {
                    locations.push(DevLocation::Wsl { distro });
                }
            }
        }
        locations
    }
}

pub fn scan_options_for_root(root: &DevScanRoot) -> ScanOptions {
    ScanOptions {
        max_depth: root.max_depth,
        max_entries: DEFAULT_MAX_ENTRIES,
        max_candidates: DEFAULT_MAX_CANDIDATES,
        windows_paths: matches!(root.location, DevLocation::Windows) && cfg!(windows),
    }
}

pub fn normalize_root_draft(mut draft: DevScanRootDraft) -> DevScanRootDraft {
    draft.label = draft.label.trim().to_string();
    crate::dev::normalize_dev_location(&mut draft.location);
    draft.path = normalize_scan_root_path(&draft.location, &draft.path);
    draft
}

pub fn create_scan_root(
    config: &DevConfig,
    draft: DevScanRootDraft,
) -> Result<(DevConfig, DevScanRoot), String> {
    apply_create_scan_root(config, normalize_root_draft(draft))
}

pub fn update_scan_root(
    config: &DevConfig,
    id: &str,
    draft: DevScanRootDraft,
) -> Result<(DevConfig, DevScanRoot), String> {
    apply_update_scan_root(config, id, normalize_root_draft(draft))
}

pub fn set_scan_root_enabled(
    config: &DevConfig,
    id: &str,
    enabled: bool,
) -> Result<(DevConfig, DevScanRoot), String> {
    apply_set_scan_root_enabled(config, id, enabled)
}

pub fn delete_scan_root(config: &DevConfig, id: &str) -> Result<DevConfig, String> {
    apply_delete_scan_root(config, id)
}

pub fn environment_sort_key(location: &DevLocation) -> String {
    match location {
        DevLocation::Windows => "0-windows".into(),
        DevLocation::Wsl { distro } => format!("1-{}", distro.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{DevConfig, DevTarget, WindowsShell, WslShell};
    use std::collections::HashMap;

    fn candidate_task(
        key: &str,
        name: &str,
        program: &str,
        args: &[&str],
        persistent: bool,
    ) -> ScannedTask {
        ScannedTask {
            key: key.into(),
            name: name.into(),
            persistent,
            program: program.into(),
            args: args.iter().map(|arg| (*arg).to_string()).collect(),
            package_manager: crate::dev::PackageManagerPolicy::Auto,
            node_version: NodeVersionPolicy::Inherit,
            source: "package.json".into(),
            warnings: Vec::new(),
        }
    }

    fn entry(
        location: DevLocation,
        path: &str,
        name: &str,
        default_key: Option<&str>,
    ) -> ScannedProjectEntry {
        let tasks = vec![
            candidate_task("node:npm:script:dev", "dev", "npm", &["run", "dev"], true),
            candidate_task(
                "node:npm:script:build",
                "build",
                "npm",
                &["run", "build"],
                false,
            ),
        ];
        let project = ScannedProject {
            path: path.into(),
            name: name.into(),
            description: "扫描发现：Node.js".into(),
            group: String::new(),
            icon: None,
            technologies: vec!["Node.js".into()],
            node_version_spec: Some("20.11.0".into()),
            node_version_source: Some(".nvmrc".into()),
            package_manager_summary: Some("package-lock.json 锁文件".into()),
            tasks,
            default_task_key: default_key.map(str::to_string),
            warnings: Vec::new(),
            missing_fields: Vec::new(),
            workspace_root: None,
            workspace_name: None,
            workspace_members: Vec::new(),
            virtualenv: None,
            compose_files: Vec::new(),
            fingerprint: "fp".into(),
            marker_fingerprint: "marker".into(),
        };
        let key = scan_project_key(&location, path);
        ScannedProjectEntry {
            key,
            root_id: "root".into(),
            root_label: "测试根目录".into(),
            location,
            project,
        }
    }

    #[test]
    fn candidate_to_draft_maps_targets_and_rejects_unknown_default() {
        let windows = entry(
            DevLocation::Windows,
            "D:/Work/shop",
            "shop",
            Some("node:npm:script:dev"),
        );
        let draft = candidate_to_draft(&windows, None, "node:npm:script:dev").unwrap();
        assert_eq!(draft.name, "shop");
        assert_eq!(draft.tasks.len(), 2);
        assert_eq!(draft.node_version, NodeVersionPolicy::Auto);
        assert_eq!(draft.default_task_id, draft.tasks[0].id);
        assert_eq!(
            draft.tasks[0].target,
            DevTarget::Windows {
                working_dir: "D:\\Work\\shop".into(),
                shell: WindowsShell::Direct,
                program: "npm".into(),
                args: vec!["run".into(), "dev".into()],
            }
        );
        assert!(draft.tasks[0].persistent);
        assert!(!draft.tasks[1].persistent);

        let wsl = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/shop",
            "shop",
            None,
        );
        let draft = candidate_to_draft(&wsl, Some(" 商城前端 "), "node:npm:script:build").unwrap();
        assert_eq!(draft.name, "商城前端");
        assert_eq!(draft.default_task_id, draft.tasks[1].id);
        assert_eq!(
            draft.tasks[0].target,
            DevTarget::Wsl {
                distro: "Ubuntu".into(),
                working_dir: "/home/me/shop".into(),
                shell: WslShell::Bash,
                nvm_dir: None,
                program: "npm".into(),
                args: vec!["run".into(), "dev".into()],
            }
        );
        assert!(candidate_to_draft(&wsl, Some("   "), "node:npm:script:dev").is_err());
        assert!(candidate_to_draft(&wsl, None, "missing").is_err());
        assert!(candidate_to_draft(&wsl, None, " ").is_err());
    }

    #[test]
    fn import_preview_classifies_new_existing_conflict_and_name_conflicts() {
        let config = DevConfig::default();
        let new_entry = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/a",
            "项目 A",
            Some("node:npm:script:dev"),
        );
        let preview = build_import_preview(&config, &[new_entry.clone()]);
        assert_eq!(preview.items[0].status, DevImportStatus::New);
        assert!(preview.items[0].selected_by_default);
        assert_eq!(preview.new_count, 1);

        let ambiguous_entry = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/amb",
            "项目 Amb",
            None,
        );
        let preview = build_import_preview(&config, &[ambiguous_entry.clone()]);
        assert_eq!(preview.items[0].status, DevImportStatus::New);
        assert!(preview.items[0].needs_default);
        assert!(!preview.items[0].selected_by_default);

        let empty_entry = {
            let mut entry = entry(
                DevLocation::Wsl {
                    distro: "Ubuntu".into(),
                },
                "/home/me/empty",
                "空项目",
                None,
            );
            entry.project.tasks.clear();
            entry.project.missing_fields.push("启动任务".into());
            entry
        };
        let preview = build_import_preview(&config, &[empty_entry]);
        assert_eq!(preview.items[0].status, DevImportStatus::NeedsInput);
        assert!(preview.items[0]
            .notes
            .iter()
            .any(|note| note.contains("待补字段")));

        let (config, project) = crate::dev::apply_create(
            &config,
            candidate_to_draft(&new_entry, None, "node:npm:script:dev").unwrap(),
        )
        .unwrap();
        assert_eq!(project.name, "项目 A");
        let preview = build_import_preview(&config, &[new_entry.clone()]);
        assert_eq!(preview.items[0].status, DevImportStatus::Existing);
        assert_eq!(preview.existing_count, 1);
        assert_eq!(
            preview.items[0].existing_project_id.as_deref(),
            Some(project.id.as_str())
        );

        // Manual extra task is preserved and still counts as existing.
        let mut config_extra = config.clone();
        let mut extra_task = config_extra.projects[0].tasks[0].clone();
        extra_task.id = "manual-task".into();
        extra_task.name = "手动任务".into();
        extra_task.target = DevTarget::Wsl {
            distro: "Ubuntu".into(),
            working_dir: "/home/me/a".into(),
            shell: WslShell::Bash,
            nvm_dir: None,
            program: "echo".into(),
            args: vec!["hello".into()],
        };
        config_extra.projects[0].tasks.push(extra_task);
        let preview = build_import_preview(&config_extra, &[new_entry.clone()]);
        assert_eq!(preview.items[0].status, DevImportStatus::Existing);
        assert!(preview.items[0]
            .notes
            .iter()
            .any(|note| note.contains("额外自定义任务")));

        // Same directory but differing script command is a conflict; manual config is kept by default.
        let mut changed = new_entry.clone();
        changed.project.tasks[0].args = vec!["run".into(), "serve".into()];
        let preview = build_import_preview(&config, &[changed]);
        assert_eq!(preview.items[0].status, DevImportStatus::Conflict);
        assert_eq!(preview.conflict_count, 1);
        assert!(!preview.items[0].selected_by_default);

        // Same project name at a different directory is a name conflict.
        let other_path = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/other",
            "项目 a",
            Some("node:npm:script:dev"),
        );
        let preview = build_import_preview(&config, &[other_path]);
        assert_eq!(preview.items[0].status, DevImportStatus::Conflict);
        assert!(preview.items[0].name_conflict);
        assert!(preview.items[0]
            .notes
            .iter()
            .any(|note| note.contains("名称")));

        // Two new candidates with the same name need distinct names before batch import.
        let first = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/x",
            "同名",
            Some("node:npm:script:dev"),
        );
        let second = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/y",
            "同名",
            Some("node:npm:script:dev"),
        );
        let preview = build_import_preview(&DevConfig::default(), &[first, second]);
        assert!(preview.items.iter().all(|item| item.name_conflict));
        assert!(preview.items.iter().all(|item| !item.selected_by_default));
    }

    #[test]
    fn import_is_atomic_and_requires_explicit_confirmation_for_existing_changes() {
        let config = DevConfig::default();
        let entry_a = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/a",
            "项目 A",
            Some("node:npm:script:dev"),
        );
        let entry_b = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/b",
            "项目 B",
            Some("node:npm:script:dev"),
        );
        let mut candidates = HashMap::new();
        candidates.insert(entry_a.key.clone(), entry_a.clone());
        candidates.insert(entry_b.key.clone(), entry_b.clone());
        let (_, report) = apply_scan_imports(
            &config,
            &candidates,
            &[
                DevImportSelection {
                    key: entry_a.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
                DevImportSelection {
                    key: entry_b.key.clone(),
                    name: Some("改名项目 B".into()),
                    default_task_key: "node:npm:script:build".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(report.imported, vec!["项目 A", "改名项目 B"]);
        let saved = config;
        assert!(saved.projects.is_empty());
        // apply_scan_imports is pure: original stays unchanged until caller stores it.

        // Import both into a new config and re-import preview.
        let first_run = apply_scan_imports(
            &DevConfig::default(),
            &candidates,
            &[
                DevImportSelection {
                    key: entry_a.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
                DevImportSelection {
                    key: entry_b.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
            ],
        )
        .unwrap();
        let (config, _report) = first_run;
        let existing_id = config.projects[0].id.clone();
        let favorite_config = crate::dev::apply_favorite(&config, &existing_id, true)
            .unwrap()
            .0;
        let (_, report) = apply_scan_imports(
            &favorite_config,
            &candidates,
            &[
                DevImportSelection {
                    key: entry_a.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
                DevImportSelection {
                    key: entry_b.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(report.skipped.len(), 2);
        assert!(report.imported.is_empty() && report.updated.is_empty());

        // Changing candidate triggers conflict; without overwrite it fails.
        let mut changed_a = entry_a.clone();
        changed_a.project.tasks[0].args = vec!["run".into(), "serve".into()];
        let mut changed_candidates = candidates.clone();
        changed_candidates.insert(changed_a.key.clone(), changed_a.clone());
        let err = apply_scan_imports(
            &config,
            &changed_candidates,
            &[DevImportSelection {
                key: entry_a.key.clone(),
                name: None,
                default_task_key: "node:npm:script:dev".into(),
                overwrite_existing: false,
                expected_existing_id: Some(existing_id.clone()),
            }],
        )
        .unwrap_err();
        assert!(err.contains("冲突"));

        // Wrong stale expected id is refused.
        let err = apply_scan_imports(
            &favorite_config,
            &changed_candidates,
            &[DevImportSelection {
                key: entry_a.key.clone(),
                name: Some("项目 A 更新".into()),
                default_task_key: "node:npm:script:dev".into(),
                overwrite_existing: true,
                expected_existing_id: Some("stale-id".into()),
            }],
        )
        .unwrap_err();
        assert!(err.contains("发生变化"));

        // Confirmed overwrite updates tasks while preserving favorite.
        let (updated_config, report) = apply_scan_imports(
            &favorite_config,
            &changed_candidates,
            &[DevImportSelection {
                key: entry_a.key.clone(),
                name: Some("项目 A 更新".into()),
                default_task_key: "node:npm:script:dev".into(),
                overwrite_existing: true,
                expected_existing_id: Some(existing_id.clone()),
            }],
        )
        .unwrap();
        assert_eq!(report.updated, vec!["项目 A 更新"]);
        let project = updated_config
            .projects
            .iter()
            .find(|project| project.id == existing_id)
            .unwrap();
        assert_eq!(project.name, "项目 A 更新");
        assert!(project.favorite);
        assert_eq!(project.tasks[0].target.args(), ["run", "serve"]);

        // A later invalid selection aborts the whole batch without returning a partial config.
        let mut duplicate_names = candidates.clone();
        let first_same_name = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/c",
            "项目 A",
            Some("node:npm:script:dev"),
        );
        let second_same_name = entry(
            DevLocation::Wsl {
                distro: "Ubuntu".into(),
            },
            "/home/me/c2",
            "项目 A",
            Some("node:npm:script:dev"),
        );
        duplicate_names.insert(first_same_name.key.clone(), first_same_name.clone());
        duplicate_names.insert(second_same_name.key.clone(), second_same_name.clone());
        let err = apply_scan_imports(
            &updated_config,
            &duplicate_names,
            &[
                DevImportSelection {
                    key: first_same_name.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
                DevImportSelection {
                    key: second_same_name.key.clone(),
                    name: None,
                    default_task_key: "node:npm:script:dev".into(),
                    overwrite_existing: false,
                    expected_existing_id: None,
                },
            ],
        )
        .unwrap_err();
        assert!(err.contains("名称"));

        // Unknown candidate keys are refused.
        assert!(apply_scan_imports(
            &updated_config,
            &candidates,
            &[DevImportSelection {
                key: "missing".into(),
                name: None,
                default_task_key: "node:npm:script:dev".into(),
                overwrite_existing: false,
                expected_existing_id: None,
            }]
        )
        .is_err());
    }
}
