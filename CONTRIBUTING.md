# 参与贡献

欢迎报告问题、改进文档和提交代码。参与本项目的原创贡献按仓库根目录的 MIT 许可证提供；引入第三方代码时请保留原始版权与许可证。

## 分支与 PR

默认分支 `develop` 用于日常开发，`master` 保存稳定版本。功能、修复和文档调整从最新 `develop` 创建分支，PR 目标为 `develop`；可使用 `codex/<目标>` 命名分支。

```sh
git fetch github
git switch develop
git pull --ff-only github develop
git switch -c codex/your-change
```

一个 PR 对应一个可以独立审查和回滚的完整目标。相关的界面、逻辑、文档和测试可包含多个提交；审查中的小修正继续推送到同一分支。CI 和讨论处理完成后使用 **Squash and merge**。

两条长期分支均要求 PR 和 `Checks passed` 通过。发布时通过 `develop` → `master` 的 PR 汇总变更，使用 **Create a merge commit** 保留共同历史；紧急修复合入 `master` 后需通过 PR 同步回 `develop`。操作与发版步骤见 [开发流程](docs/DEVELOPMENT.md#分支与开发流程)。

## 开发环境

- 安装 Rustup 后，Rust 会按 `rust-toolchain.toml` 自动选择工具链（1.96.1）；桌面界面基于 CPUI，需要系统的 Wayland/X11 或 macOS 窗口环境，Linux 依赖见 [开发文档](docs/DEVELOPMENT.md#固定工具链)。
- Caddy 下载、打包、发布与许可证工具位于 `tools/xtask`，通过 `cargo xtask` 调用；不需要 Node.js 或 pnpm。

```sh
cargo xtask download-caddy
cargo run --locked
```

`cargo run --locked` 直接运行原生 Rust + CPUI 桌面应用。Caddy 固定版本和官方校验值在 `scripts/caddy-release.json`，不要直接替换二进制绕过校验。界面结构与 CPUI 约定见 [界面实现](docs/UI.md)。

## 提交前检查

```sh
cargo xtask check-public --history
cargo test --workspace --locked
cargo build --locked
cargo fmt --all --check
```

修改请求转发、配置保存或进程管理时，请补充能验证实际行为的测试。Rust 测试使用临时配置和随机本地端口；下载 Caddy 后会运行真实引擎集成测试。修改 `src/ui/` 时请在桌面环境运行 `cargo run --locked` 检查交互与布局。

请在 PR 中说明触发条件、修改后的行为和验证结果。界面变更可附运行截图；不要上传真实后端地址、请求日志、令牌或用户配置。

Dependabot 将维护更新发往 `develop`，按生态合并小版本和补丁更新；跨主版本升级单独审查。

## 依赖与许可证

更新依赖后运行 `cargo xtask licenses`（需要 `cargo` 在 PATH），一并提交 `licenses/DEPENDENCIES.txt`。Caddy 升级流程见 `docs/DEVELOPMENT.md`。CPUI 采用 Apache-2.0，相关声明保留在 `THIRD_PARTY_NOTICES.md` 与 `licenses/`，升级 CPUI 时同步更新 `licenses/CPUI-NOTICE.txt`。不要复制 Winc 应用的 GPL-3.0 源码。

## 版本与发布

普通产品变更写入 `CHANGELOG.md` 的「未发布」部分，合并 PR 后按需累积发版。发布准备通过 PR 合入 `develop`：将实际变更整理为带日期的版本条目，并同步 `Cargo.toml` 与 `Cargo.lock` 中的版本。

发布 PR 合入 `master` 且检查通过后，再在该提交创建 `v<版本>` 标签。标签 CI 会检查提交已进入 `master`，防止发布尚未合入稳定分支的开发代码。推送标签会触发三端安装包构建与 Release；普通 PR 和分支推送只运行检查。

仅在明确需要安装包时执行 `cargo xtask release package`。首次公开发布前按 `docs/OPEN_SOURCE.md` 检查目标仓库、许可证和下载产物。
