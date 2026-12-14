# BackSwitch 0.2.3

发布日期：2026-12-14

### 修复与维护

- 修复打包时 Tauri 前端绑定与 Rust crate 版本不一致导致安装包构建失败的问题：升级 `@tauri-apps/api` 与 `@tauri-apps/cli` 至 2.13.0，并增加版本一致性测试。
