<p align="center"><img src="assets/icons/app-icon.svg" width="96" alt="BackSwitch" /></p>

<h1 align="center">BackSwitch</h1>

<p align="center"><strong>固定入口，随时切换后端环境。</strong></p>

<p align="center">面向前端开发的本地代理与环境切换工具</p>

<p align="center">
  <a href="../../releases/latest">下载安装包</a> ·
  <a href="docs/USAGE.md">使用说明</a> ·
  <a href="CHANGELOG.md">更新日志</a> ·
  <a href="CONTRIBUTING.md">参与贡献</a>
</p>

前端只配置一个固定的本地代理入口，就能在开发、测试、预发布和生产后端之间切换，无需修改前端地址或重启开发服务。请求记录、代理状态与引擎日志集中在同一个原生桌面应用里，当前使用 Caddy 作为代理引擎，界面由 CPUI 原生 Rust 渲染。

## 为什么用 BackSwitch

- **入口稳定**：每个项目一个固定地址，切换环境不影响前端配置。
- **切换即时生效**：新请求立即走所选后端；WebSocket、SSE 等长连接重连后进入新环境。
- **多项目协作**：共用端口时按路径分流，支持自定义匹配前缀与转发路径。
- **问题可查**：按项目查看请求方法、原始路径、转发后端、状态码和耗时，快速定位异常与慢请求。

## 功能

**项目与环境**

- 按项目管理本地入口和多个后端环境，单独启停需要的项目。
- 环境可设置图标或 Emoji，当前环境与「已选择 · 待生效」状态清晰可见。
- 健康检查、超时、Host、请求 / 响应 Header 等参数按全局、项目、环境逐层继承。

**请求与日志**

- 请求记录按项目、关键词和异常请求筛选，历史记录保留请求发生时所属的项目。
- 分别查看软件事件与 Caddy 运行日志，收起例行信息、合并重复记录并保留原始详情。
- 查询参数按设置脱敏后再展示和落盘；清空面板不影响磁盘日志。

**引擎与更新**

- 安装包内置 Caddy 2.11.4，无需单独安装；可启动、停止和重启，并管理外部实例的边界行为。
- 自动检查正式版本，查看中文更新说明并下载；签名校验通过后由你确认安装。
- 支持浅色、深色与跟随系统主题，记住侧栏展开状态。

**配置与恢复**

- 项目、环境与偏好保存为 JSON，写入前创建备份，可在「数据与备份」中导入、导出与恢复。
- 可从 [`examples/projects.json`](examples/projects.json) 导入示例项目，默认停用，配置好本地服务后再启用。

## 快速上手

1. 启动应用并创建项目，设置监听端口，例如 `8080`。
2. 添加环境，将后端填为已运行服务的地址，例如 `http://127.0.0.1:3000`。
3. 启用项目并启动 Caddy，使用界面显示的完整代理入口访问服务。
4. 在项目中切换环境，或到「运行日志 → 请求记录」查看转发结果。

共用端口时，为所有相关项目开启路径前缀，例如 `http://localhost:8080/myapp/`。

## 安装

自动发布的安装包可在 [Releases](../../releases/latest) 下载，使用同页的 `SHA256SUMS.txt` 核对文件完整性。

| 平台 | 架构 | 安装包 |
| --- | --- | --- |
| Windows 10 及以上 | x64 | NSIS 安装程序（EXE） |
| Linux（glibc 2.28 及以上） | x64 | AppImage、DEB、RPM |

- Windows 已完成本地运行验证；登录自启目前仅支持 Windows。
- Linux 已通过 GitHub Actions 原生检查并生成安装包，仍需实际安装验证。
- macOS 13 及以上的源码与 CPUI 运行时支持保留，但受 GitHub Actions 托管 macOS 运行器持续排队影响，macOS 目标暂时从构建矩阵、自动 CI 与 Release 中移除；重新加入构建目标清单后可恢复打包。macOS 打包使用 ad hoc 签名，未配置 Apple Developer ID 签名与公证。
- 从旧版本升级前请先在旧版导出配置，升级后在新版导入，并按需重新开启自启；详见 [应用更新](docs/UPDATING.md)。

## 数据与备份

配置文件为系统应用数据目录下的 `config.json`：

| 平台 | 路径 |
| --- | --- |
| Windows | `%APPDATA%\com.backswitch.desktop\config.json` |
| macOS | `~/Library/Application Support/com.backswitch.desktop/config.json` |
| Linux | `~/.config/com.backswitch.desktop/config.json` |

自动备份位于同目录的 `backups/`，默认保留最近 10 份，可在「设置 → 数据与备份」查看和复制路径。用户配置、备份和日志不随源码上传。

## 从源码运行

安装 Rustup 并准备仓库固定的工具链 **Rust 1.96.1**；构建、下载、打包、发布与许可证工具均位于仓库内，通过 `cargo xtask` 调用。窗口与托盘需要系统桌面环境，Linux 需要 Wayland 或 X11 运行库（`libxkbcommon`、`libwayland-client`、`libx11`、`libfontconfig`、`libdbus` 等）。

```sh
cargo xtask download-caddy
cargo run --locked
```

`cargo xtask download-caddy` 固定 Caddy **2.11.4**，核对官方 SHA-512、固定归档 SHA-256 和二进制 SHA-256；缓存可离线复用。`cargo run --locked` 直接运行原生 CPUI 桌面应用。完整环境、检查命令与升级步骤见 [开发文档](docs/DEVELOPMENT.md)。

仓库默认分支为 `master`，用于稳定版本与发布；日常开发从 `develop` 创建短期分支，贡献 PR 面向 `develop`。

## 测试与打包

```sh
cargo test --workspace --locked
cargo build --locked
cargo fmt --all --check
cargo xtask licenses
cargo xtask check-public --history
```

打包前会检查版本、更新日志与签名私钥，并生成依赖许可声明，产物整理到 `artifacts/<版本>/<平台>/`，包含平台安装包、中文更新日志、许可证与 SHA-256 文件；已有平台的发布目录不会被覆盖。

需要安装包时明确执行 `cargo xtask release package`。默认选择当前主机对应的目标和格式，可用 `--target` 与 `--bundles` 指定；打包环境需要 NSIS（Windows）、`dpkg-deb` 与 `rpmbuild`（Linux）、`codesign` 与 `hdiutil`（macOS），AppImage 工具会在需要时下载并校验固定版本。更新签名需要仓库 Secrets 中的签名私钥，配置与验证见 [应用更新](docs/UPDATING.md)。

GitHub Actions 在普通 PR 与分支推送时运行 Windows x64、Linux x64 两个目标的原生检查；文档变更、版本准备 PR 与发布 PR 走轻量检查，其中发布 PR 复用同一提交在 `develop` 推送时的完整 CI。推送与应用版本一致的 `v<版本>` 标签时，Release 先校验版本、标签来源与公开内容，再构建 Windows/Linux 安装包，全部完成后统一发布安装包、更新日志、许可证与 `latest.json`。

## 文档

| 文档 | 内容 |
| --- | --- |
| [使用说明](docs/USAGE.md) | 项目、环境、日志、设置与导入导出的操作细节 |
| [产品文档](docs/PRODUCT.md) | 功能范围、技术栈、界面与平台支持 |
| [应用更新](docs/UPDATING.md) | 应用内更新、升级说明与发布签名配置 |
| [开发文档](docs/DEVELOPMENT.md) | 固定工具链、检查命令、分支与发布流程 |
| [界面实现](docs/UI.md) | CPUI 原生界面结构、组件约定与主题 |
| [开源发布说明](docs/OPEN_SOURCE.md) | 首次公开与仓库设置 |

## 贡献与许可证

问题和建议请使用仓库 Issue 模板，代码贡献见 [CONTRIBUTING.md](CONTRIBUTING.md)；漏洞请按 [SECURITY.md](SECURITY.md) 私密反馈。

原创代码和图标使用 [MIT License](LICENSE)。CPUI、Caddy 及其他依赖保留各自许可证，详见 [第三方软件声明](THIRD_PARTY_NOTICES.md) 与 `licenses/` 目录。
