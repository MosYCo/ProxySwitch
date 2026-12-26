use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::Ipv6Addr;
use std::path::Path;

fn default_protocol() -> String {
    "tcp".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct HostPortEntry {
    pub address: String,
    pub port: u16,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default = "default_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub associated_task: Option<String>,
}

impl HostPortEntry {
    pub fn display_address(&self) -> String {
        if self.address.contains(':') && !self.address.starts_with('[') {
            format!("[{}]:{}", self.address, self.port)
        } else {
            format!("{}:{}", self.address, self.port)
        }
    }

    pub fn display_process(&self) -> String {
        match (&self.process, self.pid) {
            (Some(process), Some(pid)) => format!("{process} (PID {pid})"),
            (Some(process), None) => process.clone(),
            (None, Some(pid)) => format!("PID {pid}"),
            (None, None) => "进程未知".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcListeningSocket {
    pub address: String,
    pub port: u16,
    pub inode: String,
}

pub fn parse_proc_net_tcp(text: &str, ipv6: bool) -> Vec<ProcListeningSocket> {
    let mut sockets = Vec::new();
    for line in text.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 10 {
            continue;
        }
        if !fields[3].eq_ignore_ascii_case("0A") {
            continue;
        }
        let Some((address_hex, port_hex)) = fields[1].split_once(':') else {
            continue;
        };
        let Ok(port) = u16::from_str_radix(port_hex, 16) else {
            continue;
        };
        let address = if ipv6 {
            match parse_ipv6_hex(address_hex) {
                Some(address) => address,
                None => continue,
            }
        } else {
            match parse_ipv4_hex(address_hex) {
                Some(address) => address,
                None => continue,
            }
        };
        sockets.push(ProcListeningSocket {
            address,
            port,
            inode: fields[9].to_string(),
        });
    }
    sockets
}

fn parse_ipv4_hex(text: &str) -> Option<String> {
    if text.len() != 8 {
        return None;
    }
    let value = u32::from_str_radix(text, 16).ok()?;
    let bytes = value.to_le_bytes();
    Some(format!(
        "{}.{}.{}.{}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    ))
}

fn parse_ipv6_hex(text: &str) -> Option<String> {
    if text.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for index in 0..4 {
        let chunk = &text[index * 8..(index + 1) * 8];
        let value = u32::from_str_radix(chunk, 16).ok()?;
        bytes[index * 4..(index + 1) * 4].copy_from_slice(&value.to_le_bytes());
    }
    Some(Ipv6Addr::from(bytes).to_string())
}

fn collect_socket_pids(inodes: &HashSet<String>) -> HashMap<String, (u32, String)> {
    let mut owners = HashMap::new();
    if inodes.is_empty() {
        return owners;
    }
    let Ok(entries) = fs::read_dir("/proc") else {
        return owners;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = fs::read_dir(&fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else {
                continue;
            };
            let target = target.to_string_lossy();
            let Some(inode) = target
                .strip_prefix("socket:[")
                .and_then(|rest| rest.strip_suffix(']'))
            else {
                continue;
            };
            if !inodes.contains(inode) {
                continue;
            }
            owners.entry(inode.to_string()).or_insert_with(|| {
                let process =
                    fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("comm"))
                        .ok()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty());
                (pid, process.unwrap_or_else(|| "未知进程".into()))
            });
        }
    }
    owners
}

pub fn scan_local_ports() -> Result<Vec<HostPortEntry>, String> {
    let mut sockets = Vec::new();
    let mut any_file = false;
    for (path, ipv6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        match fs::read_to_string(path) {
            Ok(text) => {
                any_file = true;
                sockets.extend(parse_proc_net_tcp(&text, ipv6));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                if path == "/proc/net/tcp" {
                    return Err(format!("无法读取 {path}：{error}"));
                }
            }
        }
    }
    if !any_file {
        return Err("当前环境没有 /proc/net/tcp，无法列举监听端口".into());
    }
    let inodes: HashSet<String> = sockets.iter().map(|socket| socket.inode.clone()).collect();
    let owners = collect_socket_pids(&inodes);
    let mut entries: Vec<HostPortEntry> = sockets
        .into_iter()
        .map(|socket| {
            let (pid, process) = match owners.get(&socket.inode) {
                Some((pid, process)) => (Some(*pid), Some(process.clone())),
                None => (None, None),
            };
            HostPortEntry {
                address: socket.address,
                port: socket.port,
                pid,
                process,
                protocol: "tcp".into(),
                associated_task: None,
            }
        })
        .collect();
    entries.sort_by(|a, b| {
        a.port
            .cmp(&b.port)
            .then_with(|| a.address.cmp(&b.address))
            .then_with(|| a.pid.cmp(&b.pid))
    });
    entries.dedup_by(|a, b| {
        a.address == b.address && a.port == b.port && a.pid == b.pid && a.protocol == b.protocol
    });
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_tcp_ipv4_and_ipv6_listening_entries() {
        let sample = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11111 1 0 100 0 0 10 0\n   1: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 22222 1 0 100 0 0 10 0\n   2: 0100007F:2328 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 33333 1 0 100 0 0 10 0\n";
        let parsed = parse_proc_net_tcp(sample, false);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].address, "127.0.0.1");
        assert_eq!(parsed[0].port, 8080);
        assert_eq!(parsed[0].inode, "11111");
        assert_eq!(parsed[1].address, "0.0.0.0");
        assert_eq!(parsed[1].port, 80);

        let sample_v6 = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 00000000000000000000000001000000:1538 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 44444 1 0 100 0 0 10 0\n   1: 0000000000000000FFFF00000100007F:0050 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 55555 1 0 100 0 0 10 0\n";
        let parsed_v6 = parse_proc_net_tcp(sample_v6, true);
        assert_eq!(parsed_v6.len(), 2);
        assert_eq!(parsed_v6[0].address, "::1");
        assert_eq!(parsed_v6[0].port, 5432);
        assert_eq!(parsed_v6[1].address, "::ffff:127.0.0.1");
        assert_eq!(parsed_v6[1].port, 80);
    }

    #[test]
    fn formats_host_port_display_and_scan_does_not_error_when_proc_exists() {
        let entry = HostPortEntry {
            address: "::1".into(),
            port: 3000,
            pid: Some(42),
            process: Some("node".into()),
            protocol: "tcp".into(),
            associated_task: None,
        };
        assert_eq!(entry.display_address(), "[::1]:3000");
        assert_eq!(entry.display_process(), "node (PID 42)");
        assert!(scan_local_ports().is_ok());
    }
}
