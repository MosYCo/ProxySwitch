# BackSwitch 0.2.4

发布日期：2026-12-14

### 界面

- 界面主色由紫色改为与图标一致的薄荷绿：浅色主题使用深青绿，深色主题使用亮薄荷；焦点环、选中态、侧栏强调色与按钮同步调整。

### 依赖与安全维护

- 升级前端维护组依赖（@fontsource-variable/geist、lucide-react、radix-ui、@playwright/test、shadcn CLI）与 Cargo 维护组依赖（chrono、reqwest、serde、serde_json），刷新官方组件清单与许可证。
- 移除未使用的 ESLint 与 @typescript-eslint 依赖，清理 minimatch 9.x 与 glob 7 告警；将研发工具链的 minimatch 升级至 11.0.13，`pnpm audit` 无已知漏洞。
- 将 actions/setup-node 升级至 7.2.0，并将 Windows 网络依赖 `windows-sys` 升级至 0.101.0。

### 构建与维护

- 优化 CI：PR 检查改为三个目标（Intel macOS 在合并后的推送中检查），编辑 PR 标题或正文不再触发重跑，纯文档 PR 跳过平台与 UI 检查，并缓存 pnpm store、Caddy sidecar 与 Playwright 浏览器。
- 发布工具支持文档 PR 跳过平台检查的合并校验；真实 Caddy 集成测试的就绪等待放宽到 15 秒，减少偶发超时重跑。
