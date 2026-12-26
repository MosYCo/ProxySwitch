use crate::dev::{DevProject, DevTask};
use crate::dev_runtime::{ProcessSpec, WslProcessSpec};
pub use backswitch_dev_toolchain::*;

#[derive(Debug, Clone)]
pub enum PreparedLaunchKind {
    Windows(ProcessSpec),
    Wsl(WslProcessSpec),
}

#[derive(Debug, Clone)]
pub struct PreparedLaunch {
    pub kind: PreparedLaunchKind,
    pub summary: String,
}

#[cfg(windows)]
#[path = "dev_tools_windows.rs"]
mod platform;

#[cfg(windows)]
pub fn prepare_launch(project: &DevProject, task: &DevTask) -> Result<PreparedLaunch, String> {
    platform::prepare_launch(project, task)
}

#[cfg(all(test, windows))]
pub(crate) fn pnpm_available_for_test() -> bool {
    platform::pnpm_available_for_test()
}

#[cfg(not(windows))]
pub fn prepare_launch(_project: &DevProject, _task: &DevTask) -> Result<PreparedLaunch, String> {
    Err("当前平台尚未接入开发任务工具链预检；请在 Windows 版本中运行".into())
}
