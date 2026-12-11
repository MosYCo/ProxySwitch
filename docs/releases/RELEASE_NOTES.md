# BackSwitch 0.2.2

发布日期：2026-12-11

### 修复与维护

- 补齐指定环境的读取接口，避免查询单个环境时提示命令不存在。
- 后端地址保存前只校验格式，不再同步解析 DNS；统一拒绝零端口和非法主机格式，支持离线配置带方括号的 IPv6 地址。
- 配置及备份中的项目和环境按名称排序，减少重新加载后保存产生的无关顺序变化。
- 同步产品文档中的技术栈、界面、托盘及平台支持范围，说明外部 Caddy 的完整配置替换行为；清理过时的事件订阅命名和重复状态类型。
- 内部标识统一为 BackSwitch：应用标识改为 `com.backswitch.desktop`，Rust 包与可执行文件名为 `backswitch`，本地存储键与 Windows 自启项同步更名；旧版数据目录与设置不再迁移。

### 界面

- 更新应用与托盘图标：石墨黑底色、薄荷绿生效分支，用单入口分叉表达固定入口与当前后端选择。

### 发布流程

- 增加版本准备命令，统一更新应用版本与中文更新日志，并检查重复版本、版本回退和未完成的发布说明。
- 增加可重复使用的 PR 审查状态、受保护合并与发布标签工具；发布标签固定到已通过检查的稳定分支合并提交，由 CI 自动生成多平台安装包。
- 同一 PR 的新提交取消旧检查，同一标签的发布任务串行运行。

### 依赖与安全维护

- 升级 Cargo 依赖组：Tauri 2.13、GLib 0.22、zip 9.9 等，修复 zip 与 GLib 安全公告，并刷新许可证清单。
- 将 Rustls 升级到 0.23.46、Rust cookie 升级到 0.18.3，修复 TLS 与 Cookie 相关安全公告；私有 Cookie 加密使用操作系统生成的 nonce。
- 将 reqwest 升级到 0.13.4，同步新的 rustls/aws-lc-rs 依赖与许可证清单。
- 升级前端依赖：React Router 7.18.7、Vite 6.4.6、Tailwind CSS 4.3.5、shadcn CLI 4.23.1 及官方组件源码，修复 React Router 与 Vite 的已知安全告警。
- 升级研发与构建工具：@typescript-eslint 7.18、@vitejs/plugin-react 5.2、cross-spawn 7.1.2、actions/upload-artifact 7.0.2，并更新 js-yaml、brace-expansion、minimatch 等传递依赖的安全补丁。
