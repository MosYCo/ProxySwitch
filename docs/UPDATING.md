# 应用更新

## 在应用中更新

侧栏的“应用更新”显示当前版本、最近检查时间与新版本的中文更新内容。默认在启动 5 秒后检查一次，之后每 6 小时检查；可关闭自动检查，随时手动检查。检查失败不会阻止代理运行，发现更新时会显示通知和侧栏标记。

点击“下载更新”后可关闭更新窗口，代理继续运行。下载完成并通过签名校验后，点击“安装更新”并确认，应用才会备份配置、停止自己托管的 Caddy，并执行更新。重启后按“启动与退出”设置决定是否启动 Caddy。安装失败时会尝试恢复更新前正在运行的托管代理，可重试安装。

| 安装方式 | 更新方式 |
| --- | --- |
| Windows NSIS EXE | 应用内下载、校验并运行安装程序（`/S` 静默安装），完成后重新打开应用 |
| macOS Apple Silicon / Intel | 应用内下载 `.app.tar.gz` 并替换应用包，再重启 |
| Linux AppImage | 应用内下载、替换 AppImage 并重启；文件及所在目录需可写 |
| Linux DEB / RPM | 检查和提示新版本，通过发布页下载对应安装包后手动安装 |
| 开发模式 | 不检查、不下载安装更新 |

同一应用标识内的后续更新保留本机项目、环境与偏好，安装前自动创建配置备份；从 0.1.x 或 0.2.1 等旧标识版本升级到 0.2.2 时不适用，见下文「0.2.2 命名与数据目录变更」。首次加入更新功能以前的安装版需要手动安装一次新版本，之后才支持应用内更新。应用只跟随 GitHub 的最新正式 Release，不跟随草稿和预发布版本，也不会自动安装或降级。

Windows 覆盖安装时，NSIS 安装程序会结束正在运行的 BackSwitch，并停止安装目录中的 Caddy 后替换文件；其他目录下的外部 Caddy 不会因此停止。应用内安装也会等待托管 Caddy 的退出确认；停止失败或超时会中止安装并显示错误。若使用尚未包含此处理的旧安装包，请先从托盘菜单退出旧应用，再运行安装包；仅关闭主窗口可能只是隐藏到托盘。

macOS 当前使用 ad hoc 签名，尚未配置 Developer ID 和 Apple 公证；应用内更新签名用于验证更新来源，不能代替系统代码签名。各平台实际安装、权限与重启过程仍需在对应系统进行发布验证。

## 0.2.2 命名与数据目录变更

从 0.2.2 起，产品与内部标识统一为 BackSwitch：应用标识为 `com.backswitch.desktop`，Rust 包与可执行文件名为 `backswitch`，Windows 自启注册表值为 `BackSwitch`。此变更不迁移旧版数据，升级前请先处理旧配置：

1. 在旧版「设置 → 数据与备份」导出配置，或复制旧配置目录：
   - Windows：`%APPDATA%\com.caddy-proxy-tools.desktop`
   - macOS：`~/Library/Application Support/com.caddy-proxy-tools.desktop`
   - Linux：`~/.config/com.caddy-proxy-tools.desktop`
2. 安装 0.2.2 后，在新版本中导入配置，并在「启动与退出」重新选择是否开机自启。新版本的数据目录为 `com.backswitch.desktop`，位置与旧目录相同。
3. 旧版本会保留自己的配置与 Windows 自启项；确认新版本工作正常后，可卸载旧版本并删除旧目录。

应用内更新仍可下载并启动 0.2.2 安装程序，但安装器会将其视为新的应用标识：Windows 上可能与旧版本并存，macOS 会替换应用包，两者都不会把旧目录的数据带入新版本。

## 发布端配置

更新清单固定读取：

```text
https://github.com/MosYCo/ProxySwitch/releases/latest/download/latest.json
```

应用使用内置 Rust 更新器（`src/updater.rs`）完成检查、下载、签名校验与安装；不再依赖 Tauri 运行时或 WebView。更新公钥保存在 `src/updater.rs` 的 `UPDATER_PUBLIC_KEY` 与 `tools/xtask/src/updater_artifacts.rs` 的 `UPDATER_PUBLIC_KEY`；发布打包工具通过仓库内的 `tools/signer` 为更新包生成 minisign 兼容的 `.sig` 文件。

发布仓库需配置 Actions Secrets（同时兼容旧的 `TAURI_SIGNING_*` 名称）：

- `BACKSWITCH_SIGNING_PRIVATE_KEY`（兼容 `TAURI_SIGNING_PRIVATE_KEY`）：签名私钥的 base64 文本（与 Tauri 生成的 `.key` 文件内容格式相同）。
- `BACKSWITCH_SIGNING_PRIVATE_KEY_PASSWORD`（兼容 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`）：对应的私钥密码；无密码时留空。

首次配置可在本地生成符合 minisign/rsign 格式的密钥（例如使用已安装的 `tauri signer generate -w <安全目录>/backswitch.key`，或 `minisign` 工具），将 `.pub` 文件中的完整公钥字符串保存到仓库配置，再将 `.key` 文件内容与密码保存到 Secrets。私钥只用于签名，不可提交到源码或发布附件。已配置的项目应复用同一密钥；丢失或随意替换私钥会导致已安装应用无法验证后续更新。请将私钥与密码分别备份到安全位置，保留公钥。

本地打包时在当前 shell 会话设置密钥，不要写入源码或命令日志：

```powershell
$env:BACKSWITCH_SIGNING_PRIVATE_KEY = Get-Content -Raw '<安全目录>\backswitch.key'
$env:BACKSWITCH_SIGNING_PRIVATE_KEY_PASSWORD = Get-Content -Raw '<安全目录>\password.txt'
cargo xtask release package
```

发布前仍需同步 `Cargo.toml`、`Cargo.lock` 的版本号和中文更新日志。推送版本标签后，Release workflow 先执行版本、标签来源与公开内容的轻量校验，不再重复完整平台 CI，再按构建目标清单（当前为 Windows x64 与 Linux x64）构建原生目标，收集：

- Windows NSIS EXE 及 `.sig`。
- Linux AppImage 及 `.sig`，以及 DEB、RPM（手动安装）。
- 合并所有平台后的 `latest.json`，以及包含上述附件的 `SHA256SUMS.txt`。

macOS 13 及以上的源码与打包实现保留；因 GitHub Actions 托管 macOS 运行器持续排队，macOS 目标暂时从构建矩阵、自动 CI 与 Release 移除，当前自动生成的 `latest.json` 只包含 Windows 与 Linux 更新项。

本地每个平台目录也生成只包含当前平台的 `latest.json`；完整 Release 使用合并后的清单。本地只选择 DEB / RPM 时不生成 AppImage 更新条目。发布汇总会验证各文件哈希、更新包的 minisign 文件签名与可信注释、公钥匹配、平台齐全、更新说明一致及下载 URL 对应实际附件名；缺少密钥、签名或任意平台会阻止发布。先上传为草稿，全部附件上传完成并校验名称、大小及 GitHub 返回的摘要后才公开 Release，检查失败则保留草稿。已有版本产物不覆盖。

普通 CI 只运行检查与回归，不需要私钥，也不生成安装包。测试通过本地签名样本和模拟更新流程验证校验、重试与安装确认，不会安装更新或关闭正在运行的应用。端到端升级需要在隔离环境中，使用同一公钥的两个正式版本完成；确认配置保留、托管进程退出和新版本重新启动。

Fork 仓库发布前需生成自己的密钥，并同步更新 `src/updater.rs` 的 `RELEASE_PAGE`、`UPDATE_MANIFEST` 与 `UPDATER_PUBLIC_KEY`，以及 `tools/xtask/src/updater_artifacts.rs` 的公钥、下载地址和 `tools/xtask/src/package_release.rs` 中的包名；安装包签名与路径校验也需按新仓库调整。
