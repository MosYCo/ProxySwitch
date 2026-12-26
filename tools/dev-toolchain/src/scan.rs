use crate::{NodeVersionPolicy, PackageManager, PackageManagerPolicy};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

pub const MAX_SCAN_DEPTH: u8 = 8;
pub const DEFAULT_MAX_ENTRIES: usize = 20_000;
pub const DEFAULT_MAX_CANDIDATES: usize = 200;
const MAX_WARNINGS: usize = 50;
const MAX_SCRIPTS: usize = 32;
const MAX_GO_CMD_TASKS: usize = 8;
const MAX_COMPOSE_FILES: usize = 200;

const MAX_PACKAGE_JSON_BYTES: u64 = 256 * 1024;
const MAX_VERSION_FILE_BYTES: u64 = 4 * 1024;
const MAX_MANIFEST_BYTES: u64 = 128 * 1024;

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "dist",
    ".next",
    ".nuxt",
    ".output",
    ".turbo",
    ".cache",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".tox",
    "coverage",
];
const VENV_DIRS: &[&str] = &[".venv", "venv"];
const COMPOSE_FILES: &[&str] = &[
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];

const TRACKED_FILES: &[&str] = &[
    "package.json",
    ".nvmrc",
    ".node-version",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "pnpm-workspace.yaml",
    "go.mod",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "manage.py",
    "main.go",
    "main.py",
    "app.py",
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
    "Makefile",
    "pom.xml",
    "build.gradle",
];

const PROJECT_MARKERS: &[&str] = &[
    "package.json",
    "go.mod",
    "Cargo.toml",
    "pyproject.toml",
    "requirements.txt",
    "manage.py",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanOptions {
    pub max_depth: u8,
    pub max_entries: usize,
    pub max_candidates: usize,
    pub windows_paths: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_entries: DEFAULT_MAX_ENTRIES,
            max_candidates: DEFAULT_MAX_CANDIDATES,
            windows_paths: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScannedTask {
    pub key: String,
    pub name: String,
    pub persistent: bool,
    pub program: String,
    pub args: Vec<String>,
    pub package_manager: PackageManagerPolicy,
    pub node_version: NodeVersionPolicy,
    pub source: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScannedProject {
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub technologies: Vec<String>,
    #[serde(default)]
    pub node_version_spec: Option<String>,
    #[serde(default)]
    pub node_version_source: Option<String>,
    #[serde(default)]
    pub package_manager_summary: Option<String>,
    #[serde(default)]
    pub tasks: Vec<ScannedTask>,
    #[serde(default)]
    pub default_task_key: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub missing_fields: Vec<String>,
    #[serde(default)]
    pub workspace_root: Option<String>,
    #[serde(default)]
    pub workspace_name: Option<String>,
    #[serde(default)]
    pub workspace_members: Vec<String>,
    #[serde(default)]
    pub virtualenv: Option<String>,
    #[serde(default)]
    pub compose_files: Vec<String>,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub marker_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScannedComposeFile {
    pub directory: String,
    pub file: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScanRootResult {
    pub root: String,
    #[serde(default)]
    pub windows_paths: bool,
    #[serde(default)]
    pub max_depth: u8,
    pub projects: Vec<ScannedProject>,
    #[serde(default)]
    pub compose_files: Vec<ScannedComposeFile>,
    pub scanned_dirs: usize,
    pub scanned_entries: usize,
    pub truncated: bool,
    #[serde(default)]
    pub reused_candidates: usize,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFsMetadata {
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub modified_unix_ms: Option<i128>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanFsEntry {
    pub name: String,
    pub metadata: ScanFsMetadata,
}

pub trait ScanFs {
    fn metadata(&self, path: &str) -> Result<ScanFsMetadata, String>;
    fn read_dir(&self, path: &str) -> Result<Vec<ScanFsEntry>, String>;
    fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, String>;
}

pub struct LocalScanFs;

fn local_metadata(meta: &fs::Metadata) -> ScanFsMetadata {
    let ft = meta.file_type();
    let modified_unix_ms = meta
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis() as i128);
    ScanFsMetadata {
        is_dir: ft.is_dir(),
        is_file: ft.is_file(),
        is_symlink: ft.is_symlink(),
        size: meta.len(),
        modified_unix_ms,
    }
}

impl ScanFs for LocalScanFs {
    fn metadata(&self, path: &str) -> Result<ScanFsMetadata, String> {
        let meta = fs::symlink_metadata(Path::new(path))
            .map_err(|error| format!("无法读取元数据：{error}"))?;
        Ok(local_metadata(&meta))
    }

    fn read_dir(&self, path: &str) -> Result<Vec<ScanFsEntry>, String> {
        let mut entries = Vec::new();
        let iter = fs::read_dir(Path::new(path)).map_err(|error| error.to_string())?;
        for entry in iter.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(_) => continue,
            };
            entries.push(ScanFsEntry {
                name,
                metadata: local_metadata(&meta),
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, String> {
        let meta = fs::metadata(Path::new(path)).map_err(|error| error.to_string())?;
        if !meta.is_file() {
            return Err("不是普通文件".into());
        }
        if meta.len() > max_bytes {
            return Err(format!("文件超过 {max_bytes} 字节限制"));
        }
        let bytes = fs::read(Path::new(path)).map_err(|error| error.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| "不是有效的 UTF-8 文本".to_string())?;
        Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
    }
}

struct Fingerprint(u64);

impl Fingerprint {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }

    fn update(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= *byte as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }

    fn field(&mut self, value: &str) {
        self.update(&(value.len() as u64).to_le_bytes());
        self.update(value.as_bytes());
    }

    fn hex(self) -> String {
        format!("{:016x}", self.0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub root_path: String,
    pub patterns: Vec<String>,
    pub name: String,
    #[serde(default)]
    pub package_manager: Option<PackageManagerPolicy>,
}

struct ScanState<'a> {
    fs: &'a dyn ScanFs,
    options: &'a ScanOptions,
    cancel: &'a dyn Fn() -> bool,
    scanned_dirs: usize,
    scanned_entries: usize,
    truncated: bool,
    warnings: Vec<String>,
    candidates: Vec<ScannedProject>,
    compose_files: Vec<ScannedComposeFile>,
    previous: HashMap<String, ScannedProject>,
    reused_candidates: usize,
    workspaces: Vec<WorkspaceInfo>,
    visited_dirs: HashSet<String>,
    compose_seen: HashSet<String>,
    skipped_symlinks: usize,
}

impl<'a> ScanState<'a> {
    fn warn(&mut self, message: impl Into<String>) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(message.into());
        }
    }

    fn check_cancel(&self) -> Result<(), String> {
        if (self.cancel)() {
            Err("扫描已取消".into())
        } else {
            Ok(())
        }
    }

    fn has_capacity_for_candidate(&mut self) -> bool {
        if self.candidates.len() >= self.options.max_candidates {
            if !self.truncated {
                self.truncated = true;
                self.warn(format!(
                    "扫描候选项目数达到上限 {}，结果可能不完整",
                    self.options.max_candidates
                ));
            }
            false
        } else {
            true
        }
    }
}

pub fn scan_root(
    fs: &dyn ScanFs,
    root: &str,
    options: &ScanOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<ScanRootResult, String> {
    scan_root_cached(fs, root, options, cancel, None)
}

pub fn scan_root_cached(
    fs: &dyn ScanFs,
    root: &str,
    options: &ScanOptions,
    cancel: &dyn Fn() -> bool,
    previous: Option<&ScanRootResult>,
) -> Result<ScanRootResult, String> {
    if options.max_depth == 0 || options.max_depth > MAX_SCAN_DEPTH {
        return Err(format!(
            "扫描深度须在 1 到 {MAX_SCAN_DEPTH} 之间（当前 {}）",
            options.max_depth
        ));
    }
    if options.max_entries == 0 || options.max_candidates == 0 {
        return Err("扫描条目上限和候选上限必须大于 0".into());
    }
    let root = normalize_root(root, options.windows_paths);
    if root.is_empty() {
        return Err("扫描根目录不能为空".into());
    }
    let meta = fs
        .metadata(&root)
        .map_err(|error| format!("无法读取扫描根目录 {root}：{error}"))?;
    if meta.is_symlink || !meta.is_dir {
        return Err(format!("扫描根目录不存在、无法访问或不是目录：{root}"));
    }
    let previous_map = previous
        .filter(|prev| {
            prev.root == root
                && prev.windows_paths == options.windows_paths
                && prev.max_depth == options.max_depth
        })
        .map(|prev| {
            prev.projects
                .iter()
                .map(|project| (project.path.clone(), project.clone()))
                .collect::<HashMap<_, _>>()
        })
        .unwrap_or_default();
    let inherited_workspaces = previous
        .filter(|prev| {
            prev.root == root
                && prev.windows_paths == options.windows_paths
                && prev.max_depth == options.max_depth
        })
        .map(|prev| prev.workspaces.clone())
        .unwrap_or_default();
    let mut state = ScanState {
        fs,
        options,
        cancel,
        scanned_dirs: 0,
        scanned_entries: 0,
        truncated: false,
        warnings: Vec::new(),
        candidates: Vec::new(),
        compose_files: Vec::new(),
        previous: previous_map,
        reused_candidates: 0,
        workspaces: inherited_workspaces,
        visited_dirs: HashSet::new(),
        compose_seen: HashSet::new(),
        skipped_symlinks: 0,
    };
    state.visited_dirs.insert(root.clone());
    walk(&mut state, &root, 0)?;
    if state.skipped_symlinks > 0 {
        state.warn(format!(
            "已跳过 {} 个符号链接目录，避免循环扫描",
            state.skipped_symlinks
        ));
    }
    let mut projects = state.candidates;
    apply_workspaces(&mut projects, &state.workspaces);
    projects.sort_by(|a, b| {
        path_sort_key(a, options.windows_paths).cmp(&path_sort_key(b, options.windows_paths))
    });
    let mut compose_files = state.compose_files;
    compose_files.sort_by(|a, b| {
        path_sort_key_str(&a.path, options.windows_paths)
            .cmp(&path_sort_key_str(&b.path, options.windows_paths))
    });
    let mut workspaces = state.workspaces;
    workspaces.sort_by(|a, b| a.root_path.cmp(&b.root_path));
    workspaces.dedup_by(|a, b| a.root_path == b.root_path);
    Ok(ScanRootResult {
        root,
        windows_paths: options.windows_paths,
        max_depth: options.max_depth,
        projects,
        compose_files,
        scanned_dirs: state.scanned_dirs,
        scanned_entries: state.scanned_entries,
        truncated: state.truncated,
        reused_candidates: state.reused_candidates,
        warnings: state.warnings,
        workspaces,
    })
}

fn normalize_root(root: &str, windows_paths: bool) -> String {
    let mut value = root.trim().to_string();
    if value.is_empty() {
        return value;
    }
    if windows_paths {
        value = value.replace('\\', "/");
    }
    while value.len() > 1 && value.ends_with('/') {
        if windows_paths && value.len() == 3 && value.as_bytes()[1] == b':' {
            break;
        }
        value.pop();
    }
    value
}

fn path_sort_key(project: &ScannedProject, windows_paths: bool) -> String {
    path_sort_key_str(&project.path, windows_paths)
}

fn path_sort_key_str(path: &str, windows_paths: bool) -> String {
    if windows_paths {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

fn join_path(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn base_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

fn relative_to(path: &str, root: &str) -> Option<String> {
    if path == root {
        return Some(String::new());
    }
    let prefix = if root.ends_with('/') {
        root.to_string()
    } else {
        format!("{root}/")
    };
    path.strip_prefix(&prefix).map(str::to_string)
}

fn entry_named<'a>(entries: &'a [ScanFsEntry], name: &str) -> Option<&'a ScanFsEntry> {
    entries.iter().find(|entry| entry.name == name)
}

fn has_file_entry(entries: &[ScanFsEntry], name: &str) -> bool {
    entry_named(entries, name).is_some_and(|entry| !entry.metadata.is_dir)
}

fn has_file(entries: &[ScanFsEntry], name: &str) -> bool {
    entry_named(entries, name).is_some_and(|entry| entry.metadata.is_file)
}

fn has_dir(entries: &[ScanFsEntry], name: &str) -> bool {
    entry_named(entries, name).is_some_and(|entry| entry.metadata.is_dir)
}

fn marker_fingerprint(dir: &str, entries: &[ScanFsEntry], virtualenv: Option<&str>) -> String {
    let mut fp = Fingerprint::new();
    fp.field(dir);
    fp.field(virtualenv.unwrap_or(""));
    let mut parts: Vec<String> = entries
        .iter()
        .filter(|entry| TRACKED_FILES.contains(&entry.name.as_str()) || entry.name == "cmd")
        .map(|entry| {
            format!(
                "{}|{}|{}|{}|{:?}",
                entry.name,
                entry.metadata.is_dir,
                entry.metadata.is_file,
                entry.metadata.size,
                entry.metadata.modified_unix_ms
            )
        })
        .collect();
    parts.sort();
    for part in parts {
        fp.field(&part);
    }
    fp.hex()
}

fn walk(state: &mut ScanState<'_>, dir: &str, depth: u8) -> Result<(), String> {
    state.check_cancel()?;
    if state.truncated {
        return Ok(());
    }
    let entries = match state.fs.read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if depth == 0 => {
            return Err(format!("无法读取扫描根目录 {dir}：{error}"));
        }
        Err(error) => {
            state.warn(format!("无法读取目录 {dir}：{error}"));
            return Ok(());
        }
    };
    state.scanned_dirs += 1;
    let mut dir_entries = Vec::with_capacity(entries.len());
    for entry in entries {
        state.check_cancel()?;
        if state.scanned_entries >= state.options.max_entries {
            state.truncated = true;
            state.warn(format!(
                "扫描条目数达到上限 {}，结果可能不完整",
                state.options.max_entries
            ));
            break;
        }
        state.scanned_entries += 1;
        dir_entries.push(entry);
    }
    dir_entries.sort_by(|a, b| a.name.cmp(&b.name));

    for compose_name in COMPOSE_FILES {
        if has_file_entry(&dir_entries, compose_name)
            && state.compose_files.len() < MAX_COMPOSE_FILES
        {
            let path = join_path(dir, compose_name);
            if state.compose_seen.insert(path.clone()) {
                state.compose_files.push(ScannedComposeFile {
                    directory: dir.to_string(),
                    file: (*compose_name).to_string(),
                    path,
                });
            }
        }
    }

    let virtualenv = VENV_DIRS
        .iter()
        .find(|name| entry_named(&dir_entries, name).is_some())
        .map(|name| (*name).to_string());
    let has_project_marker = PROJECT_MARKERS
        .iter()
        .any(|name| has_file_entry(&dir_entries, name));
    if has_project_marker {
        let marker_fp = marker_fingerprint(dir, &dir_entries, virtualenv.as_deref());
        if let Some(previous) = state.previous.get(dir).cloned() {
            if previous.marker_fingerprint == marker_fp {
                state.reused_candidates += 1;
                if state.has_capacity_for_candidate() {
                    state.candidates.push(previous);
                }
                // Continue traversing subdirectories even if this directory was reused.
                state.check_cancel()?;
                state.skipped_symlinks += dir_entries
                    .iter()
                    .filter(|entry| entry.metadata.is_symlink && entry.metadata.is_dir)
                    .count();
                if depth < state.options.max_depth && !state.truncated {
                    for entry in &dir_entries {
                        if entry.metadata.is_symlink
                            || !entry.metadata.is_dir
                            || SKIP_DIRS.contains(&entry.name.as_str())
                        {
                            continue;
                        }
                        let child = join_path(dir, &entry.name);
                        if state.visited_dirs.insert(child.clone()) {
                            walk(state, &child, depth + 1)?;
                        }
                    }
                }
                return Ok(());
            }
        }
        let fs_ref = state.fs;
        let options = state.options;
        let inherited_pm = inherited_package_manager(&state.workspaces, dir);
        let analyzed = analyze_directory(
            fs_ref,
            dir,
            &dir_entries,
            options,
            marker_fp,
            virtualenv,
            inherited_pm,
        );
        for warning in analyzed.warnings {
            state.warn(format!("{dir}: {warning}"));
        }
        if let Some(workspace) = analyzed.workspace {
            if let Some(existing) = state
                .workspaces
                .iter_mut()
                .find(|item| item.root_path == workspace.root_path)
            {
                *existing = workspace;
            } else {
                state.workspaces.push(workspace);
            }
        }
        if let Some(project) = analyzed.project {
            if state.has_capacity_for_candidate() {
                state.candidates.push(project);
            }
        }
    }

    state.check_cancel()?;
    state.skipped_symlinks += dir_entries
        .iter()
        .filter(|entry| entry.metadata.is_symlink && entry.metadata.is_dir)
        .count();
    if depth < state.options.max_depth && !state.truncated {
        let children: Vec<String> = dir_entries
            .iter()
            .filter(|entry| {
                !entry.metadata.is_symlink
                    && entry.metadata.is_dir
                    && !SKIP_DIRS.contains(&entry.name.as_str())
            })
            .map(|entry| join_path(dir, &entry.name))
            .collect();
        for child in children {
            if state.visited_dirs.insert(child.clone()) {
                walk(state, &child, depth + 1)?;
            }
        }
    }
    Ok(())
}

struct AnalyzedDirectory {
    project: Option<ScannedProject>,
    workspace: Option<WorkspaceInfo>,
    warnings: Vec<String>,
}

fn read_tracked_file(
    fs: &dyn ScanFs,
    dir: &str,
    name: &str,
    max: u64,
    content_fp: &mut Fingerprint,
    warnings: &mut Vec<String>,
) -> Option<String> {
    let path = join_path(dir, name);
    match fs.read_text(&path, max) {
        Ok(text) => {
            content_fp.field(name);
            content_fp.field(&text);
            Some(text)
        }
        Err(error) => {
            warnings.push(format!("无法读取 {name}：{error}"));
            None
        }
    }
}

fn policy_to_manager(policy: PackageManagerPolicy) -> Option<PackageManager> {
    match policy {
        PackageManagerPolicy::Auto => None,
        PackageManagerPolicy::Npm => Some(PackageManager::Npm),
        PackageManagerPolicy::Pnpm => Some(PackageManager::Pnpm),
        PackageManagerPolicy::Yarn => Some(PackageManager::Yarn),
    }
}

fn inherited_package_manager(workspaces: &[WorkspaceInfo], dir: &str) -> Option<PackageManager> {
    let mut best: Option<&WorkspaceInfo> = None;
    for workspace in workspaces {
        let Some(relative) = relative_to(dir, &workspace.root_path) else {
            continue;
        };
        if relative.is_empty() || !workspace_matches(&workspace.patterns, &relative) {
            continue;
        }
        if best.is_none_or(|current| workspace.root_path.len() > current.root_path.len()) {
            best = Some(workspace);
        }
    }
    best.and_then(|workspace| workspace.package_manager)
        .and_then(policy_to_manager)
}

fn analyze_directory(
    fs: &dyn ScanFs,
    dir: &str,
    entries: &[ScanFsEntry],
    options: &ScanOptions,
    marker_fp: String,
    virtualenv: Option<String>,
    inherited_pm: Option<PackageManager>,
) -> AnalyzedDirectory {
    let mut warnings = Vec::new();
    let mut missing_fields = Vec::new();
    let mut technologies: Vec<String> = Vec::new();
    let mut tasks: Vec<ScannedTask> = Vec::new();
    let mut content_fp = Fingerprint::new();
    content_fp.field(&marker_fp);
    let mut name_hint: Option<String> = None;
    let mut node_version_spec: Option<String> = None;
    let mut node_version_source: Option<String> = None;
    let mut package_manager_summary: Option<String> = None;
    let mut workspace_patterns = Vec::new();
    let mut workspace_name: Option<String> = None;
    let mut workspace_package_manager: Option<PackageManagerPolicy> = None;
    let mut workspace_container = false;
    let compose_files: Vec<String> = COMPOSE_FILES
        .iter()
        .filter(|name| has_file_entry(entries, name))
        .map(|name| (*name).to_string())
        .collect();

    if has_file(entries, "package.json") {
        push_unique(&mut technologies, "Node.js");
        let text = read_tracked_file(
            fs,
            dir,
            "package.json",
            MAX_PACKAGE_JSON_BYTES,
            &mut content_fp,
            &mut warnings,
        );
        match text
            .as_deref()
            .map(serde_json::from_str::<serde_json::Value>)
        {
            Some(Ok(value)) if value.is_object() => {
                let pkg = NodePackage::parse(&value, dir, &mut warnings, &mut technologies);
                if name_hint.is_none() {
                    name_hint = pkg.name.clone();
                }
                workspace_patterns = pkg.workspaces.clone();
                workspace_name = pkg.name.clone();
                if !workspace_patterns.is_empty() {
                    workspace_container = true;
                }
                if pkg.scripts.is_empty() {
                    if value.get("scripts").is_some() {
                        warnings.push("package.json 的 scripts 为空或不包含字符串命令".into());
                    }
                    push_missing(
                        &mut missing_fields,
                        "启动任务（package.json 未配置 scripts）",
                    );
                }
                let (version_spec, version_source) = node_version_recommendation(
                    dir,
                    entries,
                    fs,
                    &pkg.engines_node,
                    &mut content_fp,
                    &mut warnings,
                );
                node_version_spec = version_spec;
                node_version_source = version_source;
                let has_own_pm = pkg.package_manager.is_some() || has_any_lockfile(entries);
                let (mut choices, mut summary) =
                    package_manager_choices(entries, pkg.package_manager.as_deref(), &mut warnings);
                if !has_own_pm && choices.len() == 1 && choices[0] == PackageManager::Npm {
                    if let Some(inherited) = inherited_pm {
                        choices = vec![inherited];
                        summary = format!("继承工作区根目录包管理器：{}", inherited.name());
                        warnings.retain(|warning| !warning.contains("未发现包管理器锁文件"));
                    }
                }
                package_manager_summary = Some(summary);
                if !workspace_patterns.is_empty() && has_own_pm && choices.len() == 1 {
                    workspace_package_manager = Some(package_manager_policy(choices[0]));
                }
                if !pkg.scripts.is_empty() {
                    append_node_tasks(&mut tasks, &pkg.scripts, &choices, &mut warnings);
                }
            }
            Some(Ok(_)) => {
                warnings.push("package.json 顶层不是 JSON 对象".into());
                push_missing(&mut missing_fields, "启动任务（package.json 格式异常）");
            }
            Some(Err(error)) => {
                warnings.push(format!("无法解析 package.json：{error}"));
                push_missing(&mut missing_fields, "启动任务（package.json 无法解析）");
            }
            None => {
                push_missing(&mut missing_fields, "启动任务（package.json 无法读取）");
            }
        }
    }

    if has_file(entries, "pnpm-workspace.yaml") {
        if let Some(text) = read_tracked_file(
            fs,
            dir,
            "pnpm-workspace.yaml",
            MAX_MANIFEST_BYTES,
            &mut content_fp,
            &mut warnings,
        ) {
            let extra = parse_pnpm_workspaces(&text);
            if !extra.is_empty() {
                workspace_patterns.extend(extra);
                workspace_container = true;
            }
        }
    }

    if has_file(entries, "go.mod") {
        push_unique(&mut technologies, "Go");
        let text = read_tracked_file(
            fs,
            dir,
            "go.mod",
            MAX_MANIFEST_BYTES,
            &mut content_fp,
            &mut warnings,
        );
        let module_name = text.as_deref().and_then(parse_go_module);
        if name_hint.is_none() {
            name_hint = module_name
                .as_deref()
                .and_then(|value| value.rsplit('/').next())
                .map(str::to_string);
        }
        let mut go_tasks = 0usize;
        if has_file(entries, "main.go") {
            tasks.push(ScannedTask {
                key: "go:main".into(),
                name: "go run .".into(),
                persistent: true,
                program: "go".into(),
                args: vec!["run".into(), ".".into()],
                package_manager: PackageManagerPolicy::Auto,
                node_version: NodeVersionPolicy::Inherit,
                source: "main.go + go.mod".into(),
                warnings: Vec::new(),
            });
            go_tasks += 1;
        }
        if has_dir(entries, "cmd") {
            let cmd_dir = join_path(dir, "cmd");
            match fs.read_dir(&cmd_dir) {
                Ok(cmd_entries) => {
                    let mut added = 0usize;
                    for entry in cmd_entries {
                        if added >= MAX_GO_CMD_TASKS {
                            warnings.push(format!(
                                "cmd 下的 Go 入口超过 {MAX_GO_CMD_TASKS} 个，仅列出前 {MAX_GO_CMD_TASKS} 个"
                            ));
                            break;
                        }
                        if entry.metadata.is_symlink || !entry.metadata.is_dir {
                            continue;
                        }
                        let main_path = join_path(&join_path(&cmd_dir, &entry.name), "main.go");
                        if fs
                            .metadata(&main_path)
                            .map(|meta| meta.is_file)
                            .unwrap_or(false)
                        {
                            let arg = format!("./cmd/{}", entry.name);
                            tasks.push(ScannedTask {
                                key: format!("go:cmd:{}", entry.name),
                                name: format!("go run {arg}"),
                                persistent: true,
                                program: "go".into(),
                                args: vec!["run".into(), arg],
                                package_manager: PackageManagerPolicy::Auto,
                                node_version: NodeVersionPolicy::Inherit,
                                source: format!("cmd/{}/main.go + go.mod", entry.name),
                                warnings: Vec::new(),
                            });
                            added += 1;
                            go_tasks += 1;
                        }
                    }
                }
                Err(error) => {
                    warnings.push(format!("无法读取 cmd 目录：{error}"));
                }
            }
        }
        if go_tasks == 0 {
            push_missing(
                &mut missing_fields,
                "启动任务（未找到 main.go 或 cmd/*/main.go）",
            );
        }
    }

    if has_file(entries, "Cargo.toml") {
        push_unique(&mut technologies, "Rust");
        let text = read_tracked_file(
            fs,
            dir,
            "Cargo.toml",
            MAX_MANIFEST_BYTES,
            &mut content_fp,
            &mut warnings,
        );
        let manifest = text.as_deref().unwrap_or("");
        let package_name = parse_toml_package_name(manifest);
        if name_hint.is_none() {
            name_hint = package_name.clone();
        }
        let has_package = manifest_has_section(manifest, "package");
        let bin_count = manifest
            .lines()
            .filter(|line| line.trim() == "[[bin]]")
            .count();
        let has_workspace = manifest_has_section(manifest, "workspace");
        if has_package || bin_count > 0 {
            tasks.push(ScannedTask {
                key: "rust:run".into(),
                name: "cargo run".into(),
                persistent: true,
                program: "cargo".into(),
                args: vec!["run".into()],
                package_manager: PackageManagerPolicy::Auto,
                node_version: NodeVersionPolicy::Inherit,
                source: "Cargo.toml".into(),
                warnings: if bin_count > 1 && !manifest.contains("default-run") {
                    vec!["Cargo.toml 声明了多个二进制目标，cargo run 可能需要 --bin 参数".into()]
                } else {
                    Vec::new()
                },
            });
        } else if has_workspace {
            push_missing(
                &mut missing_fields,
                "启动任务（Cargo 工作区需指定 -p 或 --bin）",
            );
        } else {
            push_missing(&mut missing_fields, "启动任务（Cargo.toml 缺少 [package]）");
        }
    }

    if has_file(entries, "pyproject.toml")
        || has_file(entries, "requirements.txt")
        || has_file(entries, "manage.py")
    {
        push_unique(&mut technologies, "Python");
        if has_file(entries, "pyproject.toml") {
            if let Some(text) = read_tracked_file(
                fs,
                dir,
                "pyproject.toml",
                MAX_MANIFEST_BYTES,
                &mut content_fp,
                &mut warnings,
            ) {
                if name_hint.is_none() {
                    name_hint = parse_toml_package_name(&text);
                }
            }
        }
        let python_program = match virtualenv.as_deref() {
            Some(venv) if options.windows_paths => format!("{venv}\\Scripts\\python.exe"),
            Some(venv) => format!("{venv}/bin/python"),
            None if options.windows_paths => "python".into(),
            None => "python3".into(),
        };
        let mut python_tasks = 0usize;
        if has_file(entries, "manage.py") {
            tasks.push(ScannedTask {
                key: "python:manage".into(),
                name: "Django runserver".into(),
                persistent: true,
                program: python_program.clone(),
                args: vec!["manage.py".into(), "runserver".into()],
                package_manager: PackageManagerPolicy::Auto,
                node_version: NodeVersionPolicy::Inherit,
                source: "manage.py".into(),
                warnings: Vec::new(),
            });
            python_tasks += 1;
        } else if has_file(entries, "main.py") {
            tasks.push(ScannedTask {
                key: "python:main".into(),
                name: "python main.py".into(),
                persistent: true,
                program: python_program.clone(),
                args: vec!["main.py".into()],
                package_manager: PackageManagerPolicy::Auto,
                node_version: NodeVersionPolicy::Inherit,
                source: "main.py".into(),
                warnings: vec!["根据 main.py 推断启动命令，请核对参数".into()],
            });
            python_tasks += 1;
        } else if has_file(entries, "app.py") {
            tasks.push(ScannedTask {
                key: "python:app".into(),
                name: "python app.py".into(),
                persistent: true,
                program: python_program.clone(),
                args: vec!["app.py".into()],
                package_manager: PackageManagerPolicy::Auto,
                node_version: NodeVersionPolicy::Inherit,
                source: "app.py".into(),
                warnings: vec!["根据 app.py 推断启动命令，请核对参数".into()],
            });
            python_tasks += 1;
        }
        if python_tasks == 0 {
            push_missing(
                &mut missing_fields,
                "启动任务（未检测到 manage.py、main.py 或 app.py）",
            );
        } else if virtualenv.is_none() {
            warnings.push(
                "未发现 .venv/venv，Python 任务将使用环境中的默认解释器，请核对版本与依赖".into(),
            );
        }
    }

    if has_file(entries, "pom.xml") {
        push_unique(&mut technologies, "Java");
        push_missing(
            &mut missing_fields,
            "启动任务（Java 项目请手动填写启动命令）",
        );
    } else if has_file(entries, "build.gradle") {
        push_unique(&mut technologies, "Java");
        push_missing(
            &mut missing_fields,
            "启动任务（Java 项目请手动填写启动命令）",
        );
    }

    let mut seen_names = HashSet::new();
    for task in &mut tasks {
        let mut name = if task.name.trim().is_empty() {
            task.key.clone()
        } else {
            task.name.trim().to_string()
        };
        let max_chars = 80usize;
        if name.chars().count() > max_chars {
            name = name.chars().take(max_chars).collect();
        }
        if seen_names.contains(&name.to_lowercase()) {
            let mut suffix = 2usize;
            loop {
                let candidate = format!("{name} ({suffix})");
                if !seen_names.contains(&candidate.to_lowercase()) {
                    name = candidate;
                    break;
                }
                suffix += 1;
            }
        }
        seen_names.insert(name.to_lowercase());
        task.name = name;
    }

    if tasks.is_empty() {
        push_missing(&mut missing_fields, "启动任务");
    }
    let default_task_key = if tasks.is_empty() {
        None
    } else {
        let launch: Vec<&ScannedTask> = tasks.iter().filter(|task| task.persistent).collect();
        if launch.len() == 1 && missing_fields.is_empty() {
            Some(launch[0].key.clone())
        } else if launch.len() > 1 {
            let names = launch
                .iter()
                .take(4)
                .map(|task| task.name.as_str())
                .collect::<Vec<_>>()
                .join("、");
            warnings.push(format!(
                "检测到多个常驻启动入口（{names}），不会自动猜测默认任务，请在导入时选择"
            ));
            None
        } else if launch.is_empty() && missing_fields.is_empty() {
            warnings.push("未检测到常用常驻启动脚本，请在导入时手动选择默认任务".into());
            None
        } else {
            None
        }
    };

    let techs = technologies.clone();
    let fallback_name = base_name(dir);
    let raw_name = name_hint
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(fallback_name);
    let name = sanitize_name(&raw_name);
    let description = if techs.is_empty() {
        "扫描发现的项目".to_string()
    } else {
        format!("扫描发现：{}", techs.join(" / "))
    };
    let project = if workspace_container
        && tasks.is_empty()
        && technologies.len() == 1
        && technologies[0] == "Node.js"
        && workspace_patterns.len() > 0
        && missing_fields.len() == 1
        && missing_fields[0].contains("未配置 scripts")
    {
        // A pure workspace container (package.json with workspaces but no scripts)
        // is represented by its member projects rather than a non-runnable root project.
        None
    } else {
        let mut project_warnings = warnings.clone();
        let mut fp = content_fp;
        fp.field("tasks");
        for task in &tasks {
            fp.field(&task.key);
            fp.field(&task.name);
            fp.field(&format!("{}:{}", task.persistent, task.program));
            for arg in &task.args {
                fp.field(arg);
            }
        }
        fp.field(&format!("{:?}", default_task_key));
        fp.field(&format!("{:?}", missing_fields));
        let fingerprint = fp.hex();
        Some(ScannedProject {
            path: dir.to_string(),
            name,
            description,
            group: String::new(),
            icon: None,
            technologies: techs,
            node_version_spec,
            node_version_source,
            package_manager_summary,
            tasks,
            default_task_key,
            warnings: std::mem::take(&mut project_warnings),
            missing_fields,
            workspace_root: None,
            workspace_name: None,
            workspace_members: Vec::new(),
            virtualenv: virtualenv.clone(),
            compose_files,
            fingerprint,
            marker_fingerprint: marker_fp,
        })
    };
    let workspace = if !workspace_patterns.is_empty() {
        normalize_patterns(&mut workspace_patterns);
        if !workspace_patterns.is_empty() {
            Some(WorkspaceInfo {
                root_path: dir.to_string(),
                patterns: workspace_patterns,
                name: workspace_name
                    .clone()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| base_name(dir)),
                package_manager: workspace_package_manager,
            })
        } else {
            None
        }
    } else {
        None
    };
    let orphan_warnings = if project.is_none() && workspace.is_none() {
        warnings
    } else {
        Vec::new()
    };
    AnalyzedDirectory {
        project,
        workspace,
        warnings: orphan_warnings,
    }
}

struct NodePackage {
    name: Option<String>,
    scripts: BTreeMap<String, String>,
    package_manager: Option<String>,
    engines_node: Option<String>,
    workspaces: Vec<String>,
}

impl NodePackage {
    fn parse(
        value: &serde_json::Value,
        _dir: &str,
        warnings: &mut Vec<String>,
        technologies: &mut Vec<String>,
    ) -> Self {
        let name = value
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let mut scripts = BTreeMap::new();
        if let Some(script_value) = value.get("scripts") {
            match script_value.as_object() {
                Some(object) => {
                    for (script_name, script_body) in object {
                        if let Some(body) = script_body.as_str() {
                            if scripts.len() < MAX_SCRIPTS {
                                scripts.insert(script_name.clone(), body.to_string());
                            }
                        } else {
                            warnings.push(format!("scripts.{script_name} 不是字符串，已忽略"));
                        }
                    }
                    if object.len() > MAX_SCRIPTS {
                        warnings.push(format!(
                            "package.json 脚本超过 {MAX_SCRIPTS} 个，仅列出前 {MAX_SCRIPTS} 个"
                        ));
                    }
                }
                None if !script_value.is_null() => {
                    warnings.push("package.json 的 scripts 不是对象".into());
                }
                None => {}
            }
        }
        let package_manager = value
            .get("packageManager")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let engines_node = value
            .pointer("/engines/node")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let mut dependency_keys = HashSet::new();
        for field in ["dependencies", "devDependencies", "peerDependencies"] {
            if let Some(object) = value.get(field).and_then(serde_json::Value::as_object) {
                for key in object.keys() {
                    dependency_keys.insert(key.to_ascii_lowercase());
                }
            }
        }
        let framework_map: &[(&str, &str)] = &[
            ("vue", "Vue"),
            ("nuxt", "Nuxt"),
            ("react", "React"),
            ("next", "Next.js"),
            ("vite", "Vite"),
            ("svelte", "Svelte"),
            ("@angular/core", "Angular"),
            ("astro", "Astro"),
            ("electron", "Electron"),
        ];
        for (dependency, label) in framework_map {
            if dependency_keys.contains(*dependency) {
                push_unique(technologies, label);
            }
        }
        let workspaces = parse_package_workspaces(value);
        Self {
            name,
            scripts,
            package_manager,
            engines_node,
            workspaces,
        }
    }
}

fn parse_package_workspaces(value: &serde_json::Value) -> Vec<String> {
    let raw = match value.get("workspaces") {
        Some(serde_json::Value::Array(items)) => Some(items),
        Some(serde_json::Value::Object(object)) => {
            object.get("packages").and_then(serde_json::Value::as_array)
        }
        _ => None,
    };
    raw.map(|items| {
        items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    })
    .unwrap_or_default()
}

fn parse_pnpm_workspaces(text: &str) -> Vec<String> {
    let mut patterns = Vec::new();
    let mut in_packages = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with([' ', '\t']) {
            in_packages = trimmed.starts_with("packages:");
            if in_packages {
                if let Some(rest) = trimmed.strip_prefix("packages:") {
                    let rest = rest.trim();
                    if rest.starts_with('[') && rest.ends_with(']') {
                        let inner = &rest[1..rest.len() - 1];
                        for item in inner.split(',') {
                            let item = item.trim().trim_matches(['\'', '"']);
                            if !item.is_empty() {
                                patterns.push(item.to_string());
                            }
                        }
                        in_packages = false;
                    }
                }
            }
            continue;
        }
        if in_packages {
            if let Some(rest) = trimmed.strip_prefix('-') {
                let value = rest.trim().trim_matches(['\'', '"']);
                if !value.is_empty() {
                    patterns.push(value.to_string());
                }
            }
        }
    }
    patterns
}

fn normalize_patterns(patterns: &mut Vec<String>) {
    let old = std::mem::take(patterns);
    let mut seen = HashSet::new();
    for pattern in old {
        let mut value = pattern.trim().replace('\\', "/");
        while value.starts_with("./") {
            value = value[2..].to_string();
        }
        while value.ends_with('/') {
            value.pop();
        }
        let normalized = if let Some(rest) = value.strip_prefix('!') {
            let rest = rest.trim_start_matches("./").trim_end_matches('/');
            if rest.is_empty() {
                continue;
            }
            format!("!{rest}")
        } else {
            value
        };
        if normalized.is_empty() || normalized == "!" {
            continue;
        }
        if seen.insert(normalized.clone()) {
            patterns.push(normalized);
        }
    }
}

fn parse_go_module(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("module ") {
            let module = rest.split_whitespace().next()?.trim_matches('"');
            if !module.is_empty() {
                return Some(module.to_string());
            }
        }
    }
    None
}

fn manifest_has_section(manifest: &str, section: &str) -> bool {
    let header = format!("[{section}]");
    manifest
        .lines()
        .any(|line| line.trim().split('#').next().unwrap_or("").trim() == header)
}

fn parse_toml_package_name(manifest: &str) -> Option<String> {
    let mut in_package = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            let header = trimmed
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .trim_matches(['[', ']']);
            in_package = header == "package" || header == "project";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "name" {
                let value = value
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches(['"', '\'']);
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn node_version_recommendation(
    dir: &str,
    entries: &[ScanFsEntry],
    fs: &dyn ScanFs,
    engines_node: &Option<String>,
    content_fp: &mut Fingerprint,
    warnings: &mut Vec<String>,
) -> (Option<String>, Option<String>) {
    let mut nvmrc = None;
    let mut node_version = None;
    for (file, slot) in [
        (".nvmrc", &mut nvmrc as &mut Option<String>),
        (".node-version", &mut node_version as &mut Option<String>),
    ] {
        if !has_file(entries, file) {
            continue;
        }
        let path = join_path(dir, file);
        match fs.read_text(&path, MAX_VERSION_FILE_BYTES) {
            Ok(text) => {
                content_fp.field(file);
                content_fp.field(&text);
                if let Some(spec) = first_version_line(&text) {
                    *slot = Some(spec);
                } else {
                    warnings.push(format!("{file} 没有有效版本内容"));
                }
            }
            Err(error) => warnings.push(format!("无法读取 {file}：{error}")),
        }
    }
    if let (Some(a), Some(b)) = (&nvmrc, &node_version) {
        if a != b {
            warnings.push(format!(
                ".nvmrc（{a}）与 .node-version（{b}）不一致；启动时按 .nvmrc 优先"
            ));
        }
    }
    if let (Some(spec), Some(engines)) = (&nvmrc, engines_node) {
        if spec != engines {
            warnings.push(format!(
                ".nvmrc（{spec}）与 package.json engines.node（{engines}）不同"
            ));
        }
    }
    if let Some(spec) = nvmrc {
        return (Some(spec), Some(".nvmrc".into()));
    }
    if let Some(spec) = node_version {
        return (Some(spec), Some(".node-version".into()));
    }
    if let Some(spec) = engines_node.clone() {
        return (Some(spec), Some("package.json engines.node".into()));
    }
    (None, None)
}

fn first_version_line(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.len() > 64 || trimmed.chars().any(|ch| ch.is_control()) {
            return None;
        }
        return Some(trimmed.to_string());
    }
    None
}

fn has_any_lockfile(entries: &[ScanFsEntry]) -> bool {
    [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ]
    .iter()
    .any(|name| has_file_entry(entries, name))
}

fn package_manager_choices(
    entries: &[ScanFsEntry],
    explicit: Option<&str>,
    warnings: &mut Vec<String>,
) -> (Vec<PackageManager>, String) {
    let mut lock_map: Vec<(PackageManager, &str)> = Vec::new();
    if has_file_entry(entries, "package-lock.json") {
        lock_map.push((PackageManager::Npm, "package-lock.json"));
    }
    if has_file_entry(entries, "npm-shrinkwrap.json") {
        lock_map.push((PackageManager::Npm, "npm-shrinkwrap.json"));
    }
    if has_file_entry(entries, "pnpm-lock.yaml") {
        lock_map.push((PackageManager::Pnpm, "pnpm-lock.yaml"));
    }
    if has_file_entry(entries, "yarn.lock") {
        lock_map.push((PackageManager::Yarn, "yarn.lock"));
    }
    let mut unique_locks: Vec<PackageManager> = Vec::new();
    for (manager, _) in &lock_map {
        if !unique_locks.contains(manager) {
            unique_locks.push(*manager);
        }
    }
    if let Some(explicit) = explicit {
        let token = explicit
            .trim()
            .split('@')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let manager = match token.as_str() {
            "npm" => Some(PackageManager::Npm),
            "pnpm" => Some(PackageManager::Pnpm),
            "yarn" => Some(PackageManager::Yarn),
            _ => None,
        };
        if let Some(manager) = manager {
            let conflicting: Vec<&str> = lock_map
                .iter()
                .filter(|(other, _)| *other != manager)
                .map(|(_, name)| *name)
                .collect();
            if !conflicting.is_empty() {
                warnings.push(format!(
                    "packageManager 指定 {}，但发现其他锁文件：{}",
                    manager.name(),
                    conflicting.join("、")
                ));
            }
            return (
                vec![manager],
                format!("packageManager：{explicit}（{}）", manager.name()),
            );
        }
        warnings.push(format!(
            "packageManager「{explicit}」无法识别，将按锁文件判断包管理器"
        ));
    }
    if unique_locks.len() == 1 {
        let manager = unique_locks[0];
        let names = lock_map
            .iter()
            .filter(|(kind, _)| *kind == manager)
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
            .join("、");
        return (vec![manager], format!("{names} 锁文件"));
    }
    if unique_locks.is_empty() {
        warnings.push(
            "未发现包管理器锁文件，Node.js 候选命令暂按 npm 生成，请核对实际使用的包管理器".into(),
        );
        return (vec![PackageManager::Npm], "未发现锁文件，暂按 npm".into());
    }
    let names = lock_map
        .iter()
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join("、");
    warnings.push(format!(
        "检测到多个包管理器锁文件（{names}），未自动猜测；将为各管理器分别生成候选，请在导入时选择"
    ));
    (unique_locks, format!("多个锁文件：{names}（未自动选择）"))
}

fn script_launch_rank(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    let rank = match lower.as_str() {
        "dev" => 0,
        "start" => 1,
        "serve" => 2,
        "develop" => 3,
        "preview" => 4,
        "watch" => 5,
        _ if lower.starts_with("dev:")
            || lower.starts_with("start:")
            || lower.starts_with("serve:")
            || lower.starts_with("develop:")
            || lower.starts_with("preview:") =>
        {
            6
        }
        _ => return None,
    };
    Some(rank)
}

fn is_non_persistent_script(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "build"
        || lower == "test"
        || lower == "lint"
        || lower == "format"
        || lower == "typecheck"
        || lower == "check"
        || lower == "e2e"
        || lower.starts_with("build:")
        || lower.starts_with("test:")
        || lower.starts_with("lint:")
        || lower.starts_with("format:")
        || lower.starts_with("typecheck:")
        || lower.starts_with("check:")
        || lower.starts_with("e2e:")
}

fn script_sort_key(name: &str) -> (u8, String) {
    let lower = name.to_ascii_lowercase();
    if let Some(rank) = script_launch_rank(name) {
        return (rank, lower);
    }
    let utility_rank = if is_non_persistent_script(name) {
        10
    } else {
        20
    };
    (utility_rank, lower)
}

fn append_node_tasks(
    tasks: &mut Vec<ScannedTask>,
    scripts: &BTreeMap<String, String>,
    managers: &[PackageManager],
    warnings: &mut Vec<String>,
) {
    let mut script_names: Vec<&String> = scripts.keys().collect();
    script_names.sort_by_key(|name| script_sort_key(name));
    let multiple_managers = managers.len() > 1;
    for manager in managers {
        for script in &script_names {
            let script = script.as_str();
            if script.trim().is_empty()
                || script.len() > 128
                || script.chars().any(|ch| ch.is_control())
            {
                warnings.push("发现名称无效的 package.json 脚本，已跳过".into());
                continue;
            }
            let persistent = script_launch_rank(script).is_some();
            let key = format!("node:{}:script:{script}", manager.name());
            let name = if multiple_managers {
                format!("{} · {script}", manager.name())
            } else {
                script.to_string()
            };
            tasks.push(ScannedTask {
                key,
                name,
                persistent,
                program: manager.name().into(),
                args: vec!["run".into(), script.to_string()],
                package_manager: package_manager_policy(*manager),
                node_version: NodeVersionPolicy::Inherit,
                source: format!("package.json scripts.{script}（{}）", manager.name()),
                warnings: Vec::new(),
            });
        }
    }
}

fn package_manager_policy(manager: PackageManager) -> PackageManagerPolicy {
    match manager {
        PackageManager::Npm => PackageManagerPolicy::Npm,
        PackageManager::Pnpm => PackageManagerPolicy::Pnpm,
        PackageManager::Yarn => PackageManagerPolicy::Yarn,
    }
}

fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    let mut value: String = trimmed.chars().take(80).collect();
    if value.is_empty() {
        value = "未命名项目".into();
    }
    value
}

fn push_unique(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|existing| existing == value) {
        values.push(value.to_string());
    }
}

fn push_missing(values: &mut Vec<String>, value: &str) {
    if !values.iter().any(|existing| existing == value) {
        values.push(value.to_string());
    }
}

fn segment_matches(pattern: &str, segment: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let segment: Vec<char> = segment.chars().collect();
    fn rec(pattern: &[char], segment: &[char]) -> bool {
        match pattern.first() {
            None => segment.is_empty(),
            Some('*') => {
                rec(&pattern[1..], segment) || (!segment.is_empty() && rec(pattern, &segment[1..]))
            }
            Some('?') => !segment.is_empty() && rec(&pattern[1..], &segment[1..]),
            Some(ch) => segment.first() == Some(ch) && rec(&pattern[1..], &segment[1..]),
        }
    }
    rec(&pattern, &segment)
}

fn pattern_matches(pattern: &str, relative: &str) -> bool {
    let pattern_parts: Vec<&str> = pattern
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let path_parts: Vec<&str> = relative
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    fn rec(pattern: &[&str], path: &[&str]) -> bool {
        match pattern.first() {
            None => path.is_empty(),
            Some(&"**") => {
                rec(&pattern[1..], path) || (!path.is_empty() && rec(pattern, &path[1..]))
            }
            Some(segment) => {
                !path.is_empty()
                    && segment_matches(segment, path[0])
                    && rec(&pattern[1..], &path[1..])
            }
        }
    }
    rec(&pattern_parts, &path_parts)
}

fn workspace_matches(patterns: &[String], relative: &str) -> bool {
    let mut included = false;
    for pattern in patterns {
        if let Some(negative) = pattern.strip_prefix('!') {
            if pattern_matches(negative, relative) {
                included = false;
            }
        } else if pattern_matches(pattern, relative) {
            included = true;
        }
    }
    included
}

fn apply_workspaces(projects: &mut [ScannedProject], workspaces: &[WorkspaceInfo]) {
    if workspaces.is_empty() {
        return;
    }
    let mut sorted = workspaces.to_vec();
    sorted.sort_by(|a, b| a.root_path.len().cmp(&b.root_path.len()));
    let project_paths: Vec<String> = projects
        .iter()
        .map(|project| project.path.clone())
        .collect();
    for project in projects.iter_mut() {
        for workspace in &sorted {
            if let Some(relative) = relative_to(&project.path, &workspace.root_path) {
                if relative.is_empty() {
                    break;
                }
                if workspace_matches(&workspace.patterns, &relative) {
                    project.workspace_root = Some(workspace.root_path.clone());
                    project.workspace_name = Some(workspace.name.clone());
                    break;
                }
            }
        }
    }
    let mut members_by_root: HashMap<String, Vec<String>> = HashMap::new();
    for project in projects.iter() {
        if let Some(root) = &project.workspace_root {
            if let Some(relative) = relative_to(&project.path, root) {
                members_by_root
                    .entry(root.clone())
                    .or_default()
                    .push(relative);
            }
        }
    }
    for project in projects.iter_mut() {
        if let Some(members) = members_by_root.get(&project.path) {
            let mut members = members.clone();
            members.sort();
            members.dedup();
            project.workspace_members = members;
        }
    }
    let _ = project_paths;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvToolReport {
    pub tool: String,
    pub path: Option<String>,
    pub version: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct EnvNodeReport {
    pub nvm_dir: Option<String>,
    pub installed_versions: Vec<String>,
    pub default_version: Option<String>,
    pub system_path: Option<String>,
    pub system_version: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EnvironmentReport {
    #[serde(default)]
    pub label: String,
    pub available: bool,
    #[serde(default)]
    pub shells: Vec<EnvToolReport>,
    #[serde(default)]
    pub tools: Vec<EnvToolReport>,
    pub node: EnvNodeReport,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub checked_unix_ms: i64,
}

fn executable_candidates(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        let mut names = vec![name.to_string()];
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        for ext in pathext.split(';').filter(|ext| !ext.trim().is_empty()) {
            names.push(format!("{name}{}", ext.trim().to_ascii_lowercase()));
        }
        names
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for directory in env::split_paths(&path) {
        for candidate in executable_candidates(name) {
            let file = directory.join(&candidate);
            if file.is_file() {
                return Some(file);
            }
        }
    }
    None
}

fn command_version(path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(path)
        .args(args)
        .output()
        .map_err(|error| format!("无法执行：{error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        let mut text: String = detail.chars().take(240).collect();
        if detail.chars().count() > 240 {
            text.push('…');
        }
        return Err(format!(
            "退出码 {}：{}",
            output.status.code().unwrap_or(-1),
            text
        ));
    }
    let line = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if line.is_empty() {
        return Err("命令未输出版本信息".into());
    }
    Ok(line.chars().take(240).collect())
}

fn probe_tool(name: &str, args: &[&str]) -> EnvToolReport {
    let Some(path) = find_in_path(name) else {
        return EnvToolReport {
            tool: name.to_string(),
            path: None,
            version: None,
            error: Some("未在 PATH 中找到".into()),
        };
    };
    let path_text = path.to_string_lossy().into_owned();
    if args.is_empty() {
        return EnvToolReport {
            tool: name.to_string(),
            path: Some(path_text),
            version: None,
            error: None,
        };
    }
    match command_version(&path, args) {
        Ok(version) => EnvToolReport {
            tool: name.to_string(),
            path: Some(path_text),
            version: Some(version),
            error: None,
        },
        Err(error) => EnvToolReport {
            tool: name.to_string(),
            path: Some(path_text),
            version: None,
            error: Some(error),
        },
    }
}

fn list_node_versions(dir: &Path) -> Vec<String> {
    let mut versions = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return versions;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = name.trim_start_matches(['v', 'V']);
        if !version.is_empty()
            && version.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
            && version.split('.').count() == 3
            && semver::Version::parse(version).is_ok()
            && !versions.contains(&version.to_string())
        {
            versions.push(version.to_string());
        }
    }
    versions.sort_by(|a, b| {
        let parse = |value: &str| semver::Version::parse(value).ok();
        parse(b).cmp(&parse(a))
    });
    versions
}

fn read_trimmed_file(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|value| value.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|value| !value.is_empty())
}

fn detect_nvm_node() -> EnvNodeReport {
    let mut report = EnvNodeReport::default();
    #[cfg(windows)]
    {
        let nvm_dir = env::var_os("NVM_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .or_else(|| {
                env::var_os("APPDATA")
                    .map(|base| PathBuf::from(base).join("nvm"))
                    .filter(|path| path.is_dir())
            });
        if let Some(dir) = nvm_dir {
            report.nvm_dir = Some(dir.to_string_lossy().into_owned());
            report.installed_versions = list_node_versions(&dir);
            if let Some(default) = read_trimmed_file(&dir.join("alias").join("default")) {
                report.default_version = Some(default);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let home = env::var_os("HOME").map(PathBuf::from);
        let nvm_dir = env::var_os("NVM_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .or_else(|| {
                home.as_ref()
                    .map(|home| home.join(".nvm"))
                    .filter(|path| path.is_dir())
            });
        if let Some(dir) = nvm_dir {
            report.nvm_dir = Some(dir.to_string_lossy().into_owned());
            report.installed_versions = list_node_versions(&dir.join("versions").join("node"));
            if let Some(default) = read_trimmed_file(&dir.join("alias").join("default")) {
                report.default_version = Some(default);
            }
        }
    }
    report
}

pub fn detect_local_environment(checked_unix_ms: i64) -> EnvironmentReport {
    let shells = ["bash", "zsh", "sh", "powershell", "pwsh"]
        .iter()
        .map(|name| probe_tool(name, &[]))
        .collect::<Vec<_>>();
    let tools = [
        ("node", &["--version"][..]),
        ("npm", &["--version"][..]),
        ("pnpm", &["--version"][..]),
        ("yarn", &["--version"][..]),
        ("go", &["version"][..]),
        ("cargo", &["--version"][..]),
        ("rustc", &["--version"][..]),
        ("python", &["--version"][..]),
        ("python3", &["--version"][..]),
        ("py", &["--version"][..]),
        ("git", &["--version"][..]),
        ("docker", &["--version"][..]),
    ]
    .iter()
    .map(|(name, args)| probe_tool(name, args))
    .collect::<Vec<_>>();
    let mut node = detect_nvm_node();
    for tool in &tools {
        if tool.tool == "node" {
            node.system_path = tool.path.clone();
            node.system_version = tool.version.clone();
            break;
        }
    }
    if node.nvm_dir.is_some() && node.installed_versions.is_empty() {
        node.error = Some("发现 nvm 目录，但未找到已安装的 Node.js 版本".into());
    }
    let mut warnings = Vec::new();
    if let Some(error) = node.error.clone() {
        warnings.push(error);
    }
    let available = tools.iter().any(|tool| tool.path.is_some())
        || node.nvm_dir.is_some()
        || shells.iter().any(|tool| tool.path.is_some());
    EnvironmentReport {
        label: String::new(),
        available,
        shells,
        tools,
        node,
        warnings,
        checked_unix_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeNode {
        is_dir: bool,
        is_file: bool,
        is_symlink: bool,
        content: Option<String>,
        modified: i128,
    }

    struct FakeFs {
        nodes: Mutex<BTreeMap<String, FakeNode>>,
        reads: Mutex<HashMap<String, usize>>,
    }

    impl FakeFs {
        fn new() -> Self {
            let fs = Self {
                nodes: Mutex::new(BTreeMap::new()),
                reads: Mutex::new(HashMap::new()),
            };
            fs.dir("/repo");
            fs
        }

        fn ensure_parents(&self, path: &str) {
            let mut current = String::new();
            let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
            for part in parts.iter().take(parts.len().saturating_sub(1)) {
                if !current.is_empty() {
                    current.push('/');
                }
                current.push_str(part);
                let key = format!("/{current}");
                self.nodes.lock().unwrap().entry(key).or_insert(FakeNode {
                    is_dir: true,
                    is_file: false,
                    is_symlink: false,
                    content: None,
                    modified: 1,
                });
            }
        }

        fn dir(&self, path: &str) {
            let path = path.trim_end_matches('/').to_string();
            self.ensure_parents(&format!("{path}/x"));
            self.nodes.lock().unwrap().insert(
                path,
                FakeNode {
                    is_dir: true,
                    is_file: false,
                    is_symlink: false,
                    content: None,
                    modified: 10,
                },
            );
        }

        fn file(&self, path: &str, content: &str) {
            self.file_with_mtime(path, content, 20);
        }

        fn file_with_mtime(&self, path: &str, content: &str, modified: i128) {
            self.ensure_parents(path);
            self.nodes.lock().unwrap().insert(
                path.to_string(),
                FakeNode {
                    is_dir: false,
                    is_file: true,
                    is_symlink: false,
                    content: Some(content.to_string()),
                    modified,
                },
            );
        }

        fn symlink_dir(&self, path: &str) {
            self.ensure_parents(path);
            self.nodes.lock().unwrap().insert(
                path.to_string(),
                FakeNode {
                    is_dir: true,
                    is_file: false,
                    is_symlink: true,
                    content: None,
                    modified: 20,
                },
            );
        }

        fn read_count(&self, path: &str) -> usize {
            self.reads.lock().unwrap().get(path).copied().unwrap_or(0)
        }
    }

    impl ScanFs for FakeFs {
        fn metadata(&self, path: &str) -> Result<ScanFsMetadata, String> {
            let nodes = self.nodes.lock().unwrap();
            let node = nodes.get(path).ok_or_else(|| format!("missing {path}"))?;
            Ok(ScanFsMetadata {
                is_dir: node.is_dir,
                is_file: node.is_file,
                is_symlink: node.is_symlink,
                size: node.content.as_ref().map(|c| c.len() as u64).unwrap_or(0),
                modified_unix_ms: Some(node.modified),
            })
        }

        fn read_dir(&self, path: &str) -> Result<Vec<ScanFsEntry>, String> {
            let nodes = self.nodes.lock().unwrap();
            let path = path.trim_end_matches('/');
            let prefix = format!("{path}/");
            let mut entries = Vec::new();
            for (full, node) in nodes.iter() {
                let Some(rest) = full.strip_prefix(&prefix) else {
                    continue;
                };
                if rest.is_empty() || rest.contains('/') {
                    continue;
                }
                entries.push(ScanFsEntry {
                    name: rest.to_string(),
                    metadata: ScanFsMetadata {
                        is_dir: node.is_dir,
                        is_file: node.is_file,
                        is_symlink: node.is_symlink,
                        size: node.content.as_ref().map(|c| c.len() as u64).unwrap_or(0),
                        modified_unix_ms: Some(node.modified),
                    },
                });
            }
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(entries)
        }

        fn read_text(&self, path: &str, max_bytes: u64) -> Result<String, String> {
            *self
                .reads
                .lock()
                .unwrap()
                .entry(path.to_string())
                .or_insert(0) += 1;
            let nodes = self.nodes.lock().unwrap();
            let node = nodes.get(path).ok_or_else(|| format!("missing {path}"))?;
            if !node.is_file {
                return Err("not a file".into());
            }
            let content = node.content.clone().unwrap_or_default();
            if content.len() as u64 > max_bytes {
                return Err("too large".into());
            }
            Ok(content)
        }
    }

    fn no_cancel() -> bool {
        false
    }

    fn options(depth: u8) -> ScanOptions {
        ScanOptions {
            max_depth: depth,
            max_entries: DEFAULT_MAX_ENTRIES,
            max_candidates: DEFAULT_MAX_CANDIDATES,
            windows_paths: false,
        }
    }

    fn project<'a>(result: &'a ScanRootResult, path: &str) -> &'a ScannedProject {
        result
            .projects
            .iter()
            .find(|project| project.path == path)
            .unwrap_or_else(|| {
                panic!(
                    "missing project {path}: {:?}",
                    result.projects.iter().map(|p| &p.path).collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn scans_node_workspace_members_scripts_versions_and_package_managers() {
        let fs = FakeFs::new();
        fs.file(
            "/repo/package.json",
            r#"{
              "name": "shop-root",
              "private": true,
              "workspaces": ["packages/*"],
              "scripts": {"dev": "vite", "build": "vite build"},
              "dependencies": {"vue": "^3.4.0"}
            }"#,
        );
        fs.file("/repo/.nvmrc", "18.20.8\n");
        fs.file("/repo/pnpm-lock.yaml", "lockfileVersion: 9\n");

        fs.file(
            "/repo/packages/admin/package.json",
            r#"{
              "name": "@shop/admin",
              "scripts": {"dev": "vite --host", "build": "vite build", "lint": "eslint ."},
              "devDependencies": {"vite": "^6.0.0"}
            }"#,
        );
        fs.file(
            "/repo/packages/api/package.json",
            r#"{
              "name": "shop-api-ui",
              "scripts": {"start": "node server.js", "serve": "node serve.js"},
              "dependencies": {"react": "^18.0.0"}
            }"#,
        );
        fs.file("/repo/packages/api/.node-version", "20.11.0\n");
        fs.file("/repo/packages/api/yarn.lock", "yarn lockfile\n");

        // Ignored generated trees must not become projects.
        fs.file("/repo/node_modules/dep/package.json", "{\"name\":\"dep\"}");
        fs.file("/repo/.git/package.json", "{\"name\":\"git-noise\"}");
        fs.file(
            "/repo/packages/admin/node_modules/pkg/package.json",
            "{\"name\":\"pkg\"}",
        );

        let result = scan_root(&fs, "/repo", &options(3), &no_cancel).unwrap();
        assert_eq!(result.projects.len(), 3, "{:?}", result.projects);
        assert_eq!(result.warnings, Vec::<String>::new());

        let root = project(&result, "/repo");
        assert_eq!(root.name, "shop-root");
        assert_eq!(
            root.workspace_members,
            vec!["packages/admin".to_string(), "packages/api".to_string()]
        );
        assert_eq!(
            root.node_version_spec.as_deref(),
            Some("18.20.8"),
            "node version should come from .nvmrc"
        );
        assert_eq!(root.node_version_source.as_deref(), Some(".nvmrc"));
        assert_eq!(
            root.default_task_key.as_deref(),
            Some("node:pnpm:script:dev")
        );
        let dev = root
            .tasks
            .iter()
            .find(|task| task.key == "node:pnpm:script:dev")
            .unwrap();
        assert!(dev.persistent);
        assert_eq!(dev.program, "pnpm");
        assert_eq!(dev.args, vec!["run", "dev"]);
        assert_eq!(dev.package_manager, PackageManagerPolicy::Pnpm);
        let build = root
            .tasks
            .iter()
            .find(|task| task.key == "node:pnpm:script:build")
            .unwrap();
        assert!(!build.persistent);
        assert!(root.technologies.contains(&"Vue".to_string()));

        let admin = project(&result, "/repo/packages/admin");
        assert_eq!(admin.name, "@shop/admin");
        assert_eq!(admin.workspace_root.as_deref(), Some("/repo"));
        assert_eq!(admin.workspace_name.as_deref(), Some("shop-root"));
        assert_eq!(
            admin.default_task_key.as_deref(),
            Some("node:pnpm:script:dev")
        );
        assert_eq!(admin.tasks.len(), 3);
        assert_eq!(admin.tasks[0].key, "node:pnpm:script:dev");
        assert!(admin.tasks[0].persistent);
        assert!(!admin.tasks[1].persistent, "build must be one-shot");
        assert!(!admin.tasks[2].persistent, "lint must be one-shot");

        let api = project(&result, "/repo/packages/api");
        assert_eq!(api.workspace_root.as_deref(), Some("/repo"));
        assert_eq!(api.default_task_key, None);
        assert!(api
            .warnings
            .iter()
            .any(|warning| warning.contains("多个常驻启动入口")));
        assert!(!api
            .warnings
            .iter()
            .any(|warning| warning.contains("未发现包管理器锁文件")));
        assert_eq!(api.node_version_spec.as_deref(), Some("20.11.0"));
        assert_eq!(api.node_version_source.as_deref(), Some(".node-version"));
        assert_eq!(
            api.tasks
                .iter()
                .find(|task| task.key == "node:yarn:script:start")
                .map(|task| task.program.as_str()),
            Some("yarn")
        );
        assert_eq!(
            api.package_manager_summary.as_deref(),
            Some("yarn.lock 锁文件")
        );
        assert!(api.technologies.contains(&"React".to_string()));
    }

    #[test]
    fn scans_pnpm_workspace_file_and_avoids_guessing_multiple_lockfiles() {
        let fs = FakeFs::new();
        fs.file(
            "/repo/package.json",
            r#"{"name":"root","private":true,"scripts":{"start":"node index.js"}}"#,
        );
        fs.file(
            "/repo/pnpm-workspace.yaml",
            "packages:\n  - 'apps/*'\n  - '!**/fixtures/**'\n",
        );
        fs.file(
            "/repo/apps/web/package.json",
            r#"{
              "name":"web",
              "scripts":{"dev":"vite"},
              "packageManager":"pnpm@9.12.0",
              "engines":{"node":">=20"},
              "dependencies":{"next":"^15.0.0"}
            }"#,
        );
        fs.file("/repo/apps/web/yarn.lock", "other\n");
        fs.file(
            "/repo/apps/api/package.json",
            r#"{"name":"api","scripts":{"dev":"nodemon"}}"#,
        );
        fs.file("/repo/apps/api/package-lock.json", "{}\n");
        fs.file("/repo/apps/api/pnpm-lock.yaml", "lockfileVersion: 9\n");
        fs.file(
            "/repo/apps/fixtures/demo/package.json",
            r#"{"name":"demo","scripts":{"dev":"x"}}"#,
        );

        let result = scan_root(&fs, "/repo", &options(4), &no_cancel).unwrap();
        let root = project(&result, "/repo");
        assert_eq!(root.name, "root");
        assert_eq!(
            root.default_task_key.as_deref(),
            Some("node:npm:script:start")
        );
        assert_eq!(
            root.workspace_members,
            vec!["apps/api".to_string(), "apps/web".to_string()]
        );

        let web = project(&result, "/repo/apps/web");
        assert_eq!(web.workspace_root.as_deref(), Some("/repo"));
        assert_eq!(
            web.default_task_key.as_deref(),
            Some("node:pnpm:script:dev")
        );
        assert!(web
            .warnings
            .iter()
            .any(|warning| warning.contains("packageManager 指定 pnpm")));
        assert_eq!(web.node_version_spec.as_deref(), Some(">=20"));
        assert_eq!(
            web.node_version_source.as_deref(),
            Some("package.json engines.node")
        );
        assert!(web.technologies.contains(&"Next.js".to_string()));

        let api = project(&result, "/repo/apps/api");
        assert_eq!(api.default_task_key, None);
        assert!(api
            .warnings
            .iter()
            .any(|warning| warning.contains("检测到多个包管理器锁文件")));
        assert!(api
            .tasks
            .iter()
            .any(|task| task.key == "node:npm:script:dev"));
        assert!(api
            .tasks
            .iter()
            .any(|task| task.key == "node:pnpm:script:dev"));
        let fixture = project(&result, "/repo/apps/fixtures/demo");
        assert_eq!(fixture.workspace_root, None);
    }

    #[test]
    fn scans_go_rust_and_python_with_virtualenv_and_skips_symlinks() {
        let fs = FakeFs::new();
        // Go project with root and cmd entry points.
        fs.file(
            "/repo/go-api/go.mod",
            "module github.com/acme/shop-api\n\ngo 1.22\n",
        );
        fs.file("/repo/go-api/main.go", "package main\nfunc main() {}\n");
        fs.file(
            "/repo/go-api/cmd/server/main.go",
            "package main\nfunc main() {}\n",
        );
        fs.file("/repo/go-api/cmd/worker/worker.go", "package worker\n");
        // Rust project.
        fs.file(
            "/repo/tools/rustc/Cargo.toml",
            "[package]\nname = \"rusty-tool\"\nversion = \"0.1.0\"\n",
        );
        // Django project using a recognized virtualenv.
        fs.file("/repo/py/django/requirements.txt", "Django>=5\n");
        fs.file("/repo/py/django/manage.py", "print('never executed')\n");
        fs.dir("/repo/py/django/.venv");
        fs.file("/repo/py/django/.venv/bin/python", "");
        fs.file(
            "/repo/py/django/.venv/package.json",
            r#"{"name":"inside-venv"}"#,
        );
        // Plain Python with pyproject + main.py and no venv.
        fs.file(
            "/repo/py/plain/pyproject.toml",
            "[project]\nname = \"plain-worker\"\n",
        );
        fs.file("/repo/py/plain/main.py", "print('x')\n");
        // Python project with missing launch entry.
        fs.file(
            "/repo/py/flask/pyproject.toml",
            "[project]\nname = \"flask-app\"\n",
        );
        fs.file(
            "/repo/go-api/target/package.json",
            r#"{"name":"rust-noise"}"#,
        );
        fs.file(
            "/repo/tools/rustc/target/dep/package.json",
            r#"{"name":"target-noise"}"#,
        );
        fs.file(
            "/repo/py/django/dist/package.json",
            r#"{"name":"dist-noise"}"#,
        );
        fs.symlink_dir("/repo/loop");

        let result = scan_root(&fs, "/repo", &options(4), &no_cancel).unwrap();
        assert!(!result
            .projects
            .iter()
            .any(|p| p.name.contains("inside-venv") || p.name.contains("noise")));
        assert!(result
            .warnings
            .iter()
            .any(|warning| warning.contains("符号链接")));

        let go = project(&result, "/repo/go-api");
        assert_eq!(go.name, "shop-api");
        assert_eq!(go.default_task_key, None);
        assert_eq!(
            go.tasks
                .iter()
                .map(|task| task.args.join(" "))
                .collect::<Vec<_>>(),
            vec!["run .".to_string(), "run ./cmd/server".to_string()]
        );
        assert!(go.technologies.contains(&"Go".to_string()));
        assert!(go
            .warnings
            .iter()
            .any(|warning| warning.contains("多个常驻启动入口")));

        let rust = project(&result, "/repo/tools/rustc");
        assert_eq!(rust.name, "rusty-tool");
        assert_eq!(rust.default_task_key.as_deref(), Some("rust:run"));
        assert_eq!(rust.tasks[0].program, "cargo");
        assert_eq!(rust.tasks[0].args, vec!["run"]);

        let django = project(&result, "/repo/py/django");
        assert_eq!(django.name, "django");
        assert_eq!(django.virtualenv.as_deref(), Some(".venv"));
        assert_eq!(django.default_task_key.as_deref(), Some("python:manage"));
        let manage = &django.tasks[0];
        assert_eq!(manage.program, ".venv/bin/python");
        assert_eq!(manage.args, vec!["manage.py", "runserver"]);
        assert!(manage.persistent);
        assert!(!django
            .warnings
            .iter()
            .any(|warning| warning.contains("默认解释器")));

        let plain = project(&result, "/repo/py/plain");
        assert_eq!(plain.name, "plain-worker");
        assert_eq!(plain.default_task_key.as_deref(), Some("python:main"));
        assert_eq!(plain.tasks[0].program, "python3");
        assert!(plain.tasks[0].persistent);
        assert!(plain
            .warnings
            .iter()
            .any(|warning| warning.contains("默认解释器")));

        let flask = project(&result, "/repo/py/flask");
        assert_eq!(flask.name, "flask-app");
        assert!(flask.tasks.is_empty());
        assert!(flask
            .missing_fields
            .iter()
            .any(|field| field.contains("启动任务")));
    }

    #[test]
    fn scanner_respects_depth_limits_truncation_cancel_and_incremental_cache() {
        let fs = FakeFs::new();
        fs.file(
            "/repo/a/package.json",
            r#"{"name":"a","scripts":{"dev":"vite"}}"#,
        );
        fs.file(
            "/repo/deep/one/two/three/package.json",
            r#"{"name":"deep","scripts":{"dev":"vite"}}"#,
        );
        fs.file(
            "/repo/limit/package.json",
            r#"{"name":"limit","scripts":{"dev":"vite","start":"node x"}}"#,
        );

        let shallow = scan_root(&fs, "/repo", &options(2), &no_cancel).unwrap();
        assert!(!shallow
            .projects
            .iter()
            .any(|project| project.name == "deep"));
        let deep = scan_root(&fs, "/repo", &options(5), &no_cancel).unwrap();
        assert!(deep.projects.iter().any(|project| project.name == "deep"));

        let mut tiny = options(3);
        tiny.max_entries = 2;
        let truncated = scan_root(&fs, "/repo", &tiny, &no_cancel).unwrap();
        assert!(truncated.truncated);
        assert!(truncated.scanned_entries <= 2);
        assert!(truncated
            .warnings
            .iter()
            .any(|warning| warning.contains("条目数达到上限")));

        let mut capacity = options(3);
        capacity.max_candidates = 1;
        let capped = scan_root(&fs, "/repo", &capacity, &no_cancel).unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.projects.len(), 1);

        let cancel = || true;
        let error = scan_root(&fs, "/repo", &options(3), &cancel).unwrap_err();
        assert_eq!(error, "扫描已取消");

        // Incremental scan: unchanged candidates are reused without re-reading files.
        fs.file(
            "/repo/cache/package.json",
            r#"{"name":"cached","scripts":{"dev":"vite"}}"#,
        );
        let first = scan_root(&fs, "/repo", &options(3), &no_cancel).unwrap();
        let cached_before = fs.read_count("/repo/cache/package.json");
        assert!(cached_before >= 1);
        let second = scan_root_cached(&fs, "/repo", &options(3), &no_cancel, Some(&first)).unwrap();
        assert!(second.reused_candidates >= 1);
        assert_eq!(fs.read_count("/repo/cache/package.json"), cached_before);
        let cached_project = project(&second, "/repo/cache");
        assert_eq!(
            cached_project.default_task_key.as_deref(),
            Some("node:npm:script:dev")
        );

        fs.file_with_mtime(
            "/repo/cache/package.json",
            r#"{"name":"cached","scripts":{"dev":"vite","build":"vite build"}}"#,
            99,
        );
        let third = scan_root_cached(&fs, "/repo", &options(3), &no_cancel, Some(&second)).unwrap();
        assert!(third.reused_candidates < second.reused_candidates);
        assert_eq!(fs.read_count("/repo/cache/package.json"), cached_before + 1);
        let changed = project(&third, "/repo/cache");
        assert!(changed
            .tasks
            .iter()
            .any(|task| task.key == "node:npm:script:build"));
        assert_ne!(cached_project.fingerprint, changed.fingerprint);
    }

    #[test]
    fn workspace_patterns_and_version_helpers_are_stable() {
        assert!(pattern_matches("packages/*", "packages/admin"));
        assert!(!pattern_matches("packages/*", "packages/admin/web"));
        assert!(pattern_matches("packages/**", "packages/admin/web"));
        assert!(pattern_matches("apps/web-?", "apps/web-1"));
        assert!(!pattern_matches("apps/web-?", "apps/web-12"));
        let patterns = vec!["packages/*".to_string(), "!packages/private".to_string()];
        assert!(workspace_matches(&patterns, "packages/public"));
        assert!(!workspace_matches(&patterns, "packages/private"));
        assert_eq!(
            parse_pnpm_workspaces("packages:\n  - \"apps/*\"\n  - '!**/test/**'\n"),
            vec!["apps/*".to_string(), "!**/test/**".to_string()]
        );
        assert_eq!(
            first_version_line("# comment\n\n  v20.11.0  \n"),
            Some("v20.11.0".to_string())
        );
        assert_eq!(first_version_line("# only comment\n"), None);
        let missing = probe_tool("backswitch-test-missing-tool-xyz", &["--version"]);
        assert!(missing.path.is_none());
        assert!(missing.error.unwrap().contains("未在 PATH"));
    }
}
