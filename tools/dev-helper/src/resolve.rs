use backswitch_dev_protocol::{ResolveRequest, ResolvedTask};
use backswitch_dev_toolchain::{
    program_manager_token, resolve_toolchain, toolchain_summary, ProjectFiles, ResolveInput,
};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_VERSION_FILE_BYTES: u64 = 4096;
const MAX_PACKAGE_JSON_BYTES: u64 = 256 * 1024;

pub(crate) fn shell_executable(shell: &str) -> Option<PathBuf> {
    let standard = match shell {
        "bash" => "/usr/bin/bash",
        "zsh" => "/usr/bin/zsh",
        "sh" => "/usr/bin/sh",
        _ => return None,
    };
    let standard = PathBuf::from(standard);
    if is_executable(&standard) {
        return Some(standard);
    }
    let path = env::var_os("PATH")?;
    for directory in env::split_paths(&path) {
        let candidate = directory.join(shell);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn resolve_task(request: &ResolveRequest) -> Result<ResolvedTask, String> {
    validate_request(request)?;
    let shell = request.shell.trim();
    if shell_executable(shell).is_none() {
        return Err(format!(
            "WSL 发行版「{}」未提供所选 Shell「{shell}」；请安装或改用其他 Shell",
            request.distro.trim()
        ));
    }
    let working_dir = request.working_dir.trim();
    let expanded_cwd = expand_tilde(working_dir)?;
    let cwd_path = Path::new(&expanded_cwd);
    if !cwd_path.is_dir() {
        return Err(format!("WSL 工作目录不存在或不是目录：{working_dir}"));
    }
    let real_cwd = fs::canonicalize(cwd_path).unwrap_or_else(|_| cwd_path.to_path_buf());
    let files = read_project_files(&real_cwd)?;
    let nvm_dir = expand_nvm_dir(request.nvm_dir.as_deref())?;
    let preliminary = resolve_toolchain(&ResolveInput {
        project_node_version: &request.project_node_version,
        task_node_version: &request.task_node_version,
        package_manager_policy: request.package_manager,
        program: &request.program,
        files: &files,
        installed_versions: &[],
        default_version: None,
    });
    let (resolution, nvm) = match preliminary {
        Ok(resolution) => (resolution, None),
        Err(error) if error.contains("没有已安装的 Node.js 版本") => {
            let nvm = discover_nvm(&nvm_dir);
            if !nvm.ok {
                return Err(format!(
                    "WSL 发行版「{}」的 NVM_DIR（{nvm_dir}）未找到或无法加载 nvm.sh；请安装 nvm 或在任务中设置正确的 NVM_DIR",
                    request.distro.trim()
                ));
            }
            let resolution = resolve_toolchain(&ResolveInput {
                project_node_version: &request.project_node_version,
                task_node_version: &request.task_node_version,
                package_manager_policy: request.package_manager,
                program: &request.program,
                files: &files,
                installed_versions: &nvm.installed,
                default_version: nvm.default_version.as_deref(),
            })
            .map_err(|error| format!("Node.js 工具链解析失败：{error}"))?;
            (resolution, Some(nvm))
        }
        Err(error) => return Err(format!("工具链解析失败：{error}")),
    };

    let local_bin_path = real_cwd.join("node_modules").join(".bin");
    let local_bin_dir = local_bin_path
        .is_dir()
        .then(|| local_bin_path.to_string_lossy().into_owned());
    let (node_bin_dir, package_manager_version, program_path) = if let Some(node) = &resolution.node
    {
        let nvm = nvm
            .as_ref()
            .ok_or_else(|| "内部错误：缺少 nvm 版本信息".to_string())?;
        let node_bin = Path::new(&nvm.dir)
            .join("versions")
            .join("node")
            .join(format!("v{}", node.version))
            .join("bin");
        let node_exe = node_bin.join("node");
        if !is_executable(&node_exe) {
            return Err(format!(
                "所选 Node.js 的 node 可执行文件不存在：{}",
                node_exe.display()
            ));
        }
        let node_bin_text = node_bin.to_string_lossy().into_owned();
        let path_entries = build_path_entries(local_bin_dir.as_deref(), Some(&node_bin_text));
        let actual = run_tool_version(&node_exe, &path_entries, Path::new("/tmp"))?;
        let actual_normalized = actual.trim().trim_start_matches(['v', 'V']);
        if actual_normalized != node.version {
            return Err(format!(
                "WSL 环境中的 Node.js v{} 可执行文件实际版本为 {}（{}），安装目录可能不一致",
                node.version,
                if actual_normalized.is_empty() {
                    "未知"
                } else {
                    actual_normalized
                },
                node_bin_text
            ));
        }
        let mut package_manager_version: Option<String> = None;
        if resolution.package_manager_required {
            let package_manager = resolution
                .package_manager
                .as_ref()
                .ok_or_else(|| "内部错误：缺少包管理器解析结果".to_string())?;
            let token = package_manager.kind.name();
            let pm_path = node_bin.join(token);
            if !is_executable(&pm_path) {
                return Err(format!(
                    "所选 Node.js v{} 环境未提供包管理器 {token}（查找路径：{}）",
                    node.version,
                    pm_path.display()
                ));
            }
            let version = run_tool_version(&pm_path, &path_entries, Path::new("/tmp"))
                .map_err(|error| format!("无法执行包管理器 {token} --version：{error}"))?;
            package_manager_version = Some(version);
        }

        let program_path = if let Some((_kind, token)) = program_manager_token(&request.program) {
            let candidate = node_bin.join(&token);
            if !is_executable(&candidate) {
                return Err(format!(
                    "所选 Node.js 环境未提供程序 {token}（查找路径：{}）",
                    candidate.display()
                ));
            }
            candidate.to_string_lossy().into_owned()
        } else {
            resolve_program(&request.program, &real_cwd, &path_entries)?
        };
        (Some(node_bin_text), package_manager_version, program_path)
    } else {
        let path_entries = build_path_entries(local_bin_dir.as_deref(), None);
        let program_path = resolve_program(&request.program, &real_cwd, &path_entries)?;
        (None, None, program_path)
    };
    let prefix = format!("WSL {}", request.distro.trim());
    let summary = toolchain_summary(
        &resolution,
        Some(&prefix),
        package_manager_version.as_deref(),
        Path::new(&program_path),
    );
    Ok(ResolvedTask {
        project_id: request.project_id.clone(),
        task_id: request.task_id.clone(),
        working_dir: working_dir.to_string(),
        shell: shell.to_string(),
        node_bin_dir,
        local_bin_dir,
        program: program_path,
        args: request.args.clone(),
        summary,
    })
}

fn validate_request(request: &ResolveRequest) -> Result<(), String> {
    let distro = request.distro.trim();
    if distro.is_empty() || distro.len() > 64 || distro.chars().any(|ch| ch.is_control()) {
        return Err("WSL 发行版名称无效".into());
    }
    validate_id(&request.project_id, "项目标识")?;
    validate_id(&request.task_id, "任务标识")?;
    let working_dir = request.working_dir.trim();
    if working_dir.is_empty()
        || working_dir.len() > 1024
        || working_dir.chars().any(|ch| ch.is_control())
    {
        return Err("WSL 工作目录无效".into());
    }
    if !(working_dir.starts_with('/') || working_dir.starts_with('~')) {
        return Err("WSL 工作目录须为 Linux 绝对路径或以 ~ 开头".into());
    }
    if !matches!(request.shell.trim(), "bash" | "zsh" | "sh") {
        return Err(format!("不支持的 Shell：{}", request.shell));
    }
    if request.program.trim().is_empty()
        || request.program.len() > 1024
        || request.program.chars().any(|ch| ch.is_control())
    {
        return Err("启动程序无效".into());
    }
    if request.args.len() > 128
        || request
            .args
            .iter()
            .any(|arg| arg.len() > 1024 || arg.contains('\0'))
    {
        return Err("启动参数无效".into());
    }
    if let Some(nvm_dir) = request.nvm_dir.as_deref() {
        let value = nvm_dir.trim();
        if value.len() > 1024 || value.chars().any(|ch| ch.is_control()) {
            return Err("WSL NVM_DIR 无效".into());
        }
        if !(value.starts_with('/') || value.starts_with('~') || value.starts_with("$HOME/")) {
            return Err("WSL NVM_DIR 须为 Linux 绝对路径、~/... 或 $HOME/...".into());
        }
    }
    Ok(())
}

fn validate_id(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(format!("{label}无效"));
    }
    Ok(())
}

fn expand_tilde(input: &str) -> Result<String, String> {
    if input == "~" || input.starts_with("~/") {
        let home = env::var("HOME").map_err(|_| "当前环境没有 HOME".to_string())?;
        if input == "~" {
            return Ok(home);
        }
        return Ok(format!(
            "{}/{}",
            home.trim_end_matches('/'),
            input.trim_start_matches("~/")
        ));
    }
    Ok(input.to_string())
}

fn expand_nvm_dir(raw: Option<&str>) -> Result<String, String> {
    let raw = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("~/.nvm");
    let expanded = if raw == "~" || raw == "$HOME" {
        env::var("HOME").map_err(|_| "当前环境没有 HOME".to_string())?
    } else if let Some(rest) = raw.strip_prefix("~/") {
        format!(
            "{}/{}",
            env::var("HOME")
                .map_err(|_| "当前环境没有 HOME".to_string())?
                .trim_end_matches('/'),
            rest
        )
    } else if let Some(rest) = raw.strip_prefix("$HOME/") {
        format!(
            "{}/{}",
            env::var("HOME")
                .map_err(|_| "当前环境没有 HOME".to_string())?
                .trim_end_matches('/'),
            rest
        )
    } else {
        raw.to_string()
    };
    if !expanded.starts_with('/') || expanded.len() > 1024 {
        return Err("WSL NVM_DIR 解析后不是有效的 Linux 绝对路径".into());
    }
    Ok(expanded)
}

fn strip_bom(text: String) -> String {
    match text.strip_prefix('\u{feff}') {
        Some(stripped) => stripped.to_string(),
        None => text,
    }
}

fn read_optional_file(dir: &Path, name: &str, limit: u64) -> Result<Option<String>, String> {
    let path = dir.join(name);
    if !path.is_file() {
        return Ok(None);
    }
    let metadata = fs::metadata(&path).map_err(|_| format!("WSL 项目中的 {name} 无法读取"))?;
    if metadata.len() > limit {
        return Err(format!("WSL 项目中的 {name} 超过大小限制"));
    }
    let bytes = fs::read(&path).map_err(|_| format!("WSL 项目中的 {name} 无法读取"))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("WSL 项目中的 {name} 不是有效的 UTF-8 文本"))?;
    Ok(Some(strip_bom(text)))
}

fn read_project_files(cwd: &Path) -> Result<ProjectFiles, String> {
    let mut files = ProjectFiles {
        nvmrc: read_optional_file(cwd, ".nvmrc", MAX_VERSION_FILE_BYTES)?,
        node_version: read_optional_file(cwd, ".node-version", MAX_VERSION_FILE_BYTES)?,
        package_json: read_optional_file(cwd, "package.json", MAX_PACKAGE_JSON_BYTES)?,
        lockfiles: Vec::new(),
    };
    for name in [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ] {
        if cwd.join(name).is_file() {
            files.lockfiles.push(name.to_string());
        }
    }
    Ok(files)
}

struct NvmInfo {
    ok: bool,
    dir: String,
    installed: Vec<String>,
    default_version: Option<String>,
}

fn discover_nvm(dir: &str) -> NvmInfo {
    let mut installed = Vec::new();
    if let Ok(entries) = fs::read_dir(Path::new(dir).join("versions").join("node")) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Some(version) = name.strip_prefix('v') else {
                continue;
            };
            if version.is_empty()
                || !version.chars().all(|ch| ch.is_ascii_digit() || ch == '.')
                || !entry.path().is_dir()
            {
                continue;
            }
            let version = version.to_string();
            if !installed.contains(&version) {
                installed.push(version);
            }
        }
    }
    let nvm_sh = Path::new(dir).join("nvm.sh");
    if !nvm_sh.is_file() {
        return NvmInfo {
            ok: false,
            dir: dir.to_string(),
            installed,
            default_version: None,
        };
    }
    let bash = shell_executable("bash").unwrap_or_else(|| PathBuf::from("/usr/bin/bash"));
    let script = r#"set -eu
export NVM_DIR="$1"
set +u
. "$NVM_DIR/nvm.sh" --no-use >/dev/null 2>&1
set -u
nvm version default 2>/dev/null | tail -n 1
"#;
    let output = Command::new(&bash)
        .args(["--noprofile", "--norc", "-c", script, "backswitch-nvm", dir])
        .env("NVM_DIR", dir)
        .current_dir("/tmp")
        .output();
    match output {
        Ok(output) if output.status.success() => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let line = stdout.lines().last().unwrap_or("").trim();
            let default = line
                .strip_prefix('v')
                .or_else(|| line.strip_prefix('V'))
                .unwrap_or(line)
                .trim();
            let valid =
                !default.is_empty() && default.chars().all(|ch| ch.is_ascii_digit() || ch == '.');
            NvmInfo {
                ok: true,
                dir: dir.to_string(),
                installed,
                default_version: valid.then(|| default.to_string()),
            }
        }
        _ => NvmInfo {
            ok: false,
            dir: dir.to_string(),
            installed,
            default_version: None,
        },
    }
}

fn is_executable(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(metadata) => metadata.is_file() && (metadata.permissions().mode() & 0o111) != 0,
        Err(_) => false,
    }
}

fn build_path_entries(local_bin: Option<&str>, node_bin: Option<&str>) -> Vec<String> {
    let mut entries = Vec::new();
    if let Some(local_bin) = local_bin.filter(|value| !value.is_empty()) {
        entries.push(local_bin.to_string());
    }
    if let Some(node_bin) = node_bin.filter(|value| !value.is_empty()) {
        entries.push(node_bin.to_string());
    }
    if let Ok(existing) = env::var("PATH") {
        entries.extend(
            existing
                .split(':')
                .filter(|entry| !entry.is_empty())
                .map(str::to_string),
        );
    }
    entries
}

fn snippet(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

fn run_tool_version(program: &Path, path_entries: &[String], cwd: &Path) -> Result<String, String> {
    let mut command = Command::new(program);
    command.arg("--version").current_dir(cwd);
    if let Ok(joined) = env::join_paths(path_entries.iter().map(OsString::from)) {
        command.env("PATH", joined);
    }
    let output = command
        .output()
        .map_err(|error| format!("无法执行 {} --version：{error}", program.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "{} --version 失败（退出码 {}）：{}",
            program.display(),
            output.status.code().unwrap_or(-1),
            snippet(&stderr, 300)
        ));
    }
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "{} --version 未输出版本信息{}",
                program.display(),
                if stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!("：{}", snippet(&stderr, 200))
                }
            )
        })
}

fn resolve_program(program: &str, cwd: &Path, path_entries: &[String]) -> Result<String, String> {
    let program = program.trim();
    if program.contains('/') {
        let path = Path::new(program);
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        if !candidate.exists() {
            return Err(format!(
                "未找到启动程序「{program}」；请填写程序名或完整路径"
            ));
        }
        if !is_executable(&candidate) {
            return Err(format!("启动程序不可执行：{}", candidate.display()));
        }
        return Ok(candidate.to_string_lossy().into_owned());
    }
    for entry in path_entries {
        let directory = Path::new(entry);
        let candidate = if directory.is_absolute() {
            directory.join(program)
        } else {
            cwd.join(directory).join(program)
        };
        if is_executable(&candidate) {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }
    Err(format!(
        "未找到启动程序「{program}」；请填写程序名或完整路径，并确认已在所选环境中安装"
    ))
}
