use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod ports;
pub mod scan;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NodeVersionPolicy {
    #[default]
    Auto,
    Inherit,
    EnvironmentDefault,
    Exact {
        version: String,
    },
}

impl NodeVersionPolicy {
    pub fn label(&self) -> String {
        match self {
            Self::Auto => "自动识别（.nvmrc / .node-version / engines）".into(),
            Self::Inherit => "跟随项目默认版本".into(),
            Self::EnvironmentDefault => "环境默认版本".into(),
            Self::Exact { version } => format!("指定版本 {version}"),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PackageManagerPolicy {
    #[default]
    Auto,
    Npm,
    Pnpm,
    Yarn,
}

impl PackageManagerPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动识别（packageManager / 锁文件）",
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
        }
    }
}

pub fn effective_node_policy<'a>(
    project_policy: &'a NodeVersionPolicy,
    task_policy: &'a NodeVersionPolicy,
) -> Result<&'a NodeVersionPolicy, String> {
    let policy = match task_policy {
        NodeVersionPolicy::Inherit => project_policy,
        other => other,
    };
    if matches!(policy, NodeVersionPolicy::Inherit) {
        return Err("项目默认 Node.js 版本不能设置为跟随项目".into());
    }
    Ok(policy)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageManager {
    Npm,
    Pnpm,
    Yarn,
}

impl PackageManager {
    pub fn name(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
        }
    }

    pub fn from_policy(policy: PackageManagerPolicy) -> Option<Self> {
        match policy {
            PackageManagerPolicy::Auto => None,
            PackageManagerPolicy::Npm => Some(Self::Npm),
            PackageManagerPolicy::Pnpm => Some(Self::Pnpm),
            PackageManagerPolicy::Yarn => Some(Self::Yarn),
        }
    }

    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "npm" | "npx" => Some(Self::Npm),
            "pnpm" | "pnpx" => Some(Self::Pnpm),
            "yarn" => Some(Self::Yarn),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectFiles {
    pub nvmrc: Option<String>,
    pub node_version: Option<String>,
    pub package_json: Option<String>,
    /// Base file names that exist in the project directory.
    pub lockfiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageMetadata {
    pub engines_node: Option<String>,
    pub package_manager: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedNode {
    pub version: String,
    pub source: String,
}

impl ResolvedNode {
    pub fn label(&self) -> String {
        format!("v{}", self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPackageManager {
    pub kind: PackageManager,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainResolution {
    pub node: Option<ResolvedNode>,
    pub package_manager: Option<ResolvedPackageManager>,
    pub package_manager_required: bool,
    pub notes: Vec<String>,
}

pub struct ResolveInput<'a> {
    pub project_node_version: &'a NodeVersionPolicy,
    pub task_node_version: &'a NodeVersionPolicy,
    pub package_manager_policy: PackageManagerPolicy,
    pub program: &'a str,
    pub files: &'a ProjectFiles,
    pub installed_versions: &'a [String],
    pub default_version: Option<&'a str>,
}

pub fn parse_package_metadata(text: &str) -> Result<PackageMetadata, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("无法解析 package.json：{error}"))?;
    let engines_node = match value.pointer("/engines/node") {
        Some(serde_json::Value::String(text)) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Some(serde_json::Value::Null) | None => None,
        Some(_) => return Err("package.json 的 engines.node 必须为字符串".into()),
    };
    let package_manager = match value.get("packageManager") {
        Some(serde_json::Value::String(text)) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_string())
        }
        Some(serde_json::Value::Null) | None => None,
        Some(_) => return Err("package.json 的 packageManager 必须为字符串".into()),
    };
    Ok(PackageMetadata {
        engines_node,
        package_manager,
    })
}

fn parse_version_file(text: &str, label: &str) -> Result<String, String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.contains('\0')
            || trimmed.chars().any(|ch| ch.is_control())
            || trimmed.len() > 128
        {
            return Err(format!("{label} 中的版本规格无效"));
        }
        return Ok(trimmed.to_string());
    }
    Err(format!("{label} 为空"))
}

fn installed_versions(installed: &[String]) -> Result<Vec<(Version, String)>, String> {
    let mut versions = Vec::new();
    for raw in installed {
        let normalized = raw.trim().trim_start_matches(['v', 'V']);
        let version = Version::parse(normalized)
            .map_err(|_| format!("环境返回了无效的 Node.js 版本：{raw}"))?;
        let text = format!("{}.{}.{}", version.major, version.minor, version.patch);
        versions.push((version, text));
    }
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(versions)
}

fn lts_major(codename: &str) -> Option<u64> {
    match codename.to_ascii_lowercase().as_str() {
        "argon" => Some(4),
        "boron" => Some(6),
        "carbon" => Some(8),
        "dubnium" => Some(10),
        "erbium" => Some(12),
        "fermium" => Some(14),
        "gallium" => Some(16),
        "hydrogen" => Some(18),
        "iron" => Some(20),
        "jod" => Some(22),
        "krypton" => Some(24),
        _ => None,
    }
}

fn normalize_default(default: Option<&str>) -> Option<String> {
    let value = default?.trim().trim_start_matches(['v', 'V']);
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn select_default(versions: &[(Version, String)], default: Option<&str>) -> Result<String, String> {
    let default = normalize_default(default)
        .ok_or_else(|| "目标环境没有可用的默认 Node.js 版本".to_string())?;
    versions
        .iter()
        .find(|(_, text)| text == &default)
        .map(|(_, text)| text.clone())
        .ok_or_else(|| format!("目标环境的默认 Node.js 版本 v{default} 不在已安装列表中"))
}

pub fn resolve_version_spec(
    spec: &str,
    installed: &[String],
    default_version: Option<&str>,
) -> Result<String, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("Node.js 版本规格不能为空".into());
    }
    let versions = installed_versions(installed)?;
    if versions.is_empty() {
        return Err("目标环境没有已安装的 Node.js 版本".into());
    }
    let lower = spec.to_ascii_lowercase();
    if lower == "default" {
        return select_default(&versions, default_version);
    }
    if matches!(lower.as_str(), "node" | "stable" | "latest") {
        return Ok(versions[0].1.clone());
    }
    if lower == "lts/*" {
        return versions
            .iter()
            .find(|(version, _)| version.major >= 4 && version.major % 2 == 0)
            .map(|(_, text)| text.clone())
            .ok_or_else(|| "目标环境没有可用的 Node.js LTS 版本".into());
    }
    if let Some(codename) = lower.strip_prefix("lts/") {
        let major =
            lts_major(codename).ok_or_else(|| format!("无法识别 Node.js LTS 别名「{spec}」"))?;
        return versions
            .iter()
            .find(|(version, _)| version.major == major)
            .map(|(_, text)| text.clone())
            .ok_or_else(|| format!("LTS {codename}（Node {major}.x）未安装"));
    }
    let numeric = spec.trim_start_matches(['v', 'V']);
    if !numeric.is_empty() && numeric.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        let parts: Vec<&str> = numeric.split('.').collect();
        if !(1..=3).contains(&parts.len())
            || parts.iter().any(|part| part.is_empty() || part.len() > 8)
        {
            return Err(format!("无法解析 Node.js 版本规格「{spec}」"));
        }
        let numbers: Vec<u64> = parts
            .iter()
            .map(|part| {
                part.parse::<u64>()
                    .map_err(|_| format!("无法解析 Node.js 版本规格「{spec}」"))
            })
            .collect::<Result<_, _>>()?;
        let matched = versions
            .iter()
            .find(|(version, _)| match numbers.as_slice() {
                [major] => version.major == *major,
                [major, minor] => version.major == *major && version.minor == *minor,
                [major, minor, patch] => {
                    version.major == *major && version.minor == *minor && version.patch == *patch
                }
                _ => false,
            });
        return matched
            .map(|(_, text)| text.clone())
            .ok_or_else(|| format!("Node.js 版本「{spec}」未安装"));
    }
    Err(format!(
        "无法解析 Node.js 版本规格「{spec}」（支持精确版本、主版本及常用别名）"
    ))
}

fn parse_partial_version(raw: &str) -> Result<(Vec<u64>, bool, Option<String>), String> {
    let raw = raw.trim().trim_start_matches(['v', 'V']);
    if raw.is_empty() {
        return Err("版本不能为空".into());
    }
    let (core, prerelease) = match raw.split_once('-') {
        Some((core, suffix)) if !suffix.is_empty() => (core, Some(suffix.to_string())),
        Some(_) => return Err("预发布标记不能为空".into()),
        None => (raw, None),
    };
    let mut numbers = Vec::new();
    let mut wildcard = false;
    let mut extra_after_wildcard = false;
    for part in core.split('.') {
        if matches!(part, "*" | "x" | "X") {
            wildcard = true;
            continue;
        }
        if wildcard {
            extra_after_wildcard = true;
            continue;
        }
        if part.is_empty() || part.len() > 8 || !part.chars().all(|ch| ch.is_ascii_digit()) {
            return Err(format!("无法解析版本「{raw}」"));
        }
        numbers.push(
            part.parse::<u64>()
                .map_err(|_| format!("无法解析版本「{raw}」"))?,
        );
    }
    if extra_after_wildcard || numbers.is_empty() || numbers.len() > 3 {
        return Err(format!("无法解析版本「{raw}」"));
    }
    if prerelease.is_some() && numbers.len() != 3 {
        return Err(format!("预发布版本「{raw}」须包含完整的三段版本号"));
    }
    if wildcard && prerelease.is_some() {
        return Err(format!("预发布版本「{raw}」不能包含通配符"));
    }
    Ok((numbers, wildcard, prerelease))
}

fn compare_clause(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("空比较条件".into());
    }
    if trimmed == "*" {
        return Ok("*".into());
    }
    let (operator, version) = if let Some(rest) = trimmed.strip_prefix(">=") {
        (">=", rest)
    } else if let Some(rest) = trimmed.strip_prefix("<=") {
        ("<=", rest)
    } else if let Some(rest) = trimmed.strip_prefix('>') {
        (">", rest)
    } else if let Some(rest) = trimmed.strip_prefix('<') {
        ("<", rest)
    } else if let Some(rest) = trimmed.strip_prefix('=') {
        ("=", rest)
    } else if let Some(rest) = trimmed.strip_prefix('^') {
        ("^", rest)
    } else if let Some(rest) = trimmed.strip_prefix('~') {
        ("~", rest)
    } else {
        ("", trimmed)
    };
    let version = version.trim();
    if matches!(version, "*" | "x" | "X") && operator.is_empty() {
        return Ok("*".into());
    }
    let (numbers, partial, prerelease) = parse_partial_version(version)?;
    let full = (numbers.len() == 3).then(|| match prerelease {
        Some(suffix) => format!("{}.{}.{}-{suffix}", numbers[0], numbers[1], numbers[2]),
        None => format!("{}.{}.{}", numbers[0], numbers[1], numbers[2]),
    });
    let n = numbers.len();
    let is_partial = partial || n < 3;
    let result = if is_partial {
        match operator {
            "" | "=" => match n {
                1 => format!("{}.*", numbers[0]),
                2 => format!("{}.{}.*", numbers[0], numbers[1]),
                _ => return Err("通配版本格式无效".into()),
            },
            ">=" => match n {
                1 => format!(">={}.0.0", numbers[0]),
                _ => format!(">={}.{}.0", numbers[0], numbers[1]),
            },
            ">" => match n {
                1 => format!(">={}.0.0", numbers[0].saturating_add(1)),
                _ => format!(">={}.{}.0", numbers[0], numbers[1].saturating_add(1)),
            },
            "<" => match n {
                1 => format!("<{}.0.0", numbers[0]),
                _ => format!("<{}.{}.0", numbers[0], numbers[1]),
            },
            "<=" => match n {
                1 => format!("<{}.0.0", numbers[0].saturating_add(1)),
                _ => format!("<{}.{}.0", numbers[0], numbers[1].saturating_add(1)),
            },
            "^" => match n {
                1 => format!("^{}.0.0", numbers[0]),
                _ => format!("^{}.{}.0", numbers[0], numbers[1]),
            },
            "~" => match n {
                1 => format!(
                    ">={}.0.0, <{}.0.0",
                    numbers[0],
                    numbers[0].saturating_add(1)
                ),
                _ => format!(
                    ">={}.{}.0, <{}.{}.0",
                    numbers[0],
                    numbers[1],
                    numbers[0],
                    numbers[1].saturating_add(1)
                ),
            },
            _ => return Err(format!("不支持的版本运算符「{operator}」")),
        }
    } else {
        let full = full.ok_or_else(|| "完整版本号解析失败".to_string())?;
        match operator {
            "" | "=" => format!("={full}"),
            _ => format!("{operator}{full}"),
        }
    };
    Ok(result)
}

/// Translate Node-style semver ranges (space-separated comparators, `x`
/// wildcards, partial upper bounds) into the comma-separated form accepted by
/// the `semver` crate.
fn normalize_node_range(range: &str) -> Result<Vec<String>, String> {
    let mut alternatives = Vec::new();
    for alternative in range.split("||") {
        let alternative = alternative.trim();
        if alternative.is_empty() {
            return Err("范围包含空的或分支".into());
        }
        let mut tokens: Vec<String> = Vec::new();
        let mut current = String::new();
        let chars: Vec<char> = alternative.chars().collect();
        let mut index = 0;
        // Hyphen ranges: "A - B".
        let hyphen_parts: Vec<&str> = alternative.split(" - ").collect();
        if hyphen_parts.len() == 2 {
            let lower_raw = hyphen_parts[0].trim();
            let lower = compare_clause(&format!(">={lower_raw}"))?;
            let upper_raw = hyphen_parts[1].trim();
            let upper = compare_clause(&format!("<={upper_raw}"))?;
            alternatives.push(format!("{lower}, {upper}"));
            continue;
        }
        while index < chars.len() {
            let ch = chars[index];
            if ch.is_whitespace() || ch == ',' {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
                index += 1;
                continue;
            }
            current.push(ch);
            if matches!(ch, '>' | '<' | '=' | '^' | '~') {
                let is_two = ch == '>' || ch == '<';
                if is_two {
                    // Keep ">=" and "<=" together; a lone operator is split from
                    // its version by whitespace later.
                }
            }
            index += 1;
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        let mut comparators = Vec::new();
        let mut token_index = 0;
        while token_index < tokens.len() {
            let token = &tokens[token_index];
            if matches!(token.as_str(), ">=" | "<=" | ">" | "<" | "=" | "^" | "~") {
                let next = tokens
                    .get(token_index + 1)
                    .ok_or_else(|| format!("版本运算符「{token}」缺少版本号"))?;
                comparators.push(compare_clause(&format!("{token}{next}"))?);
                token_index += 2;
            } else {
                comparators.push(compare_clause(token)?);
                token_index += 1;
            }
        }
        if comparators.is_empty() {
            return Err("范围为空".into());
        }
        alternatives.push(comparators.join(", "));
    }
    Ok(alternatives)
}

pub fn resolve_engines_range(range: &str, installed: &[String]) -> Result<String, String> {
    let range = range.trim();
    let normalized = normalize_node_range(range)
        .map_err(|error| format!("无法解析 package.json engines.node「{range}」：{error}"))?;
    let requirements: Vec<VersionReq> = normalized
        .iter()
        .map(|clause| VersionReq::parse(clause))
        .collect::<Result<_, _>>()
        .map_err(|_| format!("无法解析 package.json engines.node「{range}」"))?;
    let versions = installed_versions(installed)?;
    versions
        .iter()
        .find(|(version, _)| {
            requirements
                .iter()
                .any(|requirement| requirement.matches(version))
        })
        .map(|(_, text)| text.clone())
        .ok_or_else(|| format!("没有已安装的 Node.js 版本满足 engines.node「{range}」"))
}

fn bare_program_name(program: &str) -> Option<String> {
    let trimmed = program.trim();
    if trimmed.is_empty() || trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    let mut name = trimmed.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1"] {
        if name.ends_with(suffix) {
            name.truncate(name.len() - suffix.len());
            break;
        }
    }
    (!name.is_empty()).then_some(name)
}

fn manager_from_program(program: &str) -> Option<PackageManager> {
    let name = bare_program_name(program)?;
    PackageManager::from_token(&name)
}

fn manager_from_package_manager_field(value: &str) -> Result<PackageManager, String> {
    let token = value
        .trim()
        .split(['@', ' ', '\t'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match token.as_str() {
        "npm" => Ok(PackageManager::Npm),
        "pnpm" => Ok(PackageManager::Pnpm),
        "yarn" => Ok(PackageManager::Yarn),
        _ => Err(format!(
            "无法识别 package.json packageManager「{value}」（支持 npm/pnpm/yarn）"
        )),
    }
}

fn lockfile_managers(lockfiles: &[String]) -> Vec<(PackageManager, String)> {
    let mut found = Vec::new();
    for lockfile in lockfiles {
        let lower = lockfile.to_ascii_lowercase();
        let manager = match lower.as_str() {
            "pnpm-lock.yaml" => Some(PackageManager::Pnpm),
            "yarn.lock" => Some(PackageManager::Yarn),
            "package-lock.json" | "npm-shrinkwrap.json" => Some(PackageManager::Npm),
            _ => None,
        };
        if let Some(manager) = manager {
            if !found.iter().any(|(existing, _)| *existing == manager) {
                found.push((manager, lower));
            }
        }
    }
    found
}

pub fn resolve_toolchain(input: &ResolveInput<'_>) -> Result<ToolchainResolution, String> {
    if matches!(input.project_node_version, NodeVersionPolicy::Inherit) {
        return Err("项目默认 Node.js 版本不能设置为跟随项目".into());
    }
    let effective_policy =
        effective_node_policy(input.project_node_version, input.task_node_version)?;
    let metadata = match input.files.package_json.as_deref() {
        Some(text) => parse_package_metadata(text)?,
        None => PackageMetadata {
            engines_node: None,
            package_manager: None,
        },
    };
    let program_name = bare_program_name(input.program);
    let program_manager = program_name.as_deref().and_then(PackageManager::from_token);
    let mut notes = Vec::new();

    let package_manager_required = program_manager.is_some();
    let package_manager = match PackageManager::from_policy(input.package_manager_policy) {
        Some(explicit) => {
            if let Some(program_manager) = program_manager {
                if program_manager != explicit {
                    return Err(format!(
                        "任务选择的包管理器 {} 与启动程序 {} 不一致",
                        explicit.name(),
                        input.program.trim()
                    ));
                }
            }
            Some(ResolvedPackageManager {
                kind: explicit,
                source: "任务设置".into(),
            })
        }
        None => {
            if let Some(kind) = program_manager {
                Some(ResolvedPackageManager {
                    kind,
                    source: "启动程序".into(),
                })
            } else if let Some(field) = metadata.package_manager.as_deref() {
                Some(ResolvedPackageManager {
                    kind: manager_from_package_manager_field(field)?,
                    source: "package.json packageManager".into(),
                })
            } else {
                let found = lockfile_managers(&input.files.lockfiles);
                if found.len() > 1 {
                    return Err(format!(
                        "检测到多个包管理器锁文件（{}），请在任务中明确选择包管理器",
                        found
                            .iter()
                            .map(|(_, name)| name.as_str())
                            .collect::<Vec<_>>()
                            .join("、")
                    ));
                }
                if let Some((kind, name)) = found.first() {
                    Some(ResolvedPackageManager {
                        kind: *kind,
                        source: format!("锁文件 {name}"),
                    })
                } else if input.files.package_json.is_some() {
                    Some(ResolvedPackageManager {
                        kind: PackageManager::Npm,
                        source: "未检测到锁文件，默认 npm".into(),
                    })
                } else {
                    None
                }
            }
        }
    };

    let has_version_files = input.files.nvmrc.is_some()
        || input.files.node_version.is_some()
        || metadata.engines_node.is_some();
    let is_node_program = matches!(
        program_name.as_deref(),
        Some(
            "node"
                | "npm"
                | "npx"
                | "pnpm"
                | "pnpx"
                | "yarn"
                | "corepack"
                | "vite"
                | "next"
                | "nuxt"
                | "tsx"
                | "ts-node"
        )
    );
    let node_needed = !matches!(effective_policy, NodeVersionPolicy::Auto)
        || has_version_files
        || input.files.package_json.is_some()
        || is_node_program
        || package_manager.is_some();

    let node = if node_needed {
        if input.installed_versions.is_empty() {
            return Err("目标环境没有已安装的 Node.js 版本".into());
        }
        let (version, source) = match effective_policy {
            NodeVersionPolicy::Inherit => {
                return Err("项目默认 Node.js 版本不能设置为跟随项目".into())
            }
            NodeVersionPolicy::Exact { version } => {
                let source = if matches!(input.task_node_version, NodeVersionPolicy::Inherit) {
                    "项目指定版本"
                } else {
                    "任务指定版本"
                };
                (
                    resolve_version_spec(version, input.installed_versions, input.default_version)?,
                    source.to_string(),
                )
            }
            NodeVersionPolicy::EnvironmentDefault => (
                select_default(
                    &installed_versions(input.installed_versions)?,
                    input.default_version,
                )?,
                "环境默认版本".to_string(),
            ),
            NodeVersionPolicy::Auto => {
                if let Some(text) = input.files.nvmrc.as_deref() {
                    let spec = parse_version_file(text, ".nvmrc")?;
                    (
                        resolve_version_spec(
                            &spec,
                            input.installed_versions,
                            input.default_version,
                        )
                        .map_err(|error| format!(".nvmrc: {error}"))?,
                        ".nvmrc".into(),
                    )
                } else if let Some(text) = input.files.node_version.as_deref() {
                    let spec = parse_version_file(text, ".node-version")?;
                    (
                        resolve_version_spec(
                            &spec,
                            input.installed_versions,
                            input.default_version,
                        )
                        .map_err(|error| format!(".node-version: {error}"))?,
                        ".node-version".into(),
                    )
                } else if let Some(engines) = metadata.engines_node.as_deref() {
                    (
                        resolve_engines_range(engines, input.installed_versions)
                            .map_err(|error| format!("engines.node: {error}"))?,
                        "package.json engines.node".into(),
                    )
                } else {
                    (
                        select_default(
                            &installed_versions(input.installed_versions)?,
                            input.default_version,
                        )?,
                        "环境默认版本".into(),
                    )
                }
            }
        };
        if source == "环境默认版本" {
            notes.push(format!(
                "未从版本文件或任务配置指定 Node.js，使用环境默认 v{version}"
            ));
        }
        Some(ResolvedNode { version, source })
    } else {
        None
    };

    let package_manager = if node.is_some() {
        package_manager
    } else {
        None
    };
    Ok(ToolchainResolution {
        node,
        package_manager,
        package_manager_required,
        notes,
    })
}

pub fn program_manager_token(program: &str) -> Option<(PackageManager, String)> {
    let name = bare_program_name(program)?;
    let kind = PackageManager::from_token(&name)?;
    Some((kind, name))
}

pub fn program_is_package_manager(program: &str) -> Option<PackageManager> {
    manager_from_program(program)
}

pub fn project_file_names() -> &'static [&'static str] {
    &[
        ".nvmrc",
        ".node-version",
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ]
}

pub fn toolchain_summary(
    resolution: &ToolchainResolution,
    prefix: Option<&str>,
    package_manager_version: Option<&str>,
    program: &Path,
) -> String {
    let mut parts = Vec::new();
    if let Some(prefix) = prefix {
        parts.push(prefix.to_string());
    }
    if let Some(node) = &resolution.node {
        parts.push(format!("Node.js v{}（{}）", node.version, node.source));
    } else {
        parts.push("未检测到 Node.js 项目，不切换 Node 版本".to_string());
    }
    if let Some(package_manager) = &resolution.package_manager {
        if resolution.package_manager_required {
            parts.push(format!(
                "{} {}（{}）",
                package_manager.kind.name(),
                package_manager_version.unwrap_or_default(),
                package_manager.source
            ));
        } else {
            parts.push(format!(
                "已识别 {}（{}，本任务未直接调用）",
                package_manager.kind.name(),
                package_manager.source
            ));
        }
    }
    parts.push(format!("程序 {}", program.display()));
    for note in &resolution.notes {
        parts.push(note.clone());
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed() -> Vec<String> {
        vec!["16.14.0".into(), "16.20.2".into(), "24.19.0".into()]
    }

    fn files() -> ProjectFiles {
        ProjectFiles {
            nvmrc: Some("16.20.2\n".into()),
            node_version: Some("24.19.0\n".into()),
            package_json: Some(r#"{"engines":{"node":">=18 <25"}}"#.into()),
            lockfiles: Vec::new(),
        }
    }

    fn input<'a>(
        project: &'a NodeVersionPolicy,
        task: &'a NodeVersionPolicy,
        files: &'a ProjectFiles,
        program: &'a str,
        installed: &'a [String],
        default: Option<&'a str>,
    ) -> ResolveInput<'a> {
        ResolveInput {
            project_node_version: project,
            task_node_version: task,
            package_manager_policy: PackageManagerPolicy::Auto,
            program,
            files,
            installed_versions: installed,
            default_version: default,
        }
    }

    #[test]
    fn version_file_precedence_and_policies_are_resolved() {
        let installed = installed();
        let files = files();
        let project = NodeVersionPolicy::Auto;
        let task = NodeVersionPolicy::Inherit;
        let result = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "npm",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let node = result.node.unwrap();
        assert_eq!(node.version, "16.20.2");
        assert_eq!(node.source, ".nvmrc");
        assert_eq!(result.package_manager.unwrap().kind, PackageManager::Npm);
        assert!(result.package_manager_required);

        let files = ProjectFiles {
            node_version: Some("24.19.0".into()),
            package_json: Some(r#"{"engines":{"node":">=24"}}"#.into()),
            ..Default::default()
        };
        let result = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let node = result.node.unwrap();
        assert_eq!(node.version, "24.19.0");
        assert_eq!(node.source, ".node-version");

        let files = ProjectFiles {
            package_json: Some(r#"{"engines":{"node":">=16.20 <17"}}"#.into()),
            ..Default::default()
        };
        let result = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let node = result.node.unwrap();
        assert_eq!(node.version, "16.20.2");
        assert_eq!(node.source, "package.json engines.node");

        let project_exact = NodeVersionPolicy::Exact {
            version: "24".into(),
        };
        let result = resolve_toolchain(&input(
            &project_exact,
            &task,
            &ProjectFiles::default(),
            "node",
            &installed,
            Some("16.20.2"),
        ))
        .unwrap();
        let node = result.node.unwrap();
        assert_eq!(node.version, "24.19.0");
        assert_eq!(node.source, "项目指定版本");

        let task_exact = NodeVersionPolicy::Exact {
            version: "v16.20.2".into(),
        };
        let result = resolve_toolchain(&input(
            &project_exact,
            &task_exact,
            &ProjectFiles::default(),
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let node = result.node.unwrap();
        assert_eq!(node.version, "16.20.2");
        assert_eq!(node.source, "任务指定版本");
    }

    #[test]
    fn aliases_ranges_and_missing_versions_are_checked() {
        let versions = installed();
        assert_eq!(
            resolve_version_spec("16", &versions, None).unwrap(),
            "16.20.2"
        );
        assert_eq!(
            resolve_version_spec("lts/gallium", &versions, None).unwrap(),
            "16.20.2"
        );
        assert_eq!(
            resolve_version_spec("node", &versions, None).unwrap(),
            "24.19.0"
        );
        assert!(resolve_version_spec("99.99.99", &versions, None).is_err());
        assert!(resolve_version_spec("lts/unknown", &versions, None).is_err());
        assert_eq!(
            resolve_engines_range(">=18 <25", &versions).unwrap(),
            "24.19.0"
        );
        assert_eq!(
            resolve_engines_range(">=16.14 <16.20.2", &versions).unwrap(),
            "16.14.0"
        );
        assert!(resolve_engines_range(">=30", &versions).is_err());
        assert!(resolve_engines_range("not-a-range", &versions).is_err());
        assert_eq!(
            resolve_engines_range(">=18 <25", &versions).unwrap(),
            "24.19.0"
        );
        assert_eq!(
            resolve_engines_range(">= 16.20 < 17", &versions).unwrap(),
            "16.20.2"
        );
        assert_eq!(
            resolve_engines_range("16.x || >=24", &versions).unwrap(),
            "24.19.0"
        );
        assert_eq!(
            resolve_engines_range("^16.14.0", &versions).unwrap(),
            "16.20.2"
        );
        assert_eq!(
            resolve_engines_range("~16.14.0", &versions).unwrap(),
            "16.14.0"
        );
        assert_eq!(
            resolve_engines_range("<=16.14", &versions).unwrap(),
            "16.14.0"
        );
        assert!(resolve_engines_range(">24", &versions).is_err());
        assert_eq!(
            resolve_engines_range("16.14 - 16.20", &versions).unwrap(),
            "16.20.2"
        );
    }

    #[test]
    fn invalid_or_empty_version_files_do_not_fall_through() {
        let installed = installed();
        let project = NodeVersionPolicy::Auto;
        let task = NodeVersionPolicy::Inherit;
        let files = ProjectFiles {
            nvmrc: Some("# comment only\n".into()),
            node_version: Some("24.19.0".into()),
            ..Default::default()
        };
        let error = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap_err();
        assert!(error.contains(".nvmrc"), "{error}");
        let files = ProjectFiles {
            nvmrc: Some("99.0.0".into()),
            node_version: Some("24.19.0".into()),
            ..Default::default()
        };
        assert!(resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .is_err());
    }

    #[test]
    fn package_manager_detection_and_conflicts_are_explicit() {
        let installed = installed();
        let project = NodeVersionPolicy::Auto;
        let task = NodeVersionPolicy::Inherit;
        let files = ProjectFiles {
            package_json: Some(
                r#"{"packageManager":"pnpm@11.22.0","engines":{"node":">=24"}}"#.into(),
            ),
            ..Default::default()
        };
        let result = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let pm = result.package_manager.unwrap();
        assert_eq!(pm.kind, PackageManager::Pnpm);
        assert_eq!(pm.source, "package.json packageManager");
        assert!(!result.package_manager_required);

        let files = ProjectFiles {
            package_json: Some(r#"{}"#.into()),
            lockfiles: vec!["pnpm-lock.yaml".into(), "yarn.lock".into()],
            ..Default::default()
        };
        let error = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap_err();
        assert!(error.contains("多个包管理器锁文件"), "{error}");

        let mismatch_files = ProjectFiles {
            package_json: Some(r#"{}"#.into()),
            lockfiles: vec!["yarn.lock".into()],
            ..Default::default()
        };
        let mut resolve = input(
            &project,
            &task,
            &mismatch_files,
            "pnpm",
            &installed,
            Some("24.19.0"),
        );
        resolve.package_manager_policy = PackageManagerPolicy::Npm;
        let error = resolve_toolchain(&resolve).unwrap_err();
        assert!(error.contains("不一致"), "{error}");

        let files = ProjectFiles {
            package_json: Some(r#"{}"#.into()),
            lockfiles: vec!["yarn.lock".into()],
            ..Default::default()
        };
        let result = resolve_toolchain(&input(
            &project,
            &task,
            &files,
            "vite",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap();
        let pm = result.package_manager.unwrap();
        assert_eq!(pm.kind, PackageManager::Yarn);
        assert_eq!(pm.source, "锁文件 yarn.lock");

        let result = resolve_toolchain(&input(
            &project,
            &task,
            &ProjectFiles::default(),
            "python3",
            &[],
            None,
        ))
        .unwrap();
        assert!(result.node.is_none());
        assert!(result.package_manager.is_none());
    }

    #[test]
    fn project_cannot_use_inherit_and_task_program_mismatch_is_recorded_for_validation() {
        let installed = installed();
        let project = NodeVersionPolicy::Inherit;
        let task = NodeVersionPolicy::Auto;
        let error = resolve_toolchain(&input(
            &project,
            &task,
            &ProjectFiles::default(),
            "node",
            &installed,
            Some("24.19.0"),
        ))
        .unwrap_err();
        assert!(error.contains("项目默认"), "{error}");

        assert_eq!(manager_from_program("C:\\tools\\pnpm.cmd"), None);
        assert_eq!(manager_from_program("npm.cmd"), Some(PackageManager::Npm));
    }

    #[test]
    fn package_metadata_rejects_wrong_types() {
        assert!(parse_package_metadata(r#"{"engines":{"node":18}}"#).is_err());
        assert!(parse_package_metadata(r#"{"packageManager":123}"#).is_err());
        assert!(parse_package_metadata("not json").is_err());
        let meta = parse_package_metadata(r#"{"engines":{"node":" >=18 "}}"#).unwrap();
        assert_eq!(meta.engines_node.as_deref(), Some(">=18"));
    }
}
