# 界面实现

BackSwitch 使用 CPUI 0.4.3 作为原生桌面界面框架。窗口、输入、主题、弹窗、列表、虚拟化与托盘均通过 `cpui` 和 `cpui-desktop` 的 Rust API 声明，不包含 WebView、HTML、CSS、React 或 shadcn/ui 代码。

## 模块结构

| 文件 | 职责 |
| --- | --- |
| `src/main.rs` | 初始化 Tokio 运行时、事件中心、状态与 `cpui::run` 窗口选项 |
| `src/app.rs` | `DesktopApp`：应用状态、后台任务回调、事件合并、托盘事件、弹窗与确认流程 |
| `src/ui/mod.rs` | 主布局（侧栏、标题栏、内容滚动区）、弹窗与通知的挂载顺序、共享样式辅助函数 |
| `src/ui/sidebar.rs` | 品牌、导航、项目入口、Caddy 状态卡、设置与更新入口、顶栏主题选择 |
| `src/ui/overview.rs` | 项目总览统计、项目卡片与筛选 |
| `src/ui/project.rs` | 项目配置、环境卡片、切换历史与回滚 |
| `src/ui/logs_view.rs` | 请求记录与运行日志筛选、虚拟列表、日志详情弹窗 |
| `src/ui/settings_view.rs` | 设置 Sheet：常规、日志、健康检查、引擎与代理、数据与备份 |
| `src/ui/dialogs.rs` | 项目/环境编辑、更新、受保护切换、外部写入确认与共用表单字段 |
| `src/ui/forms.rs` | 项目、环境、代理、健康检查与图标选择器的表单状态与校验 |
| `src/ui/dev_services.rs` | 开发服务页签：项目、工作空间、扫描导入、Docker/Nginx、端口与开发环境 |
| `src/ui/dev_dialogs.rs` / `dev_workspace_dialogs.rs` / `dev_docker_dialogs.rs` / `dev_scan_dialogs.rs` | 开发项目、工作空间、容器/Compose/Nginx、扫描根目录与导入确认弹窗 |

## CPUI 使用约定

- 每帧通过 `App::ui` 声明界面，交互结果在声明时读取（`clicked()`、`changed()` 等）；长期状态放在 `DesktopApp` 或 `ui.local`，不要在闭包内持有对 `Ui` 的引用。
- 应用仅提供简体中文界面，启动时通过 `Options::locale(Locale::zh_cn())` 固定 CPUI 内置控件字符串与无障碍名称，避免框架默认英文混入。
- 页面与弹窗采用 CPUI 内置控件：`ui.sidebar_item`、`ui.sidebar_label`、`ui.breadcrumb`、`ui.button`、`ui.text_input`、`ui.textarea`、`ui.select`、`ui.switch`、`ui.checkbox`、`ui.tabs`、`ui.segmented`、`ui.collapsible`、`ui.list`、`ui.popover`、`ui.dialog`、`ui.sheet`、`ui.alert_dialog`、`ui.toast`。不要自行绘制原生控件或绕过焦点与可访问性行为。
- 表单使用 `ui.field` / `ui.form`，错误通过 `form.error` 显示在弹窗或设置顶部；提交失败后保留草稿与滚动位置。
- 需要保留键盘与无障碍语义的图标按钮传入 `aria_label` 和 `tooltip`；独立的搜索输入框也通过 `aria_label` 提供名称。
- 颜色、圆角、字号与间距从 `ui.theme()` 读取（`background`、`surface`、`muted`、`border`、`accent`、`danger`、`success`、`warning` 等）；品牌主色由 CPUI 主题提供，浅色/深色/跟随系统通过 `Options::appearance` 与 `ui.set_appearance` 切换。顶栏主题图标按钮按「跟随系统 → 明亮 → 暗黑 → 跟随系统」循环切换。
- 弹窗通过 `ui.open_dialog(key)` / `ui.close_dialog(key)` 管理；后台事件触发的确认（受保护切换、外部写入）由 `dialogs.rs` 在状态出现时自动打开，并在 `dialog_dismissed` 时取消对应操作。
- 列表使用 `ui.list(count).row_height(...).show(...)` 虚拟化渲染；日志详情弹窗使用 `ui.scroll` 与可选中文本。
- 图标使用 `cpui::IconName` 或 `assets/icons/` 中的 PNG；项目与环境图标支持内置图标或单个 Emoji，未知标识按项目默认文件夹或环境名称规则回退（`src/domain.rs`）。

## 样式配置入口

`src/ui/tokens.rs` 统一定义间距刻度（2/4/6/8/12/16/20/24px）、`UiStyleConfig` 与 `STAT_VALUE_SIZE`。界面边距统一通过 `tokens::{xxs,xs,sm,md,lg,xl,xxl,xxxl}` 读取，不再散落字面量。

`ui-state.json` 预留 `style` 配置对象，默认字段为 `font_family`、`mono_font_family`、`base_font_size`（11–20px）与 `spacing_scale`（0.75–1.5）；缺失字段沿用平台默认值。启动时由 `src/main.rs` 通过 `UiStyleConfig::light_theme()` / `dark_theme()` 和 `Options::font` / `mono_font` 应用，并调用 `tokens::configure()` 同步间距刻度。后续设置界面可直接写入该配置并重新应用主题或等待重启生效。

## 事件与后台任务

后台 Tokio 任务通过 `EventHub` 发送 `AppEvent`，并调用 CPUI `Waker` 唤醒界面；`DesktopApp::update` 排空回调通道与事件队列后刷新状态并在 `App::ui` 中绘制。后台变更（删除环境、外部写入、更新检查、切换环境等）只更新状态，不直接操作 `Ui`；需要打开弹窗时由绘制阶段根据状态打开。

## 托盘与窗口

托盘使用 `cpui_desktop::Tray`，菜单由 `src/tray.rs` 的纯逻辑生成（最多 5 个项目、每项目 6 个环境、当前环境与回滚项），菜单 ID 带 generation 防止过期点击。侧栏可通过按钮或 `Ctrl/⌘+B` 收起与展开。关闭窗口默认隐藏到托盘，可在设置中改为退出；退出时停止托管的 Caddy 并刷新日志。

## 验证

```sh
cargo fmt --all --check
cargo test --workspace --locked
cargo build --locked
```

Rust 单元测试覆盖配置、路由、健康检查、日志页合并、托盘菜单逻辑与更新签名校验。界面代码通过 `cargo run --locked` 在桌面环境运行验证；无桌面环境的 CI 只编译与测试业务逻辑与工具。修改 `src/ui/` 后同时检查 `cargo fmt --all --check` 与 `cargo build --locked`。
