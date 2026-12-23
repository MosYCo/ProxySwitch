# BackSwitch 0.4.0

发布日期：2026-12-23

### 界面与架构

- 桌面界面由 Tauri + React 迁移为 CPUI 0.4.3 原生 Rust 即时模式界面，窗口、输入、主题、弹窗、虚拟列表与托盘均由 `cpui` / `cpui-desktop` 实现，不再包含 WebView、React、Tailwind CSS、shadcn/ui 或 Playwright 前端依赖。
- 后端服务解耦为纯 Rust 状态、Tokio 后台任务与 `EventHub` 事件通道，保留项目与环境管理、Caddy 生命周期、健康检查、日志页合并、切换历史、外部写入确认和配置备份恢复逻辑；应用入口与构建统一到根目录 Cargo 工程。
- 重建原生界面：项目总览、项目配置、环境卡片与切换历史、请求记录与运行日志虚拟列表及详情、设置 Sheet、项目/环境编辑、图标与 Emoji 选择、路由预览、受保护环境确认、外部写入确认、更新对话框和托盘菜单。
- 应用更新改为内置 Rust 更新器，直接校验 minisign 签名并执行各平台安装流程；发布打包改用原生 Cargo 构建与仓库内 NSIS、DEB、RPM、AppImage、DMG 打包工具，更新签名由仓库内 `tools/signer` 生成。
- 构建、下载、打包、发布与许可证工具从 Node.js / pnpm 脚本迁移到 `tools/xtask` 的 Rust 实现，CI 与 Release 统一通过 `cargo xtask` 执行；移除 `package.json`、`pnpm-lock.yaml`、`.node-version` 和全部 `.mjs` 工具及测试。
- 更新开发、打包、更新签名与第三方声明文档；许可证清单改为仅基于 Cargo 锁文件生成，并补充 CPUI 的 Apache-2.0 归属声明。
