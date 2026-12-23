use crate::model::{LogClearResult, LogCursors, LogEntry, LogLevel, LogPage, LogSource};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const PAGE_SIZE: usize = 500;

#[derive(Debug, Clone)]
pub struct LogState {
    pub entries: Vec<LogEntry>,
    pub cleared_through: LogCursors,
    pub capacity: usize,
    pub limit: usize,
}

impl Default for LogState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            cleared_through: LogCursors::default(),
            capacity: 0,
            limit: 500,
        }
    }
}

impl LogState {
    pub fn configure(&mut self, limit: usize) {
        self.limit = limit;
        self.entries = trim_entries(self.entries.clone(), limit);
    }

    pub fn apply_page(&mut self, page: &LogPage) {
        let next = LogCursors {
            runtime: self
                .cleared_through
                .runtime
                .max(page.cleared_through.runtime),
            caddy: self.cleared_through.caddy.max(page.cleared_through.caddy),
        };
        if page.capacity > 0 {
            self.capacity = page.capacity;
        }
        self.merge(page.entries.clone(), Some(next));
    }

    pub fn apply_clear(&mut self, result: &LogClearResult) {
        let sources: Vec<LogSource> = match result.source {
            Some(source) => vec![source],
            None => vec![LogSource::Runtime, LogSource::Caddy],
        };
        for source in sources {
            match source {
                LogSource::Runtime => {
                    self.cleared_through.runtime =
                        self.cleared_through.runtime.max(result.through_id);
                }
                LogSource::Caddy => {
                    self.cleared_through.caddy = self.cleared_through.caddy.max(result.through_id);
                }
            }
        }
        let cleared_through = self.cleared_through;
        self.entries.retain(|entry| {
            let source = log_source(entry);
            if entry.id > 0 {
                entry.id > cleared_watermark(&cleared_through, source)
            } else {
                result
                    .source
                    .is_none_or(|cleared| log_source_eq(cleared, source))
            }
        });
    }

    pub fn merge(&mut self, incoming: Vec<LogEntry>, cleared_through: Option<LogCursors>) {
        let mut cleared = self.cleared_through;
        let mut cleared_boosted = false;
        if let Some(next) = cleared_through {
            let before = cleared;
            cleared.runtime = cleared.runtime.max(next.runtime);
            cleared.caddy = cleared.caddy.max(next.caddy);
            cleared_boosted = before != cleared;
        }
        self.cleared_through = cleared;
        let incoming: Vec<LogEntry> = incoming
            .into_iter()
            .filter(|entry| {
                entry.id == 0 || entry.id > cleared_watermark(&cleared, log_source(entry))
            })
            .collect();
        if incoming.is_empty() {
            if cleared_boosted {
                self.entries.retain(|entry| {
                    entry.id == 0 || entry.id > cleared_watermark(&cleared, log_source(entry))
                });
            }
            return;
        }
        let last_id = self.entries.last().map(|entry| entry.id).unwrap_or(0);
        let appendable = !cleared_boosted
            && incoming.iter().enumerate().all(|(index, entry)| {
                entry.id > last_id && (index == 0 || incoming[index - 1].id < entry.id)
            })
            && incoming.iter().all(|entry| entry.id > 0);
        if appendable {
            let mut entries = self.entries.clone();
            entries.extend(incoming);
            self.entries = trim_entries(entries, self.limit);
            return;
        }
        let mut map: BTreeMap<String, LogEntry> = BTreeMap::new();
        for entry in self.entries.clone().into_iter().chain(incoming) {
            if entry.id > 0 && entry.id <= cleared_watermark(&cleared, log_source(&entry)) {
                continue;
            }
            map.insert(log_identity(&entry), entry);
        }
        let mut entries: Vec<LogEntry> = map.into_values().collect();
        entries.sort_by(compare_logs);
        self.entries = trim_entries(entries, self.limit);
    }
}

fn log_source_eq(a: LogSource, b: LogSource) -> bool {
    matches!(
        (a, b),
        (LogSource::Runtime, LogSource::Runtime) | (LogSource::Caddy, LogSource::Caddy)
    )
}

fn cleared_watermark(cleared: &LogCursors, source: LogSource) -> u64 {
    match source {
        LogSource::Runtime => cleared.runtime,
        LogSource::Caddy => cleared.caddy,
    }
}

fn trim_entries(entries: Vec<LogEntry>, limit: usize) -> Vec<LogEntry> {
    let mut runtime = 0usize;
    let mut caddy = 0usize;
    let mut retained = Vec::new();
    for entry in entries.into_iter().rev() {
        let count = match log_source(&entry) {
            LogSource::Runtime => &mut runtime,
            LogSource::Caddy => &mut caddy,
        };
        if *count >= limit {
            continue;
        }
        *count += 1;
        retained.push(entry);
    }
    retained.reverse();
    retained
}

fn compare_logs(a: &LogEntry, b: &LogEntry) -> std::cmp::Ordering {
    if a.id > 0 && b.id > 0 {
        a.id.cmp(&b.id)
    } else {
        a.timestamp.cmp(&b.timestamp)
    }
}

pub fn log_source(log: &LogEntry) -> LogSource {
    if log.category == "caddy" {
        LogSource::Caddy
    } else {
        LogSource::Runtime
    }
}

pub fn log_identity(log: &LogEntry) -> String {
    if log.id > 0 {
        return format!("id:{}", log.id);
    }
    serde_json::to_string(&(
        log.timestamp.to_rfc3339(),
        log.level.to_string(),
        &log.category,
        &log.message,
        &log.data,
    ))
    .unwrap_or_default()
}

pub fn log_data(log: &LogEntry) -> Option<&serde_json::Map<String, Value>> {
    log.data.as_ref().and_then(Value::as_object)
}

pub fn next_log_watermark(page: &LogPage, current: u64) -> u64 {
    let last = page
        .entries
        .iter()
        .map(|entry| entry.id)
        .max()
        .unwrap_or(0)
        .max(current);
    if page.has_more {
        last
    } else {
        last.max(page.latest_id)
    }
}

pub fn log_page_needs_reconcile(
    page: &LogPage,
    watermark: u64,
    capacity: Option<usize>,
    cleared: LogCursors,
) -> bool {
    if capacity.is_some_and(|capacity| page.capacity != capacity) {
        return true;
    }
    if page.cleared_through.runtime > cleared.runtime || page.cleared_through.caddy > cleared.caddy
    {
        return true;
    }
    watermark > 0
        && page
            .earliest_id
            .is_some_and(|earliest| earliest > watermark + 1)
}

#[derive(Debug, Clone)]
pub struct ProxyRequest {
    pub log: LogEntry,
    pub project: Option<String>,
    pub environment: Option<String>,
    pub backend: Option<String>,
    pub method: String,
    pub uri: String,
    pub status: Option<u16>,
    pub duration_ms: Option<f64>,
    pub client: Option<String>,
}

fn metadata(data: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    let value = data.get(key)?.as_str()?;
    if value.is_empty() {
        return None;
    }
    if data.get("cpt_metadata_encoding").and_then(Value::as_str) == Some("url") {
        let decoded: String = url::form_urlencoded::parse(format!("v={value}").as_bytes())
            .next()
            .map(|(_, value)| value.into_owned())
            .unwrap_or_else(|| value.to_string());
        Some(decoded)
    } else {
        Some(value.to_string())
    }
}

pub fn proxy_request(log: &LogEntry) -> Option<ProxyRequest> {
    let data = log_data(log)?;
    if log.category != "caddy" {
        return None;
    }
    if !data
        .get("logger")
        .and_then(Value::as_str)
        .is_some_and(|logger| logger.starts_with("http.log.access"))
    {
        return None;
    }
    let request = data
        .get("request")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let text = |value: Option<&Value>| -> Option<String> {
        value
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(String::from)
    };
    Some(ProxyRequest {
        log: log.clone(),
        project: metadata(data, "cpt_project"),
        environment: metadata(data, "cpt_environment"),
        backend: metadata(data, "cpt_backend"),
        method: text(request.get("method")).unwrap_or_else(|| "HTTP".into()),
        uri: text(data.get("cpt_original_uri"))
            .or_else(|| text(request.get("uri")))
            .unwrap_or_else(|| "/".into()),
        status: data
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|value| u16::try_from(value).ok()),
        duration_ms: data
            .get("duration")
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
            .map(|value| value * 1000.0),
        client: text(request.get("client_ip")).or_else(|| text(request.get("remote_ip"))),
    })
}

pub fn filter_requests<'a>(
    requests: &'a [ProxyRequest],
    project: Option<&str>,
    query: &str,
    failures_only: bool,
) -> Vec<&'a ProxyRequest> {
    let search = query.trim().to_lowercase();
    requests
        .iter()
        .filter(|request| {
            (!failures_only || request.status.is_some_and(|status| status >= 400))
                && project.is_none_or(|project| request.project.as_deref() == Some(project))
                && (search.is_empty()
                    || [
                        request.project.clone().unwrap_or_default(),
                        request.environment.clone().unwrap_or_default(),
                        request.backend.clone().unwrap_or_default(),
                        request.method.clone(),
                        request.uri.clone(),
                        request
                            .status
                            .map(|status| status.to_string())
                            .unwrap_or_default(),
                        request.client.clone().unwrap_or_default(),
                    ]
                    .join(" ")
                    .to_lowercase()
                    .contains(&search))
        })
        .collect()
}

pub fn is_routine_log(log: &LogEntry) -> bool {
    if log.level == LogLevel::Warn || log.level == LogLevel::Error {
        return false;
    }
    let data = log_data(log);
    if data
        .and_then(|data| data.get("status"))
        .and_then(Value::as_u64)
        .is_some_and(|status| status >= 400)
    {
        return false;
    }
    if log.level == LogLevel::Debug {
        return true;
    }
    if log.category != "caddy" {
        return false;
    }
    let Some(data) = data else {
        return false;
    };
    if data.get("logger").and_then(Value::as_str) != Some("admin.api")
        || data.get("msg").and_then(Value::as_str) != Some("received request")
    {
        return false;
    }
    let request = data.get("request").and_then(Value::as_object);
    let method = data.get("method").and_then(Value::as_str).or_else(|| {
        request
            .and_then(|request| request.get("method"))
            .and_then(Value::as_str)
    });
    let uri = data
        .get("uri")
        .and_then(Value::as_str)
        .or_else(|| {
            request
                .and_then(|request| request.get("uri"))
                .and_then(Value::as_str)
        })
        .unwrap_or("");
    method == Some("GET")
        && uri
            .split('?')
            .next()
            .is_some_and(|path| path == "/config" || path == "/config/")
}

pub fn is_problem_log(log: &LogEntry) -> bool {
    log.level == LogLevel::Warn
        || log.level == LogLevel::Error
        || log_data(log)
            .and_then(|data| data.get("status"))
            .and_then(Value::as_u64)
            .is_some_and(|status| status >= 400)
}

pub fn filter_logs<'a>(
    logs: &'a [LogEntry],
    source: LogSource,
    query: &str,
    level: &str,
    show_routine: bool,
) -> Vec<&'a LogEntry> {
    let search = query.trim().to_lowercase();
    logs.iter()
        .filter(|log| {
            log_source_eq(log_source(log), source)
                && (show_routine || !is_routine_log(log))
                && match level {
                    "all" => true,
                    "problems" => is_problem_log(log),
                    value => log.level.to_string() == value,
                }
                && (search.is_empty()
                    || format!(
                        "{} {} {}",
                        log.message,
                        log.category,
                        log.data.as_ref().map(Value::to_string).unwrap_or_default()
                    )
                    .to_lowercase()
                    .contains(&search))
        })
        .collect()
}

#[derive(Debug, Clone)]
pub struct LogGroup {
    pub key: String,
    pub log: LogEntry,
    pub first_timestamp: DateTime<Utc>,
    pub count: usize,
}

fn stable_data(value: &Value, root: bool) -> Value {
    match value {
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| stable_data(item, false)).collect())
        }
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (key, item) in map {
                if root && matches!(key.as_str(), "ts" | "time" | "timestamp") {
                    continue;
                }
                sorted.insert(key.clone(), stable_data(item, false));
            }
            Value::Object(sorted.into_iter().collect())
        }
        other => other.clone(),
    }
}

pub fn group_logs(logs: &[&LogEntry], merge_repeated: bool) -> Vec<LogGroup> {
    let mut groups: Vec<LogGroup> = Vec::new();
    let mut previous_signature: Option<String> = None;
    for log in logs {
        let access = log_data(log)
            .and_then(|data| data.get("logger"))
            .and_then(Value::as_str)
            .is_some_and(|logger| logger.starts_with("http.log.access"));
        if !merge_repeated || access {
            groups.push(LogGroup {
                key: log_identity(log),
                log: (*log).clone(),
                first_timestamp: log.timestamp,
                count: 1,
            });
            previous_signature = None;
            continue;
        }
        let signature = serde_json::to_string(&(
            log.level.to_string(),
            &log.category,
            &log.message,
            log.data.as_ref().map(|data| stable_data(data, true)),
        ))
        .unwrap_or_default();
        if previous_signature.as_deref() == Some(signature.as_str()) {
            if let Some(previous) = groups.last_mut() {
                previous.count += 1;
                previous.log = (*log).clone();
            }
        } else {
            groups.push(LogGroup {
                key: log_identity(log),
                log: (*log).clone(),
                first_timestamp: log.timestamp,
                count: 1,
            });
            previous_signature = Some(signature);
        }
    }
    groups
}

pub fn format_log_text(log: &LogEntry) -> String {
    match &log.data {
        Some(data) => format!(
            "{} [{}] [{}] {}\n{}",
            log.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
            log.level,
            log.category,
            log.message,
            serde_json::to_string_pretty(data).unwrap_or_default()
        ),
        None => format!(
            "{} [{}] [{}] {}",
            log.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
            log.level,
            log.category,
            log.message
        ),
    }
}

pub fn format_time(timestamp: &DateTime<Utc>) -> String {
    timestamp
        .with_timezone(&Local)
        .format("%H:%M:%S")
        .to_string()
}

pub fn format_datetime(timestamp: &DateTime<Utc>) -> String {
    timestamp
        .with_timezone(&Local)
        .format("%m-%d %H:%M:%S")
        .to_string()
}

pub fn format_uptime(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} 秒")
    } else if seconds < 3600 {
        format!("{} 分钟", seconds / 60)
    } else {
        format!("{} 小时 {} 分钟", seconds / 3600, (seconds % 3600) / 60)
    }
}

pub fn category_label(category: &str) -> &str {
    match category {
        "system" => "软件",
        "proxy" => "代理配置",
        "health" => "后端检查",
        "caddy" => "Caddy",
        other => other,
    }
}

pub fn count_unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn entry(id: u64, level: LogLevel, category: &str, message: &str) -> LogEntry {
        LogEntry {
            id,
            timestamp: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, id as u32).unwrap(),
            level,
            category: category.into(),
            message: message.into(),
            data: None,
        }
    }

    #[test]
    fn merge_filters_cleared_ids_and_keeps_per_source_limit() {
        let mut state = LogState {
            limit: 2,
            ..Default::default()
        };
        state.merge(
            vec![
                entry(1, LogLevel::Info, "system", "a"),
                entry(2, LogLevel::Info, "caddy", "b"),
                entry(3, LogLevel::Info, "system", "c"),
            ],
            None,
        );
        assert_eq!(state.entries.len(), 3);
        let cleared = LogClearResult {
            source: Some(LogSource::Runtime),
            through_id: 3,
        };
        state.apply_clear(&cleared);
        assert_eq!(state.entries.len(), 1);
        assert_eq!(state.entries[0].id, 2);
        state.merge(vec![entry(3, LogLevel::Info, "system", "late")], None);
        assert!(state.entries.iter().all(|entry| entry.id != 3));
    }

    #[test]
    fn grouping_merges_repeated_software_events_but_not_access_logs() {
        let logs = [
            entry(1, LogLevel::Info, "system", "same"),
            entry(2, LogLevel::Info, "system", "same"),
            entry(3, LogLevel::Info, "caddy", "access"),
        ];
        let groups = group_logs(&logs.iter().collect::<Vec<_>>(), true);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].count, 2);
        assert_eq!(groups[1].count, 1);
    }

    #[test]
    fn proxy_requests_decode_captured_metadata() {
        let mut log = entry(1, LogLevel::Info, "caddy", "请求");
        log.data = Some(serde_json::json!({
            "logger": "http.log.access",
            "cpt_metadata_encoding": "url",
            "cpt_project": "shop",
            "cpt_environment": "dev",
            "cpt_backend": "http%3A%2F%2F127.0.0.1%3A3000",
            "cpt_original_uri": "/api?a=1",
            "request": {"method": "GET", "uri": "/v1/api", "client_ip": "127.0.0.1"},
            "status": 500,
            "duration": 0.25
        }));
        let request = proxy_request(&log).unwrap();
        assert_eq!(request.project.as_deref(), Some("shop"));
        assert_eq!(request.backend.as_deref(), Some("http://127.0.0.1:3000"));
        assert_eq!(request.uri, "/api?a=1");
        assert_eq!(request.status, Some(500));
        assert_eq!(request.duration_ms, Some(250.0));
        assert!(is_problem_log(&log));
    }
}
