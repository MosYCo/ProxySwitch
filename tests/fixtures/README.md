# TLS 测试夹具

`health-test.p12` 是历史遗留的公开测试身份，密码为 `caddy-test-only`，仅用于公开内容检查对旧 Git 历史的例外匹配；当前 Rust TLS 测试（`src/health.rs`）使用 `rcgen` 在内存中生成临时自签名证书，不再读取该文件。

`health-test.p12.sha256` 记录允许公开的这份夹具的哈希。公开内容检查不会忽略其他证书、私钥或整个测试目录。

如需重新生成历史夹具，安装 OpenSSL 后从项目根目录执行：

```sh
cargo xtask generate-health-fixture
```

生成器创建自签名测试证书，SAN 包括 `localhost` 和 `127.0.0.1`，有效期 10 年，随后导出 PKCS#12 并删除临时 PEM。
