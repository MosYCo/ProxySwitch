use backswitch_dev_toolchain::ports::scan_local_ports;
use backswitch_dev_toolchain::scan::{
    detect_local_environment, scan_root_cached, LocalScanFs, ScanOptions, ScanRootResult,
};
use std::io::Read;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
mod daemon;
#[cfg(unix)]
mod resolve;

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == flag)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn expand_tilde(path: &str) -> String {
    if path == "~" || path.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            if path == "~" {
                return home;
            }
            return format!(
                "{}/{}",
                home.trim_end_matches('/'),
                path.trim_start_matches("~/")
            );
        }
    }
    path.to_string()
}

fn run_scan_root(args: &[String]) -> Result<(), String> {
    let root = arg_value(args, "--root").ok_or("缺少 --root 参数")?;
    if root.trim().is_empty() || root.chars().any(|ch| ch.is_control()) {
        return Err("--root 路径无效".into());
    }
    let depth = arg_value(args, "--depth")
        .map(|value| value.parse::<u8>().map_err(|_| "--depth 无效".to_string()))
        .transpose()?
        .unwrap_or(4);
    let max_entries = arg_value(args, "--max-entries")
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|_| "--max-entries 无效".to_string())
        })
        .transpose()?
        .unwrap_or(backswitch_dev_toolchain::scan::DEFAULT_MAX_ENTRIES);
    let max_candidates = arg_value(args, "--max-candidates")
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|_| "--max-candidates 无效".to_string())
        })
        .transpose()?
        .unwrap_or(backswitch_dev_toolchain::scan::DEFAULT_MAX_CANDIDATES);
    let windows_paths = arg_value(args, "--windows-paths").as_deref() == Some("1");
    let previous = if args.iter().any(|arg| arg == "--previous-stdin") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| format!("读取上一次扫描缓存失败：{error}"))?;
        if text.trim().is_empty() {
            None
        } else {
            Some(
                serde_json::from_str::<ScanRootResult>(&text)
                    .map_err(|error| format!("解析上一次扫描缓存失败：{error}"))?,
            )
        }
    } else {
        None
    };
    let root = expand_tilde(&root);
    let options = ScanOptions {
        max_depth: depth,
        max_entries,
        max_candidates,
        windows_paths,
    };
    let result = scan_root_cached(&LocalScanFs, &root, &options, &|| false, previous.as_ref())?;
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|error| format!("编码扫描结果失败：{error}"))?
    );
    Ok(())
}

fn run_scan_env() -> Result<(), String> {
    let report = detect_local_environment(now_unix_ms());
    println!(
        "{}",
        serde_json::to_string(&report).map_err(|error| format!("编码环境探测结果失败：{error}"))?
    );
    Ok(())
}

fn cli_error(message: impl std::fmt::Display) -> ! {
    eprintln!("backswitch-dev-helper: {message}");
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--version" | "-V" | "version"))
    {
        println!(
            "backswitch-dev-helper {} protocol {}",
            env!("CARGO_PKG_VERSION"),
            backswitch_dev_protocol::PROTOCOL_VERSION
        );
        return;
    }
    if args.first().map(String::as_str) == Some("scan-root") {
        if let Err(error) = run_scan_root(&args[1..]) {
            cli_error(error);
        }
        return;
    }
    if args.first().map(String::as_str) == Some("scan-env") {
        if let Err(error) = run_scan_env() {
            cli_error(error);
        }
        return;
    }
    if args.first().map(String::as_str) == Some("port-list") {
        match scan_local_ports() {
            Ok(entries) => match serde_json::to_string(&entries) {
                Ok(text) => println!("{text}"),
                Err(error) => cli_error(format!("编码端口列表失败：{error}")),
            },
            Err(error) => cli_error(error),
        }
        return;
    }
    #[cfg(unix)]
    {
        if let Err(error) = daemon::run_cli() {
            eprintln!("backswitch-dev-helper: {error}");
            std::process::exit(1);
        }
    }
    #[cfg(not(unix))]
    {
        eprintln!("backswitch-dev-helper is only available on Linux/WSL");
        std::process::exit(1);
    }
}
