use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::PathBuf, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    sync::Mutex,
};
use weave_crypto::Identity;
use weave_proto::PeerId;

const MAX_REQUEST_BYTES: usize = 4096;

#[derive(Deserialize)]
struct Request {
    command: String,
    value: Option<String>,
}

#[derive(Serialize)]
struct Response {
    ok: bool,
    message: String,
}

#[derive(Default)]
struct State {
    paired_peers: HashSet<String>,
    relay_enabled: bool,
}

async fn handle(mut stream: UnixStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let mut input = Vec::with_capacity(256);
    let read_result = (&mut stream)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until_newline(&mut input)
        .await;
    let response = match read_result {
        Ok(size) if size <= MAX_REQUEST_BYTES && input.ends_with(b"\n") => {
            match serde_json::from_slice::<Request>(&input) {
                Ok(request) => dispatch(request, &state).await,
                Err(_) => error("invalid IPC request"),
            }
        }
        _ => error("IPC request is missing a newline or exceeds the size limit"),
    };
    let mut output = serde_json::to_vec(&response)?;
    output.push(b'\n');
    stream.write_all(&output).await
}

async fn dispatch(request: Request, state: &Mutex<State>) -> Response {
    let mut state = state.lock().await;
    match request.command.as_str() {
        "status" if request.value.is_none() => Response {
            ok: true,
            message: format!(
                "daemon_ready; mode={}; paired_peers={}; transport_session=not_started",
                if state.relay_enabled {
                    "relay"
                } else {
                    "direct"
                },
                state.paired_peers.len()
            ),
        },
        "pair" => match request.value.as_deref().and_then(normalize_peer_id) {
            Some(peer_id) => {
                state.paired_peers.insert(peer_id);
                Response {
                    ok: true,
                    message: "peer added to this daemon's in-memory pairing allowlist; transport_session=not_started".into(),
                }
            }
            None => error("pair requires a 64-character hexadecimal PeerId"),
        },
        "relay" => match request.value.as_deref() {
            Some("on") => {
                state.relay_enabled = true;
                Response {
                    ok: true,
                    message: "relay preference enabled; transport_session=not_started".into(),
                }
            }
            Some("off") => {
                state.relay_enabled = false;
                Response {
                    ok: true,
                    message: "direct mode selected; transport_session=not_started".into(),
                }
            }
            _ => error("relay requires on or off"),
        },
        _ => error("unsupported or invalid command"),
    }
}

fn normalize_peer_id(value: &str) -> Option<String> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut peer_id = [0; 32];
    for (index, offset) in (0..bytes.len()).step_by(2).enumerate() {
        peer_id[index] = (hex_value(bytes[offset])? << 4) | hex_value(bytes[offset + 1])?;
    }
    Identity::verify_peer_id(PeerId(peer_id)).ok()?;
    Some(value.to_ascii_lowercase())
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn error(message: &str) -> Response {
    Response {
        ok: false,
        message: message.into(),
    }
}

trait ReadUntilNewline {
    async fn read_until_newline(&mut self, output: &mut Vec<u8>) -> std::io::Result<usize>;
}

impl<R: AsyncReadExt + Unpin> ReadUntilNewline for R {
    async fn read_until_newline(&mut self, output: &mut Vec<u8>) -> std::io::Result<usize> {
        let mut total = 0;
        let mut byte = [0_u8; 1];
        while total <= MAX_REQUEST_BYTES {
            let read = self.read(&mut byte).await?;
            if read == 0 {
                break;
            }
            total += read;
            output.push(byte[0]);
            if byte[0] == b'\n' {
                break;
            }
        }
        Ok(total)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::env::var_os("FREEBORN_MESH_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp/freeborn-meshd.sock"));
    if socket.exists() {
        std::fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    }
    let state = Arc::new(Mutex::new(State::default()));
    loop {
        let (stream, _) = listener.accept().await?;
        let state = Arc::clone(&state);
        tokio::spawn(async move {
            if let Err(error) = handle(stream, state).await {
                tracing::debug!(error = %error, "local IPC request failed");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn direct_is_default_and_relay_toggle_reports_policy_only() {
        let state = Mutex::new(State::default());
        let direct = dispatch(
            Request {
                command: "status".into(),
                value: None,
            },
            &state,
        )
        .await;
        assert!(direct.message.contains("mode=direct"));
        assert!(direct.message.contains("transport_session=not_started"));

        let relay = dispatch(
            Request {
                command: "relay".into(),
                value: Some("on".into()),
            },
            &state,
        )
        .await;
        assert!(relay.ok);
        assert!(relay.message.contains("transport_session=not_started"));

        let status = dispatch(
            Request {
                command: "status".into(),
                value: None,
            },
            &state,
        )
        .await;
        assert!(status.message.contains("mode=relay"));
    }

    #[tokio::test]
    async fn pairing_accepts_only_hex_peer_ids_and_deduplicates() {
        let state = Mutex::new(State::default());
        let identity = Identity::from_seed([5; 32]);
        let peer = identity.peer_id().0;
        let peer_id = peer
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let upper = peer_id.to_ascii_uppercase();
        for peer_id in [peer_id, upper] {
            assert!(
                dispatch(
                    Request {
                        command: "pair".into(),
                        value: Some(peer_id),
                    },
                    &state,
                )
                .await
                .ok
            );
        }
        assert_eq!(state.lock().await.paired_peers.len(), 1);
        let invalid = dispatch(
            Request {
                command: "pair".into(),
                value: Some("not-a-peer".into()),
            },
            &state,
        )
        .await;
        assert!(!invalid.ok);
    }
}
