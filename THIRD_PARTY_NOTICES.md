# 第三方软件声明

BackSwitch 的原创代码与图标采用根目录的 MIT 许可证。第三方软件保留各自的版权和许可证，不因本项目的许可证而改变。

## Caddy

本应用随安装包分发 Caddy 官方程序，固定版本为 **2.11.4**，未修改其源码。macOS 打包时会为嵌入的程序添加构建签名。Caddy 由 Matthew Holt 和 Caddy contributors 开发，采用 Apache License 2.0。

- 上游项目与对应源码：https://github.com/caddyserver/caddy/tree/v2.11.4
- 完整许可证：`licenses/Caddy-LICENSE.txt`
- 二进制内 Go 依赖及其许可证：`licenses/CADDY_DEPENDENCIES.txt`

依赖声明从四个平台的已验证官方二进制读取 Go 构建信息生成；模块源码归档按二进制中的 Go h1 校验值核对。固定版本、官方 SHA-512、归档 SHA-256 与解压后程序 SHA-256 存在 `scripts/caddy-release.json`。

## 界面与桌面运行时

桌面界面使用 **CPUI 0.4.3** 原生 Rust 即时模式界面库（`cpui`、`cpui-desktop`、`cpui-icons`、`cpui-render`），采用 Apache License 2.0。CPUI 由 Chenyme 和 DEEIX AI 开发；其中渲染层 `cpui-render` 源自 Winc 项目（同样采用 Apache License 2.0）。本项目按原样使用 CPUI crates 作为依赖，未修改其源码，也不代表 CPUI 或 DEEIX AI 对本项目的认可或背书；CPUI 的名称与标识仅用于说明依赖来源。

- 上游项目与对应源码：https://github.com/DEEIX-AI/cpui/tree/v0.4.3
- CPUI 版权与归属声明：`licenses/CPUI-NOTICE.txt`
- 商标说明：https://github.com/DEEIX-AI/cpui/blob/main/TRADEMARKS.md

窗口、输入、托盘与系统集成由 CPUI 及 `cpui-desktop` 实现；应用不链接 Tauri、WebView、React、Tailwind CSS 或 shadcn/ui。

生产与测试用 Rust 依赖（包括 CPUI、`winit`、`softbuffer`、`tokio`、`reqwest`、`rustls`、`ed25519-dalek` 等）的完整声明、来源与许可文本见 `licenses/DEPENDENCIES.txt`。部分 Rust 依赖采用 MPL-2.0；对应版本的源码可通过报告中的 crates.io 地址获取，也可以使用 `cargo vendor --locked` 下载。本项目没有修改这些依赖的源码。依赖维护者的版权和源码许可仍然适用。

`tools/signer` 是仅在发布时使用的辅助工具，不随应用分发；它使用 `minisign` crate（ISC/Apache-2.0 等许可，详见该工具自身的锁定依赖）。

## 再分发

安装包携带 `LICENSE`、本文件和整个 `licenses/` 目录。发布目录同时提供许可证压缩包 `THIRD_PARTY_LICENSES.zip`。再分发原始安装包时，应一并保留这些文件。

更新 Rust 依赖后运行 `cargo xtask licenses`；更新 CPUI 时同步更新 `Cargo.toml`、本文件与 `licenses/CPUI-NOTICE.txt`；更新 Caddy 时先按 `docs/DEVELOPMENT.md` 校验官方归档并更新 Go 依赖声明，再重新生成报告。
