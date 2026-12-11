# 安全问题反馈

目前维护最新发布版本。修复优先在最新版本提供，旧版本请先升级后确认问题。

如果发现配置泄露、命令执行、路径穿越、管理接口越权等问题，请通过本仓库的 **Security → Report a vulnerability** 私密报告。维护者需要先启用 GitHub 的 Private vulnerability reporting；入口不可用时，可以创建仅请求私密联系方式的 Issue，不要在公开内容中提交漏洞细节或凭据。

请说明应用版本、系统、最小复现步骤和影响范围，使用示例配置替代真实地址与密钥。维护者会尽力确认并沟通修复，不承诺固定响应时限。

## 使用边界

- 应用用于开发环境的本地代理管理。Caddy 管理接口应保持在回环地址，不要直接暴露到公网。
- 项目监听地址和端口决定其他设备能否访问代理；请按自己的网络需求配置。
- 配置和备份可能包含自定义 Header。请求日志会按设置脱敏查询参数，但不要将生产密钥写入截图、Issue 或演示配置。
- `tests/fixtures/health-test.p12` 是公开的自动测试身份，其密码也公开。它只能用于本地测试，不能用作生产证书。

## 已知上游依赖限制

2026-12-11 核查：

- 此前记录的 GLib 0.18.5 告警（[GHSA-wrw7-89jp-8q8g](https://github.com/advisories/GHSA-wrw7-89jp-8q8g)）已随 GLib 0.22.11 升级修复，Linux 构建与界面运行由 CI 验证。
- 开发工具通过 `fast-glob` / `micromatch` 引入的 `braces 3.0.3` 仍命中 [GHSA-vfj7-8cjw-p6xm](https://github.com/advisories/GHSA-vfj7-8cjw-p6xm)；审计标注修复版本为 `>=3.0.4`，但 npm registry 仍无该版本，继续保留告警。避免让开发工具解析来源不可信的 glob 模式。
- `@typescript-eslint/typescript-estree` 依赖 `minimatch ^9.0.4`，`minimatch 9.x` 仍命中 [GHSA-g3hv-75wg-m249](https://github.com/advisories/GHSA-g3hv-75wg-m249) 与 [GHSA-c859-jr93-m5j4](https://github.com/advisories/GHSA-c859-jr93-m5j4)；ESLint 8 依赖链中的 `glob 7.2.3` 命中 [GHSA-c6wh-w8c3-cv3g](https://github.com/advisories/GHSA-c6wh-w8c3-cv3g)。两者的修复版本分别为 11.0.8 与 14.0.6，需随上游或 ESLint 9 迁移处理；它们仅用于研发工具，不随应用产物打包。
