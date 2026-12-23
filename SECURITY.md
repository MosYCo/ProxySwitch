# 安全问题反馈

目前维护最新发布版本。修复优先在最新版本提供，旧版本请先升级后确认问题。

如果发现配置泄露、命令执行、路径穿越、管理接口越权等问题，请通过本仓库的 **Security → Report a vulnerability** 私密报告。维护者需要先启用 GitHub 的 Private vulnerability reporting；入口不可用时，可以创建仅请求私密联系方式的 Issue，不要在公开内容中提交漏洞细节或凭据。

请说明应用版本、系统、最小复现步骤和影响范围，使用示例配置替代真实地址与密钥。维护者会尽力确认并沟通修复，不承诺固定响应时限。

## 使用边界

- 应用用于开发环境的本地代理管理。Caddy 管理接口应保持在回环地址，不要直接暴露到公网。
- 项目监听地址和端口决定其他设备能否访问代理；请按自己的网络需求配置。
- 配置和备份可能包含自定义 Header。请求日志会按设置脱敏查询参数，但不要将生产密钥写入截图、Issue 或演示配置。
- `tests/fixtures/health-test.p12` 是历史遗留的公开测试身份，其密码也公开，仅用于公开历史扫描例外，不能用作生产证书。当前 Rust TLS 测试在内存中生成临时自签名证书。

## 已知上游依赖限制

依赖由 Cargo 锁文件固定，包含 CPUI 0.4.3、winit、softbuffer、tokio、reqwest、rustls、ed25519-dalek 等。此前基于旧版前端与 Tauri 工具链的 npm 依赖告警已随 React、Tailwind CSS、shadcn/ui 与 Playwright 相关依赖移除而消失。

发布签名辅助工具 `tools/signer` 使用 `minisign` crate，仅在发布构建时运行，不随安装包分发。依赖升级后应重新运行 `cargo xtask licenses` 与 `cargo test --workspace --locked`，并在发布前复查安全公告。
