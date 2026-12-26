# 开发与可复现构建

## 应用名称与内部标识

对外名称为 **BackSwitch**，副标题为「固定入口，随时切换后端环境」；当前支持的代理引擎为 Caddy。窗口标题、托盘提示与发布说明使用常量 `PRODUCT_NAME`（`src/paths.rs`），侧栏同步显示 BackSwitch。

应用标识为 `com.backswitch.desktop`，Rust 包与可执行文件名为 `backswitch`，配置目录、本地偏好与 Windows 自启注册表值同样使用 BackSwitch 命名。旧版 `caddy-proxy-tools` 标识对应的配置、本地设置与自启项不再迁移。

## 版本约定

公开版本从 `0.1.0` 开始：`0.1.x` 用于修复问题，`0.2.0` 等次版本用于新增功能或较大调整；核心功能和配置兼容策略稳定后再发布 `1.0.0`。

## 分支与开发流程

仓库使用 `develop` 和 `master` 两条长期分支。仓库默认分支为 `master`，用于稳定版本与发布；日常开发从 `develop` 开始，汇总下一版本的功能和修复。创建功能或维护 PR 时请明确选择 `develop` 为目标。

| 变更 | 起点与 PR 目标 | 合并方式 |
| --- | --- | --- |
| 功能、修复、文档、依赖维护 | 从 `develop` 创建短期分支 → `develop` | Squash and merge |
| 版本号与更新日志整理 | 从 `develop` 创建发布准备分支 → `develop` | Squash and merge |
| 发布下一版本 | `develop` → `master` | Create a merge commit |
| 已发布版本的紧急修复 | 从 `master` 创建 hotfix 分支 → `master`，再以新 PR 同步修复到 `develop` | Squash and merge |

日常开发先同步 `develop`，再创建 `codex/<目标>` 分支。一个 PR 对应一个完整目标，相关小修改在同一分支继续提交。两条长期分支均要求通过 PR、汇总检查 `Checks passed` 和讨论解决检查；禁止强制推送和删除。`develop` 保持线性历史，`master` 允许发布用的 merge commit。

发布 PR 使用 merge commit，使后续版本仍能从上次发布的开发提交继续比较，避免两个长期分支因 squash 丢失共同历史。发布 PR 打开后固定本次发布范围，新功能保留在各自短期分支，待发布 PR 合并后再进入 `develop`。

Dependabot 每周向 `develop` 提交 Cargo 与 GitHub Actions 更新。同一生态的次版本与补丁更新按组提交，跨主版本升级独立审查；安全修复可随时生成。依赖变更需要重新生成许可证声明并通过完整 CI。

依赖 PR 若只因 `Verify dependency notices` 失败，应检出更新分支并运行 `cargo xtask licenses`（需要 `cargo` 在 PATH），提交更新的 `licenses/DEPENDENCIES.txt`，再等待完整 CI；不要跳过许可证检查。

## 固定工具链

Rust **1.96.1** 由 `rust-toolchain.toml` 固定；下载、打包、发布与许可证工具位于 `tools/xtask`，通过 `.cargo/config.toml` 定义的 `cargo xtask` 调用。请提交根目录 `Cargo.lock`，不要通过删除锁文件处理构建错误。

平台前提：

- Windows：Visual Studio C++ Build Tools；打包需要 NSIS（`makensis`）。
- macOS 13 及以上：Xcode Command Line Tools；打包需要 `codesign`、`hdiutil` 与 `tar`。
- Linux（glibc 2.28 及以上）：Wayland 或 X11 桌面会话与运行库（`libxkbcommon`、`libxkbcommon-x11`、`libwayland-client`、`libx11`、`libxcb`、`libfontconfig`、`libdbus`）；打包需要 `dpkg-deb` 与 `rpmbuild`，AppImage 工具由打包工具按固定版本和 SHA-256 下载。CI 的 Ubuntu 安装命令见 [公共构建准备](../.github/actions/setup-build/action.yml)。

## 运行与验证

```sh
cargo xtask download-caddy
cargo run --locked
```

`cargo xtask download-caddy` 下载固定版本的 Caddy 到 `binaries/`（按目标三元组命名），并核对官方 SHA-512、归档 SHA-256 和二进制 SHA-256；已验证缓存可离线复用。`cargo run --locked` 通过 Cargo 直接运行原生 CPUI 桌面应用；`cargo build --locked` 构建应用。

Windows 版本在构建时内嵌静态 Linux WSL helper（`binaries/backswitch-dev-helper-x86_64-unknown-linux-gnu`）。在 Linux 环境先运行 `cargo xtask build-dev-helper` 生成该文件，再构建 Windows 应用；发布工作流会先构建 helper 并传给 Windows 打包任务。helper 缺失时 Windows 应用仍可构建，但 WSL 任务会回退到直连 `wsl.exe` 模式。

```sh
cargo xtask check-public --history
cargo test --workspace --locked
cargo build --locked
cargo fmt --all --check
cargo xtask licenses
```

- `cargo test --workspace --locked` 运行应用与 `tools/xtask` 的 Rust 测试，覆盖发布、下载、打包、签名校验、公开内容规则与真实 Caddy 集成测试；测试在临时目录和随机回环端口运行，不触碰用户配置。Linux 无显示环境时使用 `xvfb-run` 运行。
- `cargo fmt --all --check` 检查应用、界面与工具代码格式。
- 依赖许可清单覆盖 `Cargo.lock` 中所有平台的依赖（包括构建与测试依赖），各平台生成同一份 `licenses/DEPENDENCIES.txt`；CI 重新生成后检查与提交文件一致。
- 公开内容检查会读取当前待提交文件与所有可达的 Git 历史对象，报告常见密钥格式、私人证书和个人绝对路径；报告不输出匹配到的密钥值。这是模式检查，不能替代对示例配置、截图和提交历史的人工审查。

## 开发服务测试与 WSL helper

- 开发服务配置保存在独立的 `dev-services.json`；测试使用临时目录与替身后端，不读取或修改用户真实项目、Docker 容器、nvm 或代理配置。
- Windows 应用内嵌的 Linux helper 由 `cargo xtask build-dev-helper` 生成到 `binaries/backswitch-dev-helper-x86_64-unknown-linux-gnu`。除 daemon 的 resolve/运行/日志协议外，helper 还提供只读命令：`scan-root`（扫描项目候选）、`scan-env`（探测 WSL 开发环境）与 `port-list`（读取 `/proc/net/tcp*` 监听端口），由 Windows 侧通过 `wsl.exe` 调用。
- `src/dev_scan.rs`、`src/dev_ports.rs`、`src/dev_nginx.rs`、`src/dev_workspace.rs` 以及 `tools/dev-toolchain/src/{scan,ports}.rs` 包含使用隔离临时目录、固定 CLI 输出和测试替身的扫描、端口冲突分析、Nginx 配置解析与工作空间编排测试。

## Caddy 升级

固定版本、官方归档 SHA-512、归档 SHA-256、解压后二进制 SHA-256 都在 `scripts/caddy-release.json`。现有缓存必须匹配二进制哈希，下载必须同时匹配归档哈希，才会原子替换目标文件。没有访问 GitHub 的需要时，已验证缓存可以离线使用。

升级时需：

1. 从 Caddy 官方 Release 下载四个平台的归档及官方校验清单，核对官方 SHA-512 后，计算归档和解压后程序的 SHA-256。
2. 更新 `scripts/caddy-release.json`。不可仅修改版本号或信任未校验的旧缓存。
3. 运行 `cargo xtask caddy-licenses`，生成对应二进制内所有 Go 模块的声明；该命令需要网络，下载的源码按二进制中的 Go h1 校验值验证。
4. 从同一版本官方源码更新 `licenses/Caddy-LICENSE.txt`，同步 `THIRD_PARTY_NOTICES.md` 中的版本，再运行 `cargo xtask licenses` 和全部测试。

`download-caddy.ps1` 和 `download-caddy.sh` 都调用同一份 Rust 实现（`cargo xtask download-caddy`），参数保持 `[固定版本] [平台]`；支持 `windows`、`linux`、`macos-arm`、`macos-intel` 和 `all`。非当前固定版本会被拒绝。

## 图标

应用图标与托盘图标为 `assets/icons/` 中的静态资源：`app-icon.svg` 为源图，`icon.ico`、`icon.icns` 与各尺寸 PNG 为各平台打包和窗口图标；`tray-template.png` 为 macOS 托盘单色模板。Windows 构建由 `build.rs` 通过 `winresource` 将 `icon.ico` 与版本信息嵌入 `backswitch.exe`，使任务管理器、资源管理器和快捷方式显示 BackSwitch 图标。界面内图标通过 `cpui::IconName` 引用 CPUI 图标集，项目与环境图标映射在 `src/domain.rs`。

## 发布

### 一句话发布

可以直接要求「发一个版本」「发一个小版本」或「发布 0.3.0」。前两种默认使用补丁版本；已完成版本准备时复用现有版本。此指令授权完成准备 PR、审查、CI、合并、发布 PR、标签与正式 Release 的全过程，无需逐项确认。日常合入 `develop` 或 `master` 本身不会生成安装包。

执行前先核对最新正式 Release 和远程分支，检查本次发布范围，整理 `CHANGELOG.md` 的「未发布」内容。版本准备工具默认只预览，不写文件、不创建分支、不发布；它拒绝版本回退、重复版本、不一致的源版本、无效日期及不完整的更新说明。

```sh
git fetch github
git switch develop
git merge --ff-only github/develop
cargo xtask release prepare patch
# 使用预览输出的分支名；以下版本仅为示例。
git switch -c codex/prepare-0.2.2
cargo xtask release prepare patch --write
```

写入命令要求工作区干净且当前分支名为 `codex/prepare-<版本>`。它同步 `Cargo.toml`、`Cargo.lock` 两处应用版本，将「未发布」整理为带日期的版本条目，保留旧版本日志和依赖版本。之后审查差异、提交并推送此分支。

仓库提供不依赖 `gh` CLI 的 GitHub 工具，默认使用 `github` remote，可通过 `--remote` 指定另一个 GitHub remote。认证优先读取进程环境中的 `GH_TOKEN` / `GITHUB_TOKEN`，本地也可读取已有 Git Credential Manager 凭据，不将令牌写入文件或输出。创建 PR 的正文从文件读取，避免多行转义问题。

```sh
cargo xtask release github open-pr --head codex/prepare-0.2.2 --base develop --title "chore: 准备 0.2.2" --body-file artifacts/prepare-pr.md
cargo xtask release github inspect-pr --pr <准备PR编号>
cargo xtask release github merge-pr --pr <准备PR编号> --head-sha <已审查headSHA> --base-sha <已审查baseSHA>

# 准备 PR 合入后，同步并检出 develop，再创建发布 PR。
cargo xtask release github open-pr --head develop --base master --title "release: 发布 0.2.2" --body-file artifacts/release-pr.md
cargo xtask release github inspect-pr --pr <发布PR编号>
cargo xtask release github merge-pr --pr <发布PR编号> --head-sha <已审查headSHA> --base-sha <已审查baseSHA>

# 等待发布合并提交在 master 上的 CI 成功后创建标签。
cargo xtask release github branch-ci --base master --sha <发布合并SHA>
cargo xtask release github tag --version 0.2.2 --sha <发布合并SHA> --pr <发布PR编号>
cargo xtask release github status --version 0.2.2
```

发布 PR 合并工具要求复用同一提交在 `develop` 的完整推送 CI 成功，其他 PR 要求其对应完整检查成功；拒绝来源仓库不符、head/base 变化、未解决讨论、要求修改的审查结果和不满足分支保护的 PR。它只允许短期分支向 `develop` 做 squash 合并，以及 `develop` 向 `master` 做 merge 合并。工具不代替代码审查，也不伪造正式 Approve：作者无法批准自己的 PR；如保护规则要求其他人批准，仍必须满足该要求。

创建标签前再次核对发布 PR、两父提交的合并历史、`master` 当前 SHA、`Cargo.toml` 与 `Cargo.lock` 两处版本、中文更新日志及合并后的完整推送 CI。已有标签仅在指向相同提交时作为重试返回，绝不移动或覆盖。标签使用本地用户凭据创建，因此可以触发现有 `push: tags` Release 工作流；Actions 的 `GITHUB_TOKEN` 创建标签不会触发后续工作流，工具会拒绝在 Actions 中执行此操作。

`status` 只读报告构建进度和发布附件，不代表下载与安装验证已通过。发布执行者还需核对公开 Release 的版本、各平台附件、`SHA256SUMS.txt`、更新签名及 `latest.json`，再交付下载链接；安装体验的验证范围应如实说明。

### 手动发布步骤

1. 从 `develop` 创建发布准备分支，例如 `codex/prepare-0.2.1`。将「未发布」中的实际变更整理为带日期的版本条目，同步 `Cargo.toml`、`Cargo.lock`，经 PR 合入 `develop`。
2. 确认发布范围和验证结果，创建 `develop` → `master` 的发布 PR；发布 PR 只运行轻量检查并复用同一提交在 `develop` 的推送 CI，确认通过后使用 **Create a merge commit** 合并。合并 PR 本身不生成安装包。
3. 仅在明确要求发布时同步 `master`，核对版本与更新日志，在合并提交创建并推送 `v<版本>` 标签。Release 工作流检查提交已进入 `master`，再构建与发布安装包。
4. 验证 Release 下载、首次安装、覆盖安装和应用内更新。开始下一轮开发时继续从 `develop` 创建短期分支。

```sh
git fetch github
git switch master
git pull --ff-only github master
# 将版本号替换为本次已完成发布准备的版本。
git tag -a v0.2.1 -m "BackSwitch 0.2.1"
git push github v0.2.1
```

需要本地安装包时明确执行 `cargo xtask release package`。默认选择当前主机对应的目标和安装包格式；可用 `--target` 与 `--bundles` 显式指定。构建始终向 Cargo 传入 `--locked`，使用 `--bin backswitch` 构建原生二进制。

打包流程：

- 校验版本、更新日志与签名私钥（`BACKSWITCH_SIGNING_PRIVATE_KEY`，兼容旧名 `TAURI_SIGNING_PRIVATE_KEY`）。
- 将应用二进制与对应目标的 Caddy sidecar 整理到临时目录，并按平台生成安装包：
  - Windows x64：使用 `makensis` 编译 `packaging/windows/installer.nsi`，生成 `BackSwitch_<版本>_x64-setup.exe`；安装与卸载前停止安装目录中的 Caddy，并尝试结束正在运行的 BackSwitch。
  - Linux x64：生成 `BackSwitch_<版本>_amd64.deb`、`BackSwitch-<版本>-1.x86_64.rpm` 与 `BackSwitch_<版本>_amd64.AppImage`。
  - macOS：生成 `BackSwitch.app`、用于更新的 `BackSwitch_<版本>_<架构>.app.tar.gz` 与 `BackSwitch_<版本>_<架构>.dmg`（arm64 使用 `aarch64`，Intel 使用 `x64`）；当前 macOS 目标未列入构建目标清单，重新加入后可继续使用本地打包流程。
- 使用仓库内 `tools/signer`（`minisign` crate）为更新包生成 `.sig`，并验证签名与公钥一致。
- 生成 `latest.json`、中文更新日志、许可证压缩包与 `SHA256SUMS.txt`，整理到 `artifacts/<版本>/<平台>/`。同一版本可分别保存多个平台；已有平台目录和旧格式的版本产物不会被覆盖。

## CI 与标签发布

应用内更新固定读取 GitHub Release 的 `latest.json`，公钥保存在 `src/updater.rs` 与 `tools/xtask/src/updater_artifacts.rs`。标签发布需要预先配置签名 Secrets，本地打包也需要相同私钥；普通 CI 不需要。密钥管理、平台范围和验证步骤见 [应用更新](UPDATING.md)。

CI 和 Release 共用 [构建目标清单](../.github/build-targets.json)，在各平台原生运行。当前因 GitHub Actions 托管 macOS 运行器持续排队超时，清单临时仅保留 Windows 与 Linux，自动发布也只覆盖这两个目标；应用源码与 macOS 打包实现保留，恢复运行器后再重新加入清单。

| 平台标识 | GitHub runner | Rust 目标 | 格式 |
| --- | --- | --- | --- |
| windows-x64 | windows-2022 | x86_64-pc-windows-msvc | NSIS EXE |
| linux-x64 | ubuntu-22.04 | x86_64-unknown-linux-gnu | AppImage、DEB、RPM |

每个目标检查 runner 架构与 Caddy sidecar 是否匹配，运行 `cargo test --workspace --locked`、`cargo build --locked`、`cargo fmt --all --check`、真实 Caddy 回归测试与许可证一致性检查。Linux 测试通过 Xvfb 运行。分支保护要求汇总检查 `Checks passed` 成功。

检查路径按 PR 类型区分：

- 普通代码或依赖 PR：在构建目标清单的全部目标上运行完整检查。
- 仅文档变更 PR：跳过平台检查，只运行版本/矩阵元数据与公开内容扫描。
- 版本准备 PR（`codex/prepare-*` → `develop`，且只修改 `Cargo.toml`、`Cargo.lock`、`CHANGELOG.md` 与 `docs/releases/` 发布说明）：走轻量检查路径，只运行元数据与公开内容扫描。
- 发布 PR（`develop` → `master`）：不重跑平台检查，复用同一提交在 `develop` 推送时的完整 CI；合并工具会核对推送 CI 成功后才允许合并。

推送 `develop` / `master` 时运行构建目标清单的全部平台检查；标签不触发普通 Checks 工作流。`setup-build` 缓存步骤在 CI 与 Release 工作流中分别设置超时和 `continue-on-error`，缓存恢复失败或超时不会阻断构建和打包。

推送 `v<版本>` 标签后，Release 只执行版本、标签来源与公开内容等轻量校验，不再重复完整平台 CI，然后按构建目标清单构建 Windows 与 Linux 安装包。各平台上传独立目录，汇总工具检查目标与格式是否齐全、逐项校验哈希、核对公共许可文件与更新说明是否一致。公开附件名会将空格转换为点号，并拒绝 GitHub 会再次改写的字符和转换后的同名安装包，再生成覆盖所有附件的 `SHA256SUMS.txt`，保证清单中的名称与实际下载名一致。单个平台失败时不会发布残缺的 Release；已存在的 Release 附件不覆盖。普通提交只运行检查，不生成安装包。

macOS 安装包的系统版本下限为 13.0（与 CPUI 桌面运行时一致）；当前 macOS 打包使用 ad hoc 签名，不依赖 Apple 开发者凭据，也没有进行 Apple 公证。正式分发的 Developer ID 签名与公证需另行配置；构建成功不能替代各平台安装验证。macOS 目标暂时未纳入自动 CI 与 Release，恢复后需重新核对运行器与发布矩阵。
