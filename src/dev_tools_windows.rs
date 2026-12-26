use super::{
    program_manager_token, resolve_toolchain, toolchain_summary, PackageManager, PreparedLaunch,
    PreparedLaunchKind, ProjectFiles, ResolveInput,
};
use crate::dev::{DevProject, DevTarget, DevTask, WslShell};
use crate::dev_runtime::{ProcessSpec, WslProcessSpec};
use base64::Engine as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const MAX_VERSION_FILE_BYTES: u64 = 4096;
const MAX_PACKAGE_JSON_BYTES: u64 = 256 * 1024;

const WSL_PREFLIGHT_SCRIPT: &str = r##"set -u
target=$1
nvm_dir=$2
shell_kind=$3
case "$target" in
  "~") target=$HOME ;;
  "~/"*) target="$HOME/${target#\~/}" ;;
esac
case "$nvm_dir" in
  "~") nvm_dir=$HOME ;;
  "~/"*) nvm_dir="$HOME/${nvm_dir#\~/}" ;;
  '$HOME') nvm_dir=$HOME ;;
  '$HOME/'*) nvm_dir="$HOME/${nvm_dir#\$HOME/}" ;;
esac
cd -- "$target" 2>/dev/null || { echo "WSL 工作目录不存在或无法进入：$target" >&2; exit 23; }
command -v base64 >/dev/null 2>&1 || { echo "WSL 环境缺少 base64 命令" >&2; exit 24; }
real_cwd=$(pwd -P) || exit 23
emit() { printf '%s=%s\n' "$1" "$2"; }
encode() { base64 | tr -d '\n\r'; }
emit "cwd" "$(printf '%s' "$real_cwd" | encode)"
for name in .nvmrc .node-version package.json; do
  if [ -f "$name" ]; then
    case "$name" in
      package.json) limit=262144 ;;
      *) limit=4096 ;;
    esac
    size=$(wc -c < "$name" 2>/dev/null | tr -d ' \r\n')
    if [ -z "$size" ]; then
      emit "file.$name" "ERROR_READ"
    elif [ "$size" -gt "$limit" ]; then
      emit "file.$name" "ERROR_TOO_LARGE"
    else
      value=$(base64 < "$name" 2>/dev/null | tr -d '\n\r') || value="ERROR_READ"
      [ -n "$value" ] || [ "$size" = "0" ] || value="ERROR_READ"
      emit "file.$name" "$value"
    fi
  fi
done
for name in package-lock.json npm-shrinkwrap.json pnpm-lock.yaml yarn.lock; do
  if [ -f "$name" ]; then emit "lock.$name" "1"; fi
done
[ -x /usr/bin/bash ] && emit "bash.ok" "1"
[ -x /usr/bin/setsid ] && emit "setsid.ok" "1"
case "$shell_kind" in
  bash) [ -x /usr/bin/bash ] && emit "shell.ok" "1" ;;
  zsh) command -v zsh >/dev/null 2>&1 && emit "shell.ok" "1" ;;
  sh) command -v sh >/dev/null 2>&1 && emit "shell.ok" "1" ;;
esac
nvm_ok=0
if [ -s "$nvm_dir/nvm.sh" ]; then
  export NVM_DIR="$nvm_dir"
  set +u
  if . "$NVM_DIR/nvm.sh" --no-use >/dev/null 2>&1; then nvm_ok=1; fi
  set -u
fi
emit "nvm.ok" "$nvm_ok"
emit "nvm.dir" "$(printf '%s' "$nvm_dir" | encode)"
if [ "$nvm_ok" = "1" ]; then
  set +u
  default=$(nvm version default 2>/dev/null | tail -n 1 | tr -d '\r\n ')
  set -u
  case "$default" in
    v[0-9]*) emit "nvm.default" "${default#v}" ;;
  esac
fi
versions=""
if [ -d "$nvm_dir/versions/node" ]; then
  for dir in "$nvm_dir"/versions/node/v*; do
    [ -d "$dir" ] || continue
    name=${dir##*/}
    version=${name#v}
    case "$version" in
      ""|*[!0-9.]*) continue ;;
    esac
    versions="${versions}${version}
"
  done
fi
emit "nvm.installed" "$(printf '%s' "$versions" | encode)"
exit 0
"##;

const WSL_PROBE_SCRIPT: &str = r##"set -u
target=$1
node_bin=$2
pm_token=$3
program_token=$4
program=$5
[ "$node_bin" = "-" ] && node_bin=""
[ "$pm_token" = "-" ] && pm_token=""
[ "$program_token" = "-" ] && program_token=""
case "$target" in
  "~") target=$HOME ;;
  "~/"*) target="$HOME/${target#\~/}" ;;
esac
cd -- "$target" 2>/dev/null || { echo "WSL 工作目录不存在或无法进入：$target" >&2; exit 23; }
emit() { printf '%s=%s\n' "$1" "$2"; }
encode() { base64 | tr -d '\n\r'; }
local_bin=""
if [ -d node_modules/.bin ]; then
  local_bin="$(pwd -P)/node_modules/.bin"
fi
if [ -n "$local_bin" ] && [ -n "$node_bin" ]; then
  PATH="$local_bin:$node_bin:$PATH"
elif [ -n "$local_bin" ]; then
  PATH="$local_bin:$PATH"
elif [ -n "$node_bin" ]; then
  PATH="$node_bin:$PATH"
fi
export PATH
emit "local.bin" "$(printf '%s' "$local_bin" | encode)"
if [ -n "$node_bin" ]; then
  [ -x "$node_bin/node" ] || { echo "所选 Node.js 的 node 可执行文件不存在：$node_bin/node" >&2; exit 32; }
  node_version=$("$node_bin/node" --version 2>/dev/null | head -n 1 | tr -d '\r\n') || { echo "无法执行 $node_bin/node --version" >&2; exit 32; }
  [ -n "$node_version" ] || { echo "无法读取所选 Node.js 的版本" >&2; exit 32; }
  emit "node.version" "$node_version"
fi
pm_path=""
if [ -n "$pm_token" ]; then
  pm_path="$node_bin/$pm_token"
  [ -x "$pm_path" ] || { echo "所选 Node.js 环境未提供包管理器 $pm_token（查找路径：$pm_path）" >&2; exit 33; }
  pm_version=$(cd /tmp && "$pm_path" --version 2>/dev/null | head -n 1 | tr -d '\r\n') || { echo "无法执行包管理器 $pm_token --version" >&2; exit 33; }
  [ -n "$pm_version" ] || { echo "无法读取包管理器 $pm_token 的版本" >&2; exit 33; }
  emit "pm.path" "$(printf '%s' "$pm_path" | encode)"
  emit "pm.version" "$pm_version"
fi
if [ -n "$program_token" ]; then
  program_path="$node_bin/$program_token"
else
  case "$program" in
    */*) program_path=$program ;;
    *) program_path=$(command -v "$program" 2>/dev/null || true) ;;
  esac
fi
if [ -z "$program_path" ]; then
  echo "未找到启动程序「$program」；请填写程序名或完整路径" >&2
  exit 34
fi
case "$program_path" in
  /*) ;;
  *) program_path="$(pwd -P)/$program_path" ;;
esac
[ -x "$program_path" ] || { echo "启动程序不可执行：$program_path" >&2; exit 34; }
emit "program.path" "$(printf '%s' "$program_path" | encode)"
exit 0
"##;

#[derive(Debug)]
struct WindowsNvm {
    installed: Vec<String>,
    default_version: Option<String>,
    version_root: PathBuf,
}

fn windows_system_directory() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn wsl_executable() -> PathBuf {
    let candidate = windows_system_directory().join(r"System32\wsl.exe");
    if candidate.is_file() {
        candidate
    } else {
        PathBuf::from("wsl.exe")
    }
}

fn snippet(text: &str, limit: usize) -> String {
    let text = text.trim();
    let mut result: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        result.push('…');
    }
    result
}

fn decode_wsl_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes.chunks_exact(2).any(|pair| pair[1] == 0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

fn run_wsl_script(
    distro: &str,
    script: &str,
    tag: &str,
    arguments: &[&str],
) -> Result<(i32, String, String), String> {
    let mut command = Command::new(wsl_executable());
    command
        .arg("-d")
        .arg(distro)
        .arg("--exec")
        .arg("/usr/bin/bash")
        .arg("--noprofile")
        .arg("--norc")
        .arg("-c")
        .arg(script)
        .arg(tag);
    for argument in arguments {
        command.arg(argument);
    }
    command.current_dir(windows_system_directory());
    let output = command.output().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            "未找到 wsl.exe，无法执行 WSL 任务".to_string()
        } else {
            format!("无法启动 wsl.exe：{error}")
        }
    })?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        decode_wsl_text(&output.stderr),
    ))
}

fn parse_wsl_output(stdout: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for line in stdout.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((key, value)) = line.split_once('=') {
            if !key.is_empty() {
                values.insert(key.to_string(), value.trim().to_string());
            }
        }
    }
    values
}

fn decode_b64(value: &str, label: &str) -> Result<Vec<u8>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(Vec::new());
    }
    base64::engine::general_purpose::STANDARD
        .decode(value)
        .map_err(|_| format!("WSL 返回的 {label} 不是有效数据"))
}

fn decode_b64_text(value: &str, label: &str) -> Result<String, String> {
    let bytes = decode_b64(value, label)?;
    String::from_utf8(bytes).map_err(|_| format!("{label} 不是有效 UTF-8 文本"))
}

fn strip_bom(text: String) -> String {
    match text.strip_prefix('\u{feff}') {
        Some(stripped) => stripped.to_string(),
        None => text,
    }
}

fn read_optional_project_file(
    dir: &Path,
    name: &str,
    max_bytes: u64,
) -> Result<Option<String>, String> {
    let path = dir.join(name);
    if !path.exists() {
        return Ok(None);
    }
    let metadata =
        std::fs::metadata(&path).map_err(|error| format!("无法读取 {name} 的元数据：{error}"))?;
    if !metadata.is_file() {
        return Err(format!("{name} 不是普通文件"));
    }
    if metadata.len() > max_bytes {
        return Err(format!("{name} 超过大小限制（{} 字节）", max_bytes));
    }
    let bytes = std::fs::read(&path).map_err(|error| format!("无法读取 {name}：{error}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{name} 不是有效的 UTF-8 文本"))?;
    Ok(Some(strip_bom(text)))
}

fn read_windows_project_files(working_dir: &str) -> Result<ProjectFiles, String> {
    let dir = Path::new(working_dir);
    let mut files = ProjectFiles {
        nvmrc: read_optional_project_file(dir, ".nvmrc", MAX_VERSION_FILE_BYTES)?,
        node_version: read_optional_project_file(dir, ".node-version", MAX_VERSION_FILE_BYTES)?,
        package_json: read_optional_project_file(dir, "package.json", MAX_PACKAGE_JSON_BYTES)?,
        lockfiles: Vec::new(),
    };
    for name in [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ] {
        if dir.join(name).is_file() {
            files.lockfiles.push(name.to_string());
        }
    }
    Ok(files)
}

fn validate_windows_working_dir(working_dir: &str) -> Result<String, String> {
    let dir = working_dir.trim();
    let bytes = dir.as_bytes();
    let looks_like_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    if !looks_like_drive || dir.starts_with("\\\\") || dir.starts_with("//") {
        return Err(
            "Windows 任务的工作目录须为本机盘符绝对路径（例如 D:\\Projects\\app）；不支持 UNC 或 \\\\wsl.localhost 网络路径"
                .into(),
        );
    }
    let path = Path::new(dir);
    if !path.is_dir() {
        return Err(format!("Windows 工作目录不存在或不是目录：{dir}"));
    }
    Ok(dir.to_string())
}

fn run_nvm(arguments: &[&str]) -> Result<String, String> {
    let output = Command::new("nvm.exe")
        .args(arguments)
        .current_dir(windows_system_directory())
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "未检测到 nvm-windows（nvm.exe）；请确认 nvm-windows 已安装并在 PATH 中".to_string()
            } else {
                format!("无法运行 nvm.exe {}：{error}", arguments.join(" "))
            }
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = decode_wsl_text(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "nvm.exe {} 失败（退出码 {}）：{}",
            arguments.join(" "),
            output.status.code().unwrap_or(-1),
            snippet(&stderr, 300)
        ));
    }
    Ok(stdout)
}

fn parse_json_output(text: &str, label: &str) -> Result<serde_json::Value, String> {
    let trimmed = text.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Ok(value);
    }
    let start = trimmed.find(['{', '[']);
    let end = trimmed.rfind(['}', ']']);
    if let (Some(start), Some(end)) = (start, end) {
        if start < end {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&trimmed[start..=end]) {
                return Ok(value);
            }
        }
    }
    Err(format!(
        "{label} 返回的不是有效 JSON：{}",
        snippet(trimmed, 200)
    ))
}

fn normalize_version(raw: &str) -> Option<String> {
    let value = raw.trim().trim_start_matches(['v', 'V']);
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn query_windows_nvm() -> Result<WindowsNvm, String> {
    let env_text = run_nvm(&["env", "--json"])?;
    let env_json = parse_json_output(&env_text, "nvm env --json")?;
    let version_root = env_json
        .pointer("/operations/version_root")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            "nvm-windows 未返回有效的版本根目录（operations.version_root）".to_string()
        })?;

    let list_text = run_nvm(&["list", "installed", "--no-limit", "--json"])?;
    let list_json = parse_json_output(&list_text, "nvm list installed --json")?;
    let list = list_json
        .as_array()
        .ok_or_else(|| "nvm list installed --json 未返回数组".to_string())?;
    let mut installed = Vec::new();
    let mut list_default = None;
    for entry in list {
        let Some(version) = entry.get("version").and_then(|value| value.as_str()) else {
            continue;
        };
        let Some(version) = normalize_version(version) else {
            continue;
        };
        if entry.get("installed").and_then(|value| value.as_bool()) == Some(false) {
            continue;
        }
        if entry.get("default").and_then(|value| value.as_bool()) == Some(true) {
            list_default = Some(version.clone());
        }
        if !installed.contains(&version) {
            installed.push(version);
        }
    }

    let mut default_version = None;
    if let Ok(default_text) = run_nvm(&["default", "--json"]) {
        if let Ok(value) = parse_json_output(&default_text, "nvm default --json") {
            if let Some(text) = value.get("default").and_then(|value| value.as_str()) {
                default_version = normalize_version(text);
            }
        }
    }
    if default_version.is_none() {
        default_version = list_default;
    }
    if default_version.is_none() {
        default_version = env_json
            .pointer("/operations/version_active")
            .and_then(|value| value.as_str())
            .and_then(normalize_version);
    }
    Ok(WindowsNvm {
        installed,
        default_version,
        version_root,
    })
}

fn windows_path_extensions() -> Vec<String> {
    let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let mut extensions: Vec<String> = raw
        .split(';')
        .filter_map(|extension| {
            let extension = extension.trim().trim_start_matches('.');
            (!extension.is_empty()).then(|| extension.to_ascii_lowercase())
        })
        .collect();
    if extensions.is_empty() {
        extensions = [".COM", ".EXE", ".BAT", ".CMD"]
            .into_iter()
            .map(|extension| extension.trim_start_matches('.').to_ascii_lowercase())
            .collect();
    }
    extensions
}

fn resolve_candidate(
    candidate: &Path,
    try_extensions: bool,
    extensions: &[String],
) -> Option<PathBuf> {
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    if try_extensions {
        for extension in extensions {
            let mut with_extension = candidate.to_path_buf();
            with_extension.set_extension(extension.trim_start_matches('.'));
            if with_extension.is_file() {
                return Some(with_extension);
            }
        }
    }
    None
}

fn resolve_executable(
    program: &str,
    working_dir: Option<&str>,
    path_prepend: &[PathBuf],
    search_path: bool,
) -> Option<PathBuf> {
    let program = program.trim();
    if program.is_empty() {
        return None;
    }
    let path = Path::new(program);
    let extensions = windows_path_extensions();
    let has_separator = program.contains('\\') || program.contains('/');
    if has_separator {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(dir) = working_dir {
            Path::new(dir).join(path)
        } else {
            return None;
        };
        return resolve_candidate(&candidate, path.extension().is_none(), &extensions);
    }
    for directory in path_prepend {
        if let Some(resolved) = resolve_candidate(&directory.join(program), true, &extensions) {
            return Some(resolved);
        }
    }
    if let Some(dir) = working_dir {
        if let Some(resolved) = resolve_candidate(&Path::new(dir).join(program), true, &extensions)
        {
            return Some(resolved);
        }
    }
    if search_path {
        if let Some(path_var) = std::env::var_os("PATH") {
            for directory in std::env::split_paths(&path_var) {
                if let Some(resolved) =
                    resolve_candidate(&directory.join(program), true, &extensions)
                {
                    return Some(resolved);
                }
            }
        }
    }
    None
}

fn apply_path_prepend(command: &mut Command, path_prepend: &[PathBuf]) {
    if path_prepend.is_empty() {
        return;
    }
    let mut parts: Vec<PathBuf> = path_prepend.to_vec();
    if let Some(current) = std::env::var_os("PATH") {
        parts.extend(std::env::split_paths(&current));
    }
    let joined = std::env::join_paths(parts).unwrap_or_else(|_| {
        std::ffi::OsString::from(
            path_prepend
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(";"),
        )
    });
    command.env("PATH", joined);
}

fn run_tool_version(program: &Path, path_prepend: &[PathBuf]) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .current_dir(windows_system_directory());
    apply_path_prepend(&mut command, path_prepend);
    let output = command
        .output()
        .map_err(|error| format!("无法执行 {} --version：{error}", program.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = decode_wsl_text(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "{} --version 失败（退出码 {}）：{}",
            program.display(),
            output.status.code().unwrap_or(-1),
            snippet(&stderr, 300)
        ));
    }
    let version = stdout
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
        })?;
    Ok(version)
}

fn check_windows_shim_selection(
    package_manager: PackageManager,
    selected_version: &str,
    default_version: Option<&str>,
) -> Result<(), String> {
    if matches!(package_manager, PackageManager::Pnpm | PackageManager::Yarn)
        && default_version != Some(selected_version)
    {
        return Err(format!(
            "Windows nvm-windows 的 {} 全局 shim 固定使用默认 Node.js（{}），无法安全切换到所选 v{}；请改用默认版本、在所选环境内直接提供可执行文件，或改由 WSL 运行该任务",
            package_manager.name(),
            default_version.unwrap_or("未设置"),
            selected_version
        ));
    }
    Ok(())
}

fn prepare_windows_target(project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String> {
    let DevTarget::Windows {
        working_dir,
        shell,
        program,
        args,
    } = &task.target
    else {
        return Err("内部错误：不是 Windows 任务".into());
    };
    let working_dir = validate_windows_working_dir(working_dir)?;
    let files = read_windows_project_files(&working_dir)?;
    let preliminary = resolve_toolchain(&ResolveInput {
        project_node_version: &project.node_version,
        task_node_version: &task.node_version,
        package_manager_policy: task.package_manager,
        program,
        files: &files,
        installed_versions: &[],
        default_version: None,
    });
    let (resolution, nvm) = match preliminary {
        Ok(resolution) => (resolution, None),
        Err(error) if error.contains("没有已安装的 Node.js 版本") => {
            let nvm = query_windows_nvm()
                .map_err(|error| format!("Windows nvm-windows 工具链不可用：{error}"))?;
            let resolution = resolve_toolchain(&ResolveInput {
                project_node_version: &project.node_version,
                task_node_version: &task.node_version,
                package_manager_policy: task.package_manager,
                program,
                files: &files,
                installed_versions: &nvm.installed,
                default_version: nvm.default_version.as_deref(),
            })
            .map_err(|error| format!("Node.js 工具链解析失败：{error}"))?;
            (resolution, Some(nvm))
        }
        Err(error) => return Err(format!("工具链解析失败：{error}")),
    };

    let mut path_prepend: Vec<PathBuf> = Vec::new();
    let local_bin = Path::new(&working_dir).join("node_modules").join(".bin");
    if local_bin.is_dir() {
        path_prepend.push(local_bin);
    }
    let mut node_dir = None;
    if let Some(node) = &resolution.node {
        let nvm = nvm
            .as_ref()
            .ok_or_else(|| "内部错误：缺少 nvm-windows 信息".to_string())?;
        let versioned = nvm.version_root.join(format!("v{}", node.version));
        let plain = nvm.version_root.join(&node.version);
        let dir = if versioned.is_dir() {
            versioned
        } else if plain.is_dir() {
            plain
        } else {
            return Err(format!(
                "未找到 Node.js v{} 的安装目录（版本根目录：{}）",
                node.version,
                nvm.version_root.display()
            ));
        };
        let node_exe = dir.join("node.exe");
        if !node_exe.is_file() {
            return Err(format!(
                "Node.js v{} 安装目录缺少 node.exe：{}",
                node.version,
                dir.display()
            ));
        }
        path_prepend.push(dir.clone());
        node_dir = Some(dir);
    }

    let mut package_manager_path: Option<PathBuf> = None;
    let mut package_manager_version: Option<String> = None;
    let program_token = program_manager_token(program);
    if resolution.package_manager_required {
        let package_manager = resolution
            .package_manager
            .as_ref()
            .ok_or_else(|| "内部错误：缺少包管理器解析结果".to_string())?;
        let node_dir = node_dir
            .as_ref()
            .ok_or_else(|| "内部错误：包管理器需要 Node.js 环境".to_string())?;
        let path = match package_manager.kind {
            PackageManager::Npm => {
                let npm_exe = node_dir.join("npm.cmd");
                if !npm_exe.is_file() {
                    return Err(format!(
                        "所选 Node.js v{} 环境未提供 npm（查找路径：{}）",
                        resolution
                            .node
                            .as_ref()
                            .map(|node| node.version.as_str())
                            .unwrap_or("?"),
                        npm_exe.display()
                    ));
                }
                npm_exe
            }
            PackageManager::Pnpm | PackageManager::Yarn => {
                let default_version = nvm.as_ref().and_then(|nvm| nvm.default_version.as_deref());
                let selected_version = resolution
                    .node
                    .as_ref()
                    .map(|node| node.version.as_str())
                    .unwrap_or_default();
                check_windows_shim_selection(
                    package_manager.kind,
                    selected_version,
                    default_version,
                )?;
                resolve_executable(package_manager.kind.name(), None, &[], true).ok_or_else(
                    || {
                        format!(
                            "PATH 中未找到 {} 可执行文件（nvm-windows shim）",
                            package_manager.kind.name()
                        )
                    },
                )?
            }
        };
        let version = run_tool_version(&path, &path_prepend)?;
        package_manager_path = Some(path);
        package_manager_version = Some(version);
    }
    if let Some((_, token)) = &program_token {
        let is_pm_token = matches!(token.as_str(), "npm" | "npx" | "pnpm" | "pnpx" | "yarn");
        if is_pm_token && package_manager_path.is_none() {
            // Resolution requires a package manager for these program tokens; reaching
            // here means the resolver changed its contract.
            return Err(format!("启动程序 {token} 缺少包管理器解析结果"));
        }
    }

    let resolved_program = if let Some((kind, token)) = &program_token {
        let node_dir = node_dir
            .as_ref()
            .ok_or_else(|| "内部错误：包管理器程序需要 Node.js 环境".to_string())?;
        match kind {
            PackageManager::Npm => {
                let candidate = node_dir.join(format!("{token}.cmd"));
                if !candidate.is_file() {
                    return Err(format!(
                        "所选 Node.js 环境未提供 {token}：{}",
                        candidate.display()
                    ));
                }
                candidate
            }
            PackageManager::Pnpm | PackageManager::Yarn => {
                let canonical = package_manager_path
                    .clone()
                    .ok_or_else(|| "内部错误：缺少包管理器路径".to_string())?;
                if token == kind.name() {
                    canonical
                } else {
                    resolve_executable(token, None, &[], true)
                        .ok_or_else(|| format!("PATH 中未找到 {token}（nvm-windows shim）"))?
                }
            }
        }
    } else {
        resolve_executable(program, Some(&working_dir), &path_prepend, true).ok_or_else(|| {
            format!("未找到启动程序「{program}」；请填写程序名或完整路径，并确认已在所选环境中安装")
        })?
    };
    let summary = toolchain_summary(
        &resolution,
        None,
        package_manager_version.as_deref(),
        &resolved_program,
    );
    Ok(PreparedLaunch {
        kind: PreparedLaunchKind::Windows(ProcessSpec {
            program: resolved_program.to_string_lossy().into_owned(),
            args: args.clone(),
            working_dir,
            shell: *shell,
            path_prepend,
        }),
        summary,
    })
}

fn prepare_wsl_target(project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String> {
    match crate::dev_daemon::resolve_wsl(project, task) {
        Ok((spec, summary)) => Ok(PreparedLaunch {
            kind: PreparedLaunchKind::Wsl(spec),
            summary,
        }),
        Err(crate::dev_daemon::DaemonSpawnError::Unavailable(error)) => {
            if std::env::var("BACKSWITCH_REQUIRE_DAEMON").as_deref() == Ok("1") {
                return Err(format!("WSL dev-helper daemon 不可用：{error}"));
            }
            prepare_wsl_target_legacy(project, task)
        }
        Err(crate::dev_daemon::DaemonSpawnError::Failed(error)) => Err(error),
    }
}

fn prepare_wsl_target_legacy(
    project: &DevProject,
    task: &DevTask,
) -> Result<PreparedLaunch, String> {
    let DevTarget::Wsl {
        distro,
        working_dir,
        shell,
        nvm_dir,
        program,
        args,
    } = &task.target
    else {
        return Err("内部错误：不是 WSL 任务".into());
    };
    let distro = distro.trim();
    let shell_name = match shell {
        WslShell::Bash => "bash",
        WslShell::Zsh => "zsh",
        WslShell::Sh => "sh",
    };
    let nvm_dir = nvm_dir
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("~/.nvm");
    let (code, stdout, stderr) = run_wsl_script(
        distro,
        WSL_PREFLIGHT_SCRIPT,
        "backswitch-preflight",
        &[working_dir, nvm_dir, shell_name],
    )
    .map_err(|error| format!("WSL 发行版「{distro}」预检失败：{error}"))?;
    if code != 0 {
        let detail = snippet(&stderr, 500);
        return Err(format!(
            "WSL 发行版「{distro}」预检失败（退出码 {code}）{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    let values = parse_wsl_output(&stdout);
    if values.get("bash.ok").map(String::as_str) != Some("1")
        || values.get("setsid.ok").map(String::as_str) != Some("1")
    {
        return Err(format!(
            "WSL 发行版「{distro}」缺少 /usr/bin/bash 或 /usr/bin/setsid，无法管理任务进程组"
        ));
    }
    if values.get("shell.ok").map(String::as_str) != Some("1") {
        return Err(format!(
            "WSL 发行版「{distro}」未提供所选 Shell「{shell_name}」；请安装或改用其他 Shell"
        ));
    }
    let real_cwd = decode_b64_text(
        values.get("cwd").map(String::as_str).unwrap_or_default(),
        "工作目录",
    )?;
    if real_cwd.trim().is_empty() {
        return Err(format!("WSL 发行版「{distro}」没有返回有效的工作目录"));
    }

    let mut files = ProjectFiles::default();
    for (key, file_name, slot) in [
        ("file..nvmrc", ".nvmrc", 0usize),
        ("file..node-version", ".node-version", 1usize),
        ("file.package.json", "package.json", 2usize),
    ] {
        let Some(value) = values.get(key) else {
            continue;
        };
        if value == "ERROR_TOO_LARGE" {
            return Err(format!("WSL 项目中的 {file_name} 超过大小限制"));
        }
        if value == "ERROR_READ" {
            return Err(format!("WSL 项目中的 {file_name} 无法读取"));
        }
        let text = decode_b64_text(value, file_name)?;
        let text = strip_bom(text);
        match slot {
            0 => files.nvmrc = Some(text),
            1 => files.node_version = Some(text),
            _ => files.package_json = Some(text),
        }
    }
    for name in [
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
    ] {
        if values.contains_key(&format!("lock.{name}")) {
            files.lockfiles.push(name.to_string());
        }
    }
    let nvm_ok = values.get("nvm.ok").map(String::as_str) == Some("1");
    let nvm_display = decode_b64_text(
        values
            .get("nvm.dir")
            .map(String::as_str)
            .unwrap_or_default(),
        "NVM_DIR",
    )
    .unwrap_or_else(|_| nvm_dir.to_string());
    let installed: Vec<String> = decode_b64_text(
        values
            .get("nvm.installed")
            .map(String::as_str)
            .unwrap_or_default(),
        "Node.js 版本列表",
    )?
    .lines()
    .map(|line| line.trim().trim_matches(['v', 'V']))
    .filter(|line| !line.is_empty())
    .map(str::to_string)
    .collect();
    let default_version = values.get("nvm.default").cloned();

    let preliminary = resolve_toolchain(&ResolveInput {
        project_node_version: &project.node_version,
        task_node_version: &task.node_version,
        package_manager_policy: task.package_manager,
        program,
        files: &files,
        installed_versions: &[],
        default_version: None,
    });
    let resolution = match preliminary {
        Ok(resolution) => resolution,
        Err(error) if error.contains("没有已安装的 Node.js 版本") => {
            if !nvm_ok {
                return Err(format!(
                    "WSL 发行版「{distro}」的 NVM_DIR（{nvm_display}）未找到 nvm.sh；请安装 nvm 或在任务中设置正确的 NVM_DIR"
                ));
            }
            resolve_toolchain(&ResolveInput {
                project_node_version: &project.node_version,
                task_node_version: &task.node_version,
                package_manager_policy: task.package_manager,
                program,
                files: &files,
                installed_versions: &installed,
                default_version: default_version.as_deref(),
            })
            .map_err(|error| format!("Node.js 工具链解析失败：{error}"))?
        }
        Err(error) => return Err(format!("工具链解析失败：{error}")),
    };

    let node_bin = resolution.node.as_ref().map(|node| {
        format!(
            "{}/versions/node/v{}/bin",
            nvm_display.trim_end_matches('/'),
            node.version
        )
    });
    let package_manager_required = resolution.package_manager_required;
    let pm_token = if package_manager_required {
        resolution
            .package_manager
            .as_ref()
            .map(|package_manager| package_manager.kind.name().to_string())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let program_token = program_manager_token(program).map(|(_, token)| token);
    let node_bin_arg = node_bin.as_deref().unwrap_or("-");
    let pm_token_arg = if pm_token.is_empty() { "-" } else { &pm_token };
    let program_token_arg = program_token.as_deref().unwrap_or("-");
    let (probe_code, probe_stdout, probe_stderr) = run_wsl_script(
        distro,
        WSL_PROBE_SCRIPT,
        "backswitch-probe",
        &[
            working_dir,
            node_bin_arg,
            pm_token_arg,
            program_token_arg,
            program,
        ],
    )
    .map_err(|error| format!("WSL 发行版「{distro}」启动前检查失败：{error}"))?;
    if probe_code != 0 {
        let detail = snippet(&probe_stderr, 500);
        return Err(format!(
            "WSL 发行版「{distro}」启动前检查失败（退出码 {probe_code}）{}",
            if detail.is_empty() {
                String::new()
            } else {
                format!("：{detail}")
            }
        ));
    }
    let probe = parse_wsl_output(&probe_stdout);
    if let Some(node) = &resolution.node {
        let actual = probe
            .get("node.version")
            .map(|value| value.trim().trim_start_matches(['v', 'V']))
            .unwrap_or_default();
        if actual != node.version {
            return Err(format!(
                "WSL 环境中的 Node.js v{} 可执行文件实际版本为 {}（{}），安装目录可能不一致",
                node.version,
                if actual.is_empty() { "未知" } else { actual },
                node_bin.as_deref().unwrap_or_default()
            ));
        }
    }
    let program_path = decode_b64_text(
        probe
            .get("program.path")
            .map(String::as_str)
            .unwrap_or_default(),
        "启动程序路径",
    )?;
    if program_path.trim().is_empty() {
        return Err("WSL 启动前检查未返回启动程序路径".into());
    }
    let local_bin = decode_b64_text(
        probe
            .get("local.bin")
            .map(String::as_str)
            .unwrap_or_default(),
        "本地命令目录",
    )?;
    let package_manager_version = if package_manager_required {
        Some(
            probe
                .get("pm.version")
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| "WSL 启动前检查未返回包管理器版本".to_string())?,
        )
    } else {
        None
    };
    if package_manager_required {
        let _ = decode_b64_text(
            probe.get("pm.path").map(String::as_str).unwrap_or_default(),
            "包管理器路径",
        )?;
    }

    let summary = toolchain_summary(
        &resolution,
        Some(&format!("WSL {distro}")),
        package_manager_version.as_deref(),
        Path::new(&program_path),
    );
    let _ = real_cwd;
    Ok(PreparedLaunch {
        kind: PreparedLaunchKind::Wsl(WslProcessSpec {
            project_id: project.id.clone(),
            task_id: task.id.clone(),
            distro: distro.to_string(),
            working_dir: working_dir.trim().to_string(),
            shell: *shell,
            node_bin_dir: node_bin,
            local_bin_dir: (!local_bin.trim().is_empty()).then_some(local_bin),
            program: program_path,
            args: args.clone(),
        }),
        summary,
    })
}

pub(super) fn prepare_launch(
    project: &DevProject,
    task: &DevTask,
) -> Result<PreparedLaunch, String> {
    match &task.target {
        DevTarget::Windows { .. } => prepare_windows_target(project, task),
        DevTarget::Wsl { .. } => prepare_wsl_target(project, task),
    }
}

#[cfg(test)]
pub(crate) fn pnpm_available_for_test() -> bool {
    resolve_executable("pnpm", None, &[], true).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_npm_can_switch_but_pnpm_and_yarn_shims_require_default_version() {
        assert_eq!(
            check_windows_shim_selection(PackageManager::Npm, "18.20.8", Some("24.22.2")),
            Ok(())
        );
        assert_eq!(
            check_windows_shim_selection(PackageManager::Pnpm, "24.22.2", Some("24.22.2")),
            Ok(())
        );
        assert_eq!(
            check_windows_shim_selection(PackageManager::Yarn, "24.22.2", Some("24.22.2")),
            Ok(())
        );
        for package_manager in [PackageManager::Pnpm, PackageManager::Yarn] {
            let error = check_windows_shim_selection(package_manager, "18.20.8", Some("24.22.2"))
                .unwrap_err();
            assert!(error.contains("固定使用默认 Node.js"), "{error}");
            assert!(error.contains("18.20.8"), "{error}");
            let error = check_windows_shim_selection(package_manager, "24.22.2", None).unwrap_err();
            assert!(error.contains("未设置"), "{error}");
        }
    }
}
