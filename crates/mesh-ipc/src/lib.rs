use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use thiserror::Error;

pub const SOCKET_ENV: &str = "FREEBORN_MESH_SOCKET";
pub const DEFAULT_SOCKET_PATH: &str = "/tmp/freeborn-meshd.sock";
pub const MAX_REQUEST_BYTES: usize = 65_536;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub command: String,
    pub value: Option<String>,
}

impl Request {
    pub fn status() -> Self {
        Self {
            command: "status".into(),
            value: None,
        }
    }

    pub fn status_json() -> Self {
        Self {
            command: "status_json".into(),
            value: None,
        }
    }

    pub fn pair(peer_id: impl Into<String>) -> Self {
        Self {
            command: "pair".into(),
            value: Some(peer_id.into()),
        }
    }

    pub fn unpair(peer_id: impl Into<String>) -> Self {
        Self {
            command: "unpair".into(),
            value: Some(peer_id.into()),
        }
    }

    pub fn discover(enabled: bool) -> Self {
        Self {
            command: "discover".into(),
            value: Some(if enabled { "on" } else { "off" }.into()),
        }
    }

    pub fn nearby() -> Self {
        Self {
            command: "nearby".into(),
            value: None,
        }
    }

    pub fn messages_list(peer_id: Option<String>) -> Self {
        Self {
            command: "messages.list".into(),
            value: peer_id,
        }
    }

    pub fn messages_clear(peer_id: Option<String>) -> Self {
        Self {
            command: "messages.clear".into(),
            value: peer_id,
        }
    }

    pub fn storage_get_mode() -> Self {
        Self {
            command: "storage.get_mode".into(),
            value: None,
        }
    }

    pub fn storage_set_mode(req: &StorageSetRequest) -> Result<Self, serde_json::Error> {
        Ok(Self {
            command: "storage.set_mode".into(),
            value: Some(serde_json::to_string(req)?),
        })
    }

    pub fn relay(enabled: bool) -> Self {
        Self {
            command: "relay".into(),
            value: Some(if enabled { "on" } else { "off" }.into()),
        }
    }

    pub fn send(payload: &SendPayload) -> Result<Self, serde_json::Error> {
        Ok(Self {
            command: "send".into(),
            value: Some(serde_json::to_string(payload)?),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SendPayload {
    pub peer_id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<SocketAddr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_certificate_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_secs: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StatusReport {
    pub state: String,
    pub protocol_version: u32,
    pub peer_id: Option<String>,
    pub paired_peers: Vec<String>,
    pub relay_enabled: bool,
    pub relay_state: String,
    pub policy_managed: bool,
    pub quic_enabled: bool,
    pub transport_session: String,
    pub last_negotiated_group: Option<String>,
    pub tun_address: Option<String>,
    pub tun_mode: Option<String>,
    pub tun_peer_routes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_fingerprint: Option<String>,
    pub raw_status: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct NearbyPeer {
    pub peer_id: String,
    pub name: String,
    pub addr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert_fingerprint: Option<String>,
    pub last_seen_secs: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: u64,
    pub peer_id: String,
    pub direction: String,
    pub text: String,
    pub timestamp_ms: u64,
    pub transport: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStorageMode {
    #[default]
    Encrypted,
    RamOnly,
    Unencrypted,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StorageSetRequest {
    pub mode: MessageStorageMode,
    #[serde(default)]
    pub migrate: bool,
    #[serde(default = "default_true")]
    pub wipe_disk: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StorageModeResponse {
    pub mode: MessageStorageMode,
    pub disk_files_present: bool,
}

pub fn resolve_socket_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    if let Some(path) = std::env::var_os(SOCKET_ENV)
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    PathBuf::from(DEFAULT_SOCKET_PATH)
}

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC request exceeds maximum size of {MAX_REQUEST_BYTES} bytes")]
    RequestTooLarge,
    #[error("IPC response exceeds maximum size of {MAX_RESPONSE_BYTES} bytes")]
    ResponseTooLarge,
    #[error("IPC request timed out")]
    Timeout,
    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("IPC JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("daemon returned error: {0}")]
    Daemon(String),
}

/// Local IPC client for `freeborn-meshd` over a Unix domain socket.
///
/// Future Windows support will provide a named-pipe backend behind `#[cfg(windows)]`.
#[cfg(unix)]
#[derive(Clone, Debug)]
pub struct MeshClient {
    socket_path: PathBuf,
    timeout: Duration,
}

#[cfg(unix)]
impl MeshClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            timeout: DEFAULT_IPC_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub async fn connect(&self) -> Result<tokio::net::UnixStream, IpcError> {
        tokio::time::timeout(
            self.timeout,
            tokio::net::UnixStream::connect(&self.socket_path),
        )
        .await
        .map_err(|_| IpcError::Timeout)?
        .map_err(IpcError::Io)
    }

    pub async fn send_request(&self, request: &Request) -> Result<Response, IpcError> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let mut encoded = serde_json::to_vec(request)?;
        encoded.push(b'\n');
        if encoded.len() > MAX_REQUEST_BYTES {
            return Err(IpcError::RequestTooLarge);
        }

        let response = tokio::time::timeout(self.timeout, async {
            let stream = tokio::net::UnixStream::connect(&self.socket_path).await?;
            let (read_half, mut write_half) = stream.into_split();
            write_half.write_all(&encoded).await?;
            write_half.flush().await?;

            let mut reader = BufReader::new(read_half);
            let mut line = Vec::with_capacity(256);
            let mut total = 0usize;
            loop {
                let available = reader.fill_buf().await?;
                if available.is_empty() {
                    break;
                }
                let pos = available.iter().position(|&b| b == b'\n');
                let take = pos.map_or(available.len(), |idx| idx + 1);
                total = total.saturating_add(take);
                if total > MAX_RESPONSE_BYTES {
                    return Err(IpcError::ResponseTooLarge);
                }
                line.extend_from_slice(&available[..take]);
                reader.consume(take);
                if pos.is_some() {
                    break;
                }
            }
            let parsed: Response = serde_json::from_slice(&line)?;
            Ok(parsed)
        })
        .await
        .map_err(|_| IpcError::Timeout)??;
        Ok(response)
    }

    pub async fn status(&self) -> Result<Response, IpcError> {
        self.send_request(&Request::status()).await
    }

    pub async fn status_json(&self) -> Result<StatusReport, IpcError> {
        let response = self.send_request(&Request::status_json()).await?;
        if !response.ok {
            return Err(IpcError::Daemon(response.message));
        }
        Ok(serde_json::from_str(&response.message)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_matches_legacy_wire_format() {
        let req: Request = serde_json::from_str(r#"{"command":"status","value":null}"#).unwrap();
        assert_eq!(req, Request::status());

        let pair = Request::pair("aa".repeat(32));
        let json = serde_json::to_string(&pair).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), pair);

        let relay_on = Request::relay(true);
        assert_eq!(relay_on.value.as_deref(), Some("on"));
        let relay_off = Request::relay(false);
        assert_eq!(relay_off.value.as_deref(), Some("off"));
    }

    #[test]
    fn send_payload_roundtrip_and_optional_fields() {
        let relay_payload = SendPayload {
            peer_id: "01".repeat(32),
            message: "hello relay".into(),
            address: None,
            server_name: None,
            peer_certificate_pem: None,
            ttl_secs: None,
        };
        let encoded = serde_json::to_string(&relay_payload).unwrap();
        assert!(!encoded.contains("address"));
        assert_eq!(
            serde_json::from_str::<SendPayload>(&encoded).unwrap(),
            relay_payload
        );

        let direct_payload = SendPayload {
            peer_id: "02".repeat(32),
            message: "hello direct".into(),
            address: Some("127.0.0.1:443".parse().unwrap()),
            server_name: Some("localhost".into()),
            peer_certificate_pem: Some("-----BEGIN CERTIFICATE-----\n".into()),
            ttl_secs: Some(60),
        };
        let req = Request::send(&direct_payload).unwrap();
        assert_eq!(req.command, "send");
        let decoded: SendPayload = serde_json::from_str(req.value.as_deref().unwrap()).unwrap();
        assert_eq!(decoded, direct_payload);
    }

    #[test]
    fn status_report_roundtrip() {
        let report = StatusReport {
            state: "ready".into(),
            protocol_version: IPC_PROTOCOL_VERSION,
            peer_id: Some("ab".repeat(32)),
            paired_peers: vec!["cd".repeat(32)],
            relay_enabled: true,
            relay_state: "awaiting_session".into(),
            policy_managed: false,
            quic_enabled: true,
            transport_session: "not_started".into(),
            last_negotiated_group: Some("X25519MLKEM768".into()),
            tun_address: Some("10.240.0.1".into()),
            tun_mode: Some("auto4".into()),
            tun_peer_routes: vec![format!("{}=10.240.0.2", "cd".repeat(32))],
            listen_addr: Some("127.0.0.1:4433".into()),
            cert_fingerprint: Some("ef".repeat(32)),
            raw_status: "daemon_ready".into(),
        };
        let json = serde_json::to_string(&report).unwrap();
        assert_eq!(serde_json::from_str::<StatusReport>(&json).unwrap(), report);
    }

    #[test]
    fn resolve_socket_path_prefers_explicit_then_default() {
        let explicit = Path::new("/tmp/custom-explicit.sock");
        assert_eq!(resolve_socket_path(Some(explicit)), explicit);
    }

    #[test]
    fn max_response_bytes_accommodates_200_max_size_messages() {
        let peer_id = "ab".repeat(32);
        let text = "x".repeat(1_800);
        let batch: Vec<StoredMessage> = (0..200_u64)
            .map(|id| StoredMessage {
                id,
                peer_id: peer_id.clone(),
                direction: "out".into(),
                text: text.clone(),
                timestamp_ms: 1_700_000_000_000 + id,
                transport: "direct".into(),
                expires_at_ms: Some(1_700_000_060_000 + id),
            })
            .collect();
        let response = Response {
            ok: true,
            message: serde_json::to_string(&batch).unwrap(),
        };
        let mut encoded = serde_json::to_vec(&response).unwrap();
        encoded.push(b'\n');
        assert!(encoded.len() > MAX_REQUEST_BYTES * 4);
        assert!(
            encoded.len() <= MAX_RESPONSE_BYTES,
            "encoded batch length {} exceeds MAX_RESPONSE_BYTES {}",
            encoded.len(),
            MAX_RESPONSE_BYTES
        );
    }
}
