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

2026-12-14 核查：`pnpm audit` 与 `pnpm audit --prod` 均未发现已知漏洞。

- 此前记录的 GLib 0.18.5 告警（[GHSA-wrw7-89jp-8q8g](https://github.com/advisories/GHSA-wrw7-89jp-8q8g)）已随 GLib 0.22.11 升级修复。
- `minimatch 9.x` 与 `glob 7.2.3` 告警随未使用的 ESLint 依赖移除而消失；研发工具链（shadcn → ts-morph）中的 `minimatch` 已升级到 11.0.13，覆盖新的低危公告。
- `braces 3.0.3` 仍经 shadcn → micromatch 引入，但其公告 [GHSA-vfj7-8cjw-p6xm](https://github.com/advisories/GHSA-vfj7-8cjw-p6xm) 已于 2026-10-23 被官方撤回。

依赖升级后应重新运行 `pnpm audit`，并在发布前复查。
