use backswitch_dev_toolchain::{NodeVersionPolicy, PackageManagerPolicy};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead, Write};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogRecord {
    pub project_id: String,
    pub task_id: String,
    pub seq: u64,
    pub run_id: u64,
    pub unix_ms: i64,
    pub stream: LogStream,
    pub text: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProcessState {
    Running,
    Stopping,
    Exited,
    Failed,
}

impl ProcessState {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Stopping)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessInfo {
    pub project_id: String,
    pub task_id: String,
    pub run_id: u64,
    pub pid: u32,
    pub state: ProcessState,
    pub exit_code: Option<i32>,
    pub started_unix_ms: i64,
    pub finished_unix_ms: Option<i64>,
    pub message: String,
    pub last_seq: u64,
    pub log_file: String,
}

impl ProcessInfo {
    pub fn is_active(&self) -> bool {
        self.state.is_active()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpawnRequest {
    pub project_id: String,
    pub task_id: String,
    pub working_dir: String,
    pub shell: String,
    pub node_bin_dir: Option<String>,
    pub local_bin_dir: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub use_pty: bool,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolveRequest {
    pub distro: String,
    pub project_id: String,
    pub task_id: String,
    pub working_dir: String,
    pub shell: String,
    pub nvm_dir: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    pub project_node_version: NodeVersionPolicy,
    pub task_node_version: NodeVersionPolicy,
    pub package_manager: PackageManagerPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResolvedTask {
    pub project_id: String,
    pub task_id: String,
    pub working_dir: String,
    pub shell: String,
    pub node_bin_dir: Option<String>,
    pub local_bin_dir: Option<String>,
    pub program: String,
    pub args: Vec<String>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        protocol: u32,
        client_version: String,
    },
    Resolve {
        request_id: u64,
        request: ResolveRequest,
    },
    Spawn {
        request_id: u64,
        request: SpawnRequest,
    },
    Stop {
        request_id: u64,
        project_id: String,
        task_id: String,
        run_id: Option<u64>,
        force: bool,
    },
    Stdin {
        request_id: u64,
        project_id: String,
        task_id: String,
        run_id: Option<u64>,
        data: String,
    },
    Resize {
        request_id: u64,
        project_id: String,
        task_id: String,
        run_id: Option<u64>,
        cols: u16,
        rows: u16,
    },
    AttachLogs {
        request_id: u64,
        project_id: String,
        task_id: String,
        run_id: Option<u64>,
        after_seq: u64,
        #[serde(default)]
        limit: Option<u32>,
    },
    List {
        request_id: u64,
    },
    Shutdown {
        request_id: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResponseData {
    Ack,
    Resolved {
        task: ResolvedTask,
    },
    Spawned {
        info: ProcessInfo,
    },
    Stopped {
        info: ProcessInfo,
    },
    Logs {
        info: Option<ProcessInfo>,
        records: Vec<LogRecord>,
        next_seq: u64,
        has_more: bool,
    },
    Processes {
        processes: Vec<ProcessInfo>,
    },
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello {
        protocol: u32,
        version: String,
        pid: u32,
    },
    Response {
        request_id: u64,
        #[serde(default)]
        data: Option<ResponseData>,
        #[serde(default)]
        error: Option<String>,
    },
    Log {
        record: LogRecord,
    },
    Process {
        info: ProcessInfo,
    },
}

pub fn write_message<W: Write, T: Serialize>(writer: &mut W, message: &T) -> io::Result<()> {
    let encoded = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if encoded.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "protocol message exceeds frame limit",
        ));
    }
    writer.write_all(&encoded)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

pub struct MessageReader<R: BufRead> {
    reader: R,
    line: Vec<u8>,
}

impl<R: BufRead> MessageReader<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            line: Vec::new(),
        }
    }

    pub fn read_message<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        loop {
            self.line.clear();
            let mut total = 0usize;
            loop {
                let available = self.reader.fill_buf()?;
                if available.is_empty() {
                    if total == 0 {
                        return Ok(None);
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "protocol message ended before newline",
                    ));
                }
                if let Some(index) = available.iter().position(|byte| *byte == b'\n') {
                    let take = index;
                    if total + take > MAX_FRAME_BYTES {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "protocol frame exceeds limit",
                        ));
                    }
                    self.line.extend_from_slice(&available[..take]);
                    self.reader.consume(take + 1);
                    break;
                }
                let take = available.len();
                if total + take > MAX_FRAME_BYTES {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "protocol frame exceeds limit",
                    ));
                }
                self.line.extend_from_slice(available);
                total += take;
                self.reader.consume(take);
            }
            while self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            if self.line.is_empty() {
                continue;
            }
            let message = serde_json::from_slice(&self.line)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            return Ok(Some(message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_roundtrip_through_reader() {
        let messages = vec![
            ClientMessage::Hello {
                protocol: PROTOCOL_VERSION,
                client_version: "test".into(),
            },
            ClientMessage::Spawn {
                request_id: 7,
                request: SpawnRequest {
                    project_id: "p1".into(),
                    task_id: "t1".into(),
                    working_dir: "/tmp/app".into(),
                    shell: "bash".into(),
                    node_bin_dir: None,
                    local_bin_dir: None,
                    program: "/usr/bin/node".into(),
                    args: vec!["a b".into(), "中文".into()],
                    use_pty: true,
                    cols: Some(120),
                    rows: Some(40),
                    env: vec![("A".into(), "B".into())],
                },
            },
            ClientMessage::Shutdown { request_id: 99 },
        ];
        let mut bytes = Vec::new();
        for message in &messages {
            write_message(&mut bytes, message).unwrap();
        }
        let mut reader = MessageReader::new(Cursor::new(bytes));
        let first: ClientMessage = reader.read_message().unwrap().unwrap();
        let second: ClientMessage = reader.read_message().unwrap().unwrap();
        let third: ClientMessage = reader.read_message().unwrap().unwrap();
        assert!(reader.read_message::<ClientMessage>().unwrap().is_none());
        assert!(matches!(first, ClientMessage::Hello { .. }));
        match second {
            ClientMessage::Spawn {
                request_id,
                request,
            } => {
                assert_eq!(request_id, 7);
                assert_eq!(request.args, vec!["a b", "中文"]);
                assert!(request.use_pty);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(third, ClientMessage::Shutdown { request_id: 99 }));
    }

    #[test]
    fn oversized_frame_is_rejected() {
        let bytes = vec![b'a'; MAX_FRAME_BYTES + 2];
        let mut reader = MessageReader::new(Cursor::new(bytes));
        let error = reader
            .read_message::<ClientMessage>()
            .expect_err("oversized frame should fail");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn log_record_contains_escaped_newline_text() {
        let record = LogRecord {
            project_id: "p".into(),
            task_id: "t".into(),
            seq: 1,
            run_id: 2,
            unix_ms: 3,
            stream: LogStream::Stderr,
            text: "line1\nline2".into(),
            truncated: false,
        };
        let mut bytes = Vec::new();
        write_message(&mut bytes, &record).unwrap();
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
        let mut reader = MessageReader::new(Cursor::new(bytes));
        let decoded: LogRecord = reader.read_message().unwrap().unwrap();
        assert_eq!(decoded, record);
    }
}
