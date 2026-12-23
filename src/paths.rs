use std::path::{Path, PathBuf};

pub const APP_ID: &str = "com.backswitch.desktop";
pub const PRODUCT_NAME: &str = "BackSwitch";

#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    pub log_dir: PathBuf,
    pub download_dir: PathBuf,
}

impl Paths {
    pub fn platform() -> Self {
        let home = dirs::home_dir().unwrap_or_else(std::env::temp_dir);
        let config_dir = dirs::config_dir()
            .unwrap_or_else(|| home.join(".config"))
            .join(APP_ID);
        let log_dir = if cfg!(target_os = "macos") {
            home.join("Library/Logs").join(APP_ID)
        } else if cfg!(windows) {
            dirs::data_local_dir()
                .unwrap_or_else(|| home.join("AppData/Local"))
                .join(APP_ID)
                .join("logs")
        } else {
            dirs::data_local_dir()
                .unwrap_or_else(|| home.join(".local/share"))
                .join(APP_ID)
                .join("logs")
        };
        let download_dir = dirs::download_dir().unwrap_or_else(|| home.join("Downloads"));
        Self {
            config_dir,
            log_dir,
            download_dir,
        }
    }

    pub fn custom(
        config_dir: impl Into<PathBuf>,
        log_dir: impl Into<PathBuf>,
        download_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            config_dir: config_dir.into(),
            log_dir: log_dir.into(),
            download_dir: download_dir.into(),
        }
    }
}

pub fn target_triple() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        (os, arch) => {
            let _ = (os, arch);
            "unknown"
        }
    }
}

/// Finds the Caddy binary: first beside the application executable (packaged
/// builds ship `caddy[.exe]` there), then next to the executable with the
/// target-triple suffix, then the development `binaries/` directory.
pub fn caddy_binary() -> PathBuf {
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let triple = target_triple();
    let plain = format!("caddy{suffix}");
    let suffixed = format!("caddy-{triple}{suffix}");
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    if let Some(dir) = &exe_dir {
        for name in [&plain, &suffixed] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("binaries")
        .join(&suffixed);
    if dev.is_file() {
        return dev;
    }
    exe_dir.map(|dir| dir.join(&plain)).unwrap_or(dev)
}
