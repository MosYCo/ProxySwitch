use crate::dev::{DevConfig, DevNginxSite};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NginxListen {
    pub raw: String,
    pub address: String,
    pub port: Option<u16>,
    pub ssl: bool,
    pub default_server: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NginxServer {
    pub config_file: Option<String>,
    pub server_names: Vec<String>,
    pub listens: Vec<NginxListen>,
    pub roots: Vec<String>,
    pub proxy_passes: Vec<String>,
    pub uses_variables: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NginxConfigReport {
    pub servers: Vec<NginxServer>,
    pub config_files: Vec<String>,
    pub includes: Vec<String>,
    pub dynamic_includes: Vec<String>,
    pub warnings: Vec<String>,
    pub uses_variables: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NginxAffectedSite {
    pub site_id: String,
    pub site_name: String,
    pub site_url: String,
    pub matched_servers: Vec<String>,
    pub match_reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevNginxTestResult {
    pub binding_id: String,
    pub binding_name: String,
    pub container_id: String,
    pub container_name: String,
    pub token: String,
    pub report: NginxConfigReport,
    pub affected_sites: Vec<NginxAffectedSite>,
    pub unmatched_sites: Vec<String>,
    pub test_output: String,
    pub tested_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevNginxReloadOutcome {
    pub binding_id: String,
    pub binding_name: String,
    pub container_id: String,
    pub container_name: String,
    pub reload_output: String,
    pub affected_sites: Vec<NginxAffectedSite>,
    pub unmatched_sites: Vec<String>,
    pub reloaded_unix_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingNginxTest {
    pub token: String,
    pub container_id: String,
    pub config_fingerprint: String,
    pub affected_sites: Vec<NginxAffectedSite>,
    pub unmatched_sites: Vec<String>,
    pub tested_unix_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct NginxRuntimeState {
    pub pending: HashMap<String, PendingNginxTest>,
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn nginx_config_fingerprint(output: &str) -> String {
    format!("{:016x}", fnv1a64(output.as_bytes()))
}

pub fn nginx_test_token(
    binding_id: &str,
    container_id: &str,
    config_fingerprint: &str,
    test_output: &str,
    tested_unix_ms: i64,
) -> String {
    let mut bytes = Vec::new();
    for part in [
        binding_id,
        container_id,
        config_fingerprint,
        test_output,
        &tested_unix_ms.to_string(),
    ] {
        bytes.extend_from_slice(part.as_bytes());
        bytes.push(b'\0');
    }
    format!("{:016x}", fnv1a64(&bytes))
}

#[derive(Debug, Clone)]
struct Block {
    server_index: Option<usize>,
}

struct Parser {
    servers: Vec<NginxServer>,
    config_files: Vec<String>,
    includes: Vec<String>,
    dynamic_includes: Vec<String>,
    warnings: Vec<String>,
    stack: Vec<Block>,
    tokens: Vec<String>,
    token: String,
    quote: Option<char>,
    escape: bool,
    current_file: Option<String>,
}

impl Parser {
    fn new() -> Self {
        Self {
            servers: Vec::new(),
            config_files: Vec::new(),
            includes: Vec::new(),
            dynamic_includes: Vec::new(),
            warnings: Vec::new(),
            stack: Vec::new(),
            tokens: Vec::new(),
            token: String::new(),
            quote: None,
            escape: false,
            current_file: None,
        }
    }

    fn active_server(&self) -> Option<usize> {
        self.stack.iter().rev().find_map(|block| block.server_index)
    }

    fn flush_token(&mut self) {
        if !self.token.is_empty() {
            self.tokens.push(std::mem::take(&mut self.token));
        }
    }

    fn mark_server_variable(&mut self, server_index: Option<usize>) {
        if let Some(index) = server_index {
            if let Some(server) = self.servers.get_mut(index) {
                server.uses_variables = true;
            }
        }
    }

    fn parse_directive(&mut self) {
        self.flush_token();
        if self.tokens.is_empty() {
            return;
        }
        let name = self.tokens[0].to_ascii_lowercase();
        let values = self.tokens[1..].to_vec();
        self.tokens.clear();
        match name.as_str() {
            "include" => {
                if !values.is_empty() {
                    let path = values.join(" ");
                    self.includes.push(path.clone());
                    if path.contains('*') || path.contains('?') {
                        if !self.dynamic_includes.contains(&path) {
                            self.dynamic_includes.push(path.clone());
                            self.warnings.push(format!(
                                "动态 include 未展开：{path}（需手动确认实际包含的配置）"
                            ));
                        }
                    }
                }
            }
            "listen" => {
                let server = self.active_server();
                if let Some(listen) = parse_listen(&values, &mut self.warnings) {
                    if listen.address.contains('$') || listen.raw.contains('$') {
                        self.mark_server_variable(server);
                    }
                    if let Some(index) = server {
                        if let Some(entry) = self.servers.get_mut(index) {
                            entry.listens.push(listen);
                        }
                    }
                }
            }
            "server_name" => {
                let server = self.active_server();
                if let Some(index) = server {
                    let server_ref = &mut self.servers[index];
                    for raw in values {
                        let value = raw.trim();
                        if value.is_empty() {
                            continue;
                        }
                        if value.contains('$') {
                            server_ref.uses_variables = true;
                        }
                        let normalized = value.to_ascii_lowercase();
                        if !server_ref
                            .server_names
                            .iter()
                            .any(|existing| existing == &normalized)
                        {
                            server_ref.server_names.push(normalized);
                        }
                    }
                }
            }
            "root" => {
                let server = self.active_server();
                if let Some(value) = values.first() {
                    let value = value.trim();
                    if !value.is_empty() {
                        if value.contains('$') {
                            self.mark_server_variable(server);
                        }
                        if let Some(index) = server {
                            if let Some(entry) = self.servers.get_mut(index) {
                                entry.roots.push(value.to_string());
                            }
                        }
                    }
                }
            }
            "proxy_pass" => {
                let server = self.active_server();
                if let Some(value) = values.first() {
                    let value = value.trim();
                    if !value.is_empty() {
                        if value.contains('$') {
                            self.mark_server_variable(server);
                        }
                        if let Some(index) = server {
                            if let Some(entry) = self.servers.get_mut(index) {
                                entry.proxy_passes.push(value.to_string());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn open_block(&mut self) {
        self.flush_token();
        let header = std::mem::take(&mut self.tokens);
        let first = header
            .first()
            .map(|value| value.to_ascii_lowercase())
            .unwrap_or_default();
        if first == "server" {
            let index = self.servers.len();
            self.servers.push(NginxServer {
                config_file: self.current_file.clone(),
                ..NginxServer::default()
            });
            self.stack.push(Block {
                server_index: Some(index),
            });
        } else {
            let server_index = self.active_server();
            self.stack.push(Block { server_index });
        }
    }

    fn close_block(&mut self) {
        self.flush_token();
        self.tokens.clear();
        if self.stack.pop().is_none() {
            self.warnings.push("Nginx 配置包含多余的结束花括号".into());
        }
    }

    fn finish(mut self) -> NginxConfigReport {
        self.flush_token();
        if !self.stack.is_empty() {
            self.warnings.push("Nginx 配置存在未闭合的配置块".into());
        }
        let uses_variables = self.servers.iter().any(|server| server.uses_variables);
        if self.servers.is_empty() {
            self.warnings
                .push("未解析到 server 块；配置可能为空、被动态包含或不是 Nginx HTTP 配置".into());
        }
        if uses_variables {
            self.warnings
                .push("配置包含变量（$...），相关上游或路径需手动确认".into());
        }
        NginxConfigReport {
            servers: self.servers,
            config_files: self.config_files,
            includes: self.includes,
            dynamic_includes: self.dynamic_includes,
            warnings: self.warnings,
            uses_variables,
        }
    }
}

fn parse_listen(values: &[String], warnings: &mut Vec<String>) -> Option<NginxListen> {
    let first = values.first()?.trim();
    let raw = values.join(" ");
    let mut ssl = false;
    let mut default_server = false;
    for value in values.iter().skip(1) {
        match value.to_ascii_lowercase().as_str() {
            "ssl" => ssl = true,
            "default_server" | "default" => default_server = true,
            other if other == "proxy_protocol" || other == "http2" || other == "quic" => {}
            _ => {}
        }
    }
    let mut address = first.to_string();
    let mut port = None;
    if first.starts_with('[') {
        if let Some(end) = first.find(']') {
            address = first[..=end].to_string();
            let rest = &first[end + 1..];
            if let Some(port_text) = rest.strip_prefix(':') {
                match port_text.parse::<u16>() {
                    Ok(value) if value > 0 => port = Some(value),
                    _ => warnings.push(format!("无法解析 listen 端口：{raw}")),
                }
            }
        } else {
            warnings.push(format!("无法解析 listen 地址：{raw}"));
        }
    } else if let Some((host, port_text)) = first.rsplit_once(':') {
        if !port_text.is_empty() && port_text.chars().all(|ch| ch.is_ascii_digit()) {
            address = host.to_string();
            match port_text.parse::<u16>() {
                Ok(value) if value > 0 => port = Some(value),
                _ => warnings.push(format!("无法解析 listen 端口：{raw}")),
            }
        } else {
            address = first.to_string();
        }
    } else if first.chars().all(|ch| ch.is_ascii_digit()) {
        address = "*".into();
        match first.parse::<u16>() {
            Ok(value) if value > 0 => port = Some(value),
            _ => warnings.push(format!("无法解析 listen 端口：{raw}")),
        }
    } else {
        address = first.to_string();
    }
    Some(NginxListen {
        raw,
        address,
        port,
        ssl,
        default_server,
    })
}

pub fn parse_nginx_dump(output: &str) -> NginxConfigReport {
    let mut parser = Parser::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("# configuration file ") {
            let file = rest.trim_end().trim_end_matches(':').trim();
            if !file.is_empty() {
                parser.current_file = Some(file.to_string());
                if !parser.config_files.iter().any(|existing| existing == file) {
                    parser.config_files.push(file.to_string());
                }
            }
            continue;
        }
        if trimmed.starts_with("nginx:") {
            continue;
        }
        for ch in line.chars() {
            if let Some(quote) = parser.quote {
                if parser.escape {
                    parser.token.push(ch);
                    parser.escape = false;
                } else if ch == '\\' {
                    parser.escape = true;
                } else if ch == quote {
                    parser.quote = None;
                } else {
                    parser.token.push(ch);
                }
                continue;
            }
            match ch {
                '#' => break,
                '"' | '\'' => {
                    parser.quote = Some(ch);
                }
                ' ' | '\t' => parser.flush_token(),
                ';' => parser.parse_directive(),
                '{' => parser.open_block(),
                '}' => parser.close_block(),
                other => parser.token.push(other),
            }
        }
        parser.flush_token();
    }
    parser.finish()
}

fn site_port(site: &DevNginxSite) -> Option<u16> {
    url::Url::parse(site.site_url.trim())
        .ok()
        .and_then(|url| url.port_or_known_default())
}

fn site_host(site: &DevNginxSite) -> Option<String> {
    url::Url::parse(site.site_url.trim())
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
}

fn server_name_matches(pattern: &str, host: &str) -> (bool, &'static str) {
    let pattern = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if pattern.is_empty() || pattern == "_" {
        return (false, "");
    }
    if pattern.starts_with('~') {
        return (false, "");
    }
    if let Some(suffix) = pattern.strip_prefix("*.") {
        let suffix_with_dot = format!(".{suffix}");
        return (
            host.ends_with(&suffix_with_dot) && host.len() > suffix_with_dot.len(),
            "通配 server_name",
        );
    }
    if let Some(suffix) = pattern.strip_prefix('.') {
        return (
            host == suffix || host.ends_with(&format!(".{suffix}")),
            "通配 server_name",
        );
    }
    (host == pattern, "server_name 精确匹配")
}

fn server_port_matches(server: &NginxServer, port: Option<u16>) -> bool {
    let Some(port) = port else {
        return false;
    };
    server.listens.iter().any(|listen| match listen.port {
        Some(listen_port) => listen_port == port,
        None => (port == 80 && !listen.ssl) || (port == 443 && listen.ssl),
    })
}

pub fn match_nginx_sites(
    report: &NginxConfigReport,
    config: &DevConfig,
    binding_id: &str,
) -> (Vec<NginxAffectedSite>, Vec<String>) {
    let mut affected = Vec::new();
    let mut unmatched = Vec::new();
    let binding_id = binding_id.trim();
    for site in &config.nginx_sites {
        if site.container_binding_id.trim() != binding_id {
            continue;
        }
        let host = site_host(site);
        let port = site_port(site);
        let mut matched_servers = Vec::new();
        let mut reasons: Vec<&'static str> = Vec::new();
        for (index, server) in report.servers.iter().enumerate() {
            let mut matched = false;
            let mut reason = "";
            if let Some(host) = host.as_deref() {
                for pattern in &server.server_names {
                    let (ok, why) = server_name_matches(pattern, host);
                    if ok {
                        matched = true;
                        reason = why;
                        break;
                    }
                }
            }
            if !matched && server.server_names.is_empty() && server_port_matches(server, port) {
                matched = true;
                reason = "未设置 server_name 的默认 server";
            }
            if matched {
                let label = if server.server_names.is_empty() {
                    format!("server #{}（默认）", index + 1)
                } else {
                    server.server_names.join(" ")
                };
                if !matched_servers.contains(&label) {
                    matched_servers.push(label);
                }
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
        }
        if matched_servers.is_empty() {
            unmatched.push(format!(
                "{}（{}）：未在 nginx 配置的 server_name 中匹配到站点主机名；可能由动态 include 或上游映射处理",
                site.name, site.site_url
            ));
        } else {
            affected.push(NginxAffectedSite {
                site_id: site.id.clone(),
                site_name: site.name.clone(),
                site_url: site.site_url.clone(),
                matched_servers,
                match_reason: reasons.join("、"),
            });
        }
    }
    (affected, unmatched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dev::{
        apply_create_container, apply_create_nginx_site, DevConfig, DevContainerDraft,
        DevNginxSiteDraft, DockerHost, NginxMode,
    };

    const SAMPLE: &str = r#"
nginx: the configuration file /etc/nginx/nginx.conf syntax is ok
nginx: configuration file /etc/nginx/nginx.conf test is successful
# configuration file /etc/nginx/nginx.conf:
user nginx;
events { worker_connections 1024; }
http {
  include /etc/nginx/conf.d/*.conf;
  map $http_upgrade $connection_upgrade { default upgrade; }
  server {
    listen 80 default_server;
    listen [::]:80;
    server_name shop.local .shop.local;
    root /usr/share/nginx/html;
    location /api/ {
      proxy_pass http://backend:3000;
    }
  }
  server {
    listen 443 ssl;
    server_name ~^api\..*$;
    root /var/www/$host;
    location / { proxy_pass http://api:$server_port; }
  }
}
# configuration file /etc/nginx/conf.d/static.conf:
server {
  listen 127.0.0.1:8088;
  server_name admin.shop.local *.static.local;
  location / { proxy_pass http://127.0.0.1:9000; }
}
"#;

    fn make_config(binding_id: &str) -> DevConfig {
        let config = DevConfig::default();
        let (mut config, _container) = apply_create_container(
            &config,
            DevContainerDraft {
                name: "共享 Nginx".into(),
                host: DockerHost::Windows,
                container_id: "container-full-id".into(),
                ..DevContainerDraft::default()
            },
        )
        .unwrap();
        config.containers[0].id = binding_id.to_string();
        let make_site = |name: &str, url: &str| {
            let mut draft = DevNginxSiteDraft::default();
            draft.name = name.into();
            draft.mode = NginxMode::SharedContainer;
            draft.container_binding_id = binding_id.into();
            draft.site_url = url.into();
            draft
        };
        let (config, _) =
            apply_create_nginx_site(&config, make_site("商城前台", "http://shop.local:8080/"))
                .unwrap();
        let (config, _) =
            apply_create_nginx_site(&config, make_site("管理端", "https://admin.shop.local/"))
                .unwrap();
        let (config, _) =
            apply_create_nginx_site(&config, make_site("帮助站", "http://help.other/shop"))
                .unwrap();
        config
    }

    #[test]
    fn parser_extracts_servers_listens_names_roots_upstreams_and_warnings() {
        let report = parse_nginx_dump(SAMPLE);
        assert_eq!(report.config_files.len(), 2);
        assert_eq!(report.servers.len(), 3, "{:#?}", report.servers);
        assert!(report
            .includes
            .contains(&"/etc/nginx/conf.d/*.conf".to_string()));
        assert_eq!(
            report.dynamic_includes,
            vec!["/etc/nginx/conf.d/*.conf".to_string()]
        );
        assert!(report.uses_variables);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("动态 include")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("包含变量")));

        let shop = &report.servers[0];
        assert_eq!(shop.config_file.as_deref(), Some("/etc/nginx/nginx.conf"));
        assert_eq!(shop.server_names, vec!["shop.local", ".shop.local"]);
        assert_eq!(shop.listens.len(), 2);
        assert!(shop.listens[0].default_server);
        assert_eq!(shop.listens[0].port, Some(80));
        assert!(!shop.listens[0].ssl);
        assert_eq!(shop.listens[1].address, "[::]");
        assert_eq!(shop.listens[1].port, Some(80));
        assert_eq!(shop.roots, vec!["/usr/share/nginx/html"]);
        assert_eq!(shop.proxy_passes, vec!["http://backend:3000"]);
        assert!(!shop.uses_variables);

        let api = &report.servers[1];
        assert!(api.uses_variables);
        assert_eq!(api.listens[0].port, Some(443));
        assert!(api.listens[0].ssl);
        assert_eq!(api.server_names, vec!["~^api\\..*$"]);
        assert_eq!(api.roots, vec!["/var/www/$host"]);
        assert_eq!(api.proxy_passes, vec!["http://api:$server_port"]);

        let admin = &report.servers[2];
        assert_eq!(
            admin.config_file.as_deref(),
            Some("/etc/nginx/conf.d/static.conf")
        );
        assert_eq!(admin.listens[0].address, "127.0.0.1");
        assert_eq!(admin.listens[0].port, Some(8088));
        assert_eq!(
            admin.server_names,
            vec!["admin.shop.local", "*.static.local"]
        );
    }

    #[test]
    fn parser_handles_empty_or_malformed_config_and_listen_formats() {
        let report = parse_nginx_dump(
            "nginx: configuration file /etc/nginx/nginx.conf test is successful\n",
        );
        assert!(report.servers.is_empty());
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("未解析到 server")));

        let report = parse_nginx_dump(
            "server { listen 8080; listen unix:/tmp/nginx.sock; listen [::1]:8443 ssl; } }",
        );
        assert_eq!(report.servers.len(), 1);
        assert_eq!(report.servers[0].listens[0].port, Some(8080));
        assert_eq!(report.servers[0].listens[1].port, None);
        assert_eq!(report.servers[0].listens[2].address, "[::1]");
        assert_eq!(report.servers[0].listens[2].port, Some(8443));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("多余")));

        let report = parse_nginx_dump("server { listen 80; ");
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("未闭合")));
    }

    #[test]
    fn matches_bound_sites_including_wildcards_and_reports_unmatched() {
        let config = make_config("binding-1");
        let report = parse_nginx_dump(SAMPLE);
        let (affected, unmatched) = match_nginx_sites(&report, &config, "binding-1");
        assert_eq!(affected.len(), 2, "{affected:#?}");
        let shop = affected
            .iter()
            .find(|site| site.site_name == "商城前台")
            .unwrap();
        assert!(shop
            .matched_servers
            .iter()
            .any(|server| server.contains("shop.local")));
        assert!(shop.match_reason.contains("精确匹配"));
        let admin = affected
            .iter()
            .find(|site| site.site_name == "管理端")
            .unwrap();
        assert!(admin
            .matched_servers
            .iter()
            .any(|server| server.contains("admin.shop.local")));
        assert_eq!(unmatched.len(), 1);
        assert!(unmatched[0].contains("帮助站"));
        assert!(match_nginx_sites(&report, &config, "other-binding")
            .0
            .is_empty());
    }

    #[test]
    fn default_server_without_server_name_matches_by_listen_port() {
        let report = parse_nginx_dump("server { listen 8080 default_server; root /srv; }");
        let config = make_config("binding-1");
        let (affected, _) = match_nginx_sites(&report, &config, "binding-1");
        let shop = affected
            .iter()
            .find(|site| site.site_name == "商城前台")
            .unwrap();
        assert!(shop.match_reason.contains("默认 server"));
        assert!(shop.matched_servers[0].contains("默认"));
    }

    #[test]
    fn token_is_stable_for_same_inputs_and_changes_with_fingerprint() {
        let report = parse_nginx_dump(SAMPLE);
        let fingerprint = nginx_config_fingerprint(SAMPLE);
        let token = nginx_test_token("binding", "cid", &fingerprint, "ok", 123);
        assert_eq!(
            token,
            nginx_test_token("binding", "cid", &fingerprint, "ok", 123)
        );
        assert_ne!(
            token,
            nginx_test_token("binding", "cid", &fingerprint, "ok", 124)
        );
        assert!(!report.servers.is_empty());
    }
}
