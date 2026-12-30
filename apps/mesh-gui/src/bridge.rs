// SPDX-License-Identifier: AGPL-3.0-or-later
use anyhow::{Context, Result};
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{RelayMode, presets},
};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

const ALPN: &[u8] = b"freeborn/mesh/0";
const CHUNK: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub enum Command {
    Pair(String),
    Text(String),
    File(PathBuf),
}

#[derive(Clone, Debug)]
pub enum Event {
    Started {
        code: String,
        node_id: String,
    },
    Paired {
        peer: String,
        route: &'static str,
    },
    Refused(String),
    Text {
        incoming: bool,
        message: String,
    },
    Progress {
        name: String,
        received: u64,
        total: u64,
        incoming: bool,
    },
    FileDone {
        name: String,
        path: PathBuf,
        hash: String,
        incoming: bool,
    },
    Error(String),
}

pub fn start() -> (
    mpsc::UnboundedSender<Command>,
    mpsc::UnboundedReceiver<Event>,
) {
    let (command_tx, command_rx) = mpsc::unbounded_channel();
    let (event_tx, event_rx) = mpsc::unbounded_channel();
    thread::spawn(move || {
        let result = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build();
        match result {
            Ok(runtime) => runtime.block_on(run(command_rx, event_tx.clone())),
            Err(error) => {
                let _ = event_tx.send(Event::Error(format!(
                    "Could not start network runtime: {error}"
                )));
            }
        }
    });
    (command_tx, event_rx)
}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    })
}

async fn run(mut commands: mpsc::UnboundedReceiver<Command>, events: mpsc::UnboundedSender<Event>) {
    let builder = Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(provider())
        .bind_addr("0.0.0.0:0");
    let builder = match builder {
        Ok(builder) => builder,
        Err(error) => {
            let _ = events.send(Event::Error(error.to_string()));
            return;
        }
    };
    let endpoint = match builder.bind().await {
        Ok(endpoint) => endpoint,
        Err(error) => {
            let _ = events.send(Event::Error(error.to_string()));
            return;
        }
    };
    let address = endpoint.addr();
    let socket = match address.addrs.iter().find_map(|addr| match addr {
        iroh::TransportAddr::Ip(socket) => Some(socket),
        _ => None,
    }) {
        Some(socket) => socket,
        None => {
            let _ = events.send(Event::Error(
                "No local IP address is available for pairing".into(),
            ));
            return;
        }
    };
    let node_id = endpoint.id().to_string();
    let _ = events.send(Event::Started {
        code: format!("{node_id}@{socket}"),
        node_id,
    });

    let mut connection = None;
    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { break; };
                match incoming.await {
                    Ok(conn) => {
                        let peer = conn.remote_id().to_string();
                        connection = Some(conn.clone());
                        tokio::spawn(receive_stream(conn, events.clone()));
                        let _ = events.send(Event::Paired { peer, route: "direct" });
                    }
                    Err(error) => { let _ = events.send(Event::Refused(error.to_string())); }
                }
            }
            command = commands.recv() => {
                let Some(command) = command else { break; };
                match command {
                    Command::Pair(code) => match parse_code(&code) {
                        Ok(address) => match endpoint.connect(address, ALPN).await {
                            Ok(conn) => {
                                let peer = conn.remote_id().to_string();
                                connection = Some(conn.clone());
                                tokio::spawn(receive_stream(conn, events.clone()));
                                let _ = events.send(Event::Paired { peer, route: "direct" });
                            }
                            Err(error) => { let _ = events.send(Event::Refused(error.to_string())); }
                        },
                        Err(error) => { let _ = events.send(Event::Error(error.to_string())); }
                    },
                    Command::Text(message) => match connection.as_ref() {
                        Some(conn) => if let Err(error) = send_text(conn, &message, &events).await { let _ = events.send(Event::Error(error.to_string())); },
                        None => { let _ = events.send(Event::Error("Pair with a peer before sending".into())); }
                    },
                    Command::File(path) => match connection.as_ref() {
                        Some(conn) => if let Err(error) = send_file(conn, &path, &events).await { let _ = events.send(Event::Error(error.to_string())); },
                        None => { let _ = events.send(Event::Error("Pair with a peer before sending".into())); }
                    }
                }
            }
        }
    }
}

fn parse_code(code: &str) -> Result<EndpointAddr> {
    let (id, socket) = code
        .trim()
        .split_once('@')
        .context("Pairing code must be node-id@ip:port")?;
    let id = id.parse().context("Invalid node id in pairing code")?;
    let socket: SocketAddr = socket
        .parse()
        .context("Invalid IP address in pairing code")?;
    Ok(EndpointAddr::new(id).with_ip_addr(socket))
}

async fn send_text(
    conn: &iroh::endpoint::Connection,
    text: &str,
    events: &mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let (mut send, _recv) = conn.open_bi().await?;
    send.write_u8(0).await?;
    send.write_u16(0).await?;
    send.write_u64(text.len() as u64).await?;
    send.write_all(text.as_bytes()).await?;
    send.finish()?;
    let _ = events.send(Event::Text {
        incoming: false,
        message: text.to_owned(),
    });
    Ok(())
}

async fn send_file(
    conn: &iroh::endpoint::Connection,
    path: &Path,
    events: &mpsc::UnboundedSender<Event>,
) -> Result<()> {
    let name = path
        .file_name()
        .context("File has no name")?
        .to_string_lossy()
        .to_string();
    let mut file = tokio::fs::File::open(path).await?;
    let total = file.metadata().await?.len();
    let (mut send, _recv) = conn.open_bi().await?;
    send.write_u8(1).await?;
    send.write_u16(u16::try_from(name.len()).context("File name is too long")?)
        .await?;
    send.write_u64(total).await?;
    send.write_all(name.as_bytes()).await?;
    let mut hash = Sha256::new();
    let mut sent = 0;
    let mut buffer = vec![0_u8; CHUNK];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        send.write_all(&buffer[..read]).await?;
        hash.update(&buffer[..read]);
        sent += read as u64;
        let _ = events.send(Event::Progress {
            name: name.clone(),
            received: sent,
            total,
            incoming: false,
        });
    }
    send.finish()?;
    let digest = format!("{:x}", hash.finalize());
    let _ = events.send(Event::FileDone {
        name: name.clone(),
        path: path.to_path_buf(),
        hash: digest,
        incoming: false,
    });
    Ok(())
}

pub async fn receive_stream(
    conn: iroh::endpoint::Connection,
    events: mpsc::UnboundedSender<Event>,
) {
    loop {
        let incoming = conn.accept_bi().await;
        let Ok((mut send, mut recv)) = incoming else {
            break;
        };
        let kind = match recv.read_u8().await {
            Ok(kind) => kind,
            Err(error) => {
                let _ = events.send(Event::Error(error.to_string()));
                continue;
            }
        };
        let name_len = match recv.read_u16().await {
            Ok(length) => length as usize,
            Err(error) => {
                let _ = events.send(Event::Error(error.to_string()));
                continue;
            }
        };
        let total = match recv.read_u64().await {
            Ok(total) => total,
            Err(error) => {
                let _ = events.send(Event::Error(error.to_string()));
                continue;
            }
        };
        let mut name_bytes = vec![0_u8; name_len];
        if let Err(error) = recv.read_exact(&mut name_bytes).await {
            let _ = events.send(Event::Error(error.to_string()));
            continue;
        }
        if kind == 0 {
            let mut payload = vec![0_u8; total.min(1024 * 1024) as usize];
            if total > 1024 * 1024 {
                let _ = events.send(Event::Error("Text message exceeds 1 MiB".into()));
                continue;
            }
            if let Err(error) = recv.read_exact(&mut payload).await {
                let _ = events.send(Event::Error(error.to_string()));
                continue;
            }
            let message = String::from_utf8_lossy(&payload).into_owned();
            let _ = events.send(Event::Text {
                incoming: true,
                message,
            });
            let _ = send.finish();
        } else if kind == 1 {
            let name = String::from_utf8_lossy(&name_bytes).to_string();
            let safe_name = Path::new(&name)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            if safe_name.is_empty() {
                let _ = events.send(Event::Error("Peer sent an invalid file name".into()));
                continue;
            }
            let directory = dirs::download_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("Freeborn");
            if let Err(error) = tokio::fs::create_dir_all(&directory).await {
                let _ = events.send(Event::Error(error.to_string()));
                continue;
            }
            let path = unique_path(&directory, &safe_name);
            match tokio::fs::File::create(&path).await {
                Ok(mut file) => {
                    let mut hash = Sha256::new();
                    let mut received = 0_u64;
                    let mut buffer = vec![0_u8; CHUNK];
                    while received < total {
                        let amount = (total - received).min(CHUNK as u64) as usize;
                        match recv.read_exact(&mut buffer[..amount]).await {
                            Ok(_) => {
                                if let Err(error) = file.write_all(&buffer[..amount]).await {
                                    let _ = events.send(Event::Error(error.to_string()));
                                    break;
                                }
                                hash.update(&buffer[..amount]);
                                received += amount as u64;
                                let _ = events.send(Event::Progress {
                                    name: safe_name.clone(),
                                    received,
                                    total,
                                    incoming: true,
                                });
                            }
                            Err(error) => {
                                let _ = events.send(Event::Error(error.to_string()));
                                break;
                            }
                        }
                    }
                    let _ = file.flush().await;
                    let digest = format!("{:x}", hash.finalize());
                    let _ = events.send(Event::FileDone {
                        name: safe_name,
                        path,
                        hash: digest,
                        incoming: true,
                    });
                    let _ = send.finish();
                }
                Err(error) => {
                    let _ = events.send(Event::Error(error.to_string()));
                }
            }
        } else {
            let _ = events.send(Event::Error("Unknown message type".into()));
        }
    }
}

fn unique_path(directory: &Path, name: &str) -> PathBuf {
    let path = directory.join(name);
    if !path.exists() {
        return path;
    }
    let stem = Path::new(name)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let ext = Path::new(name)
        .extension()
        .map(|value| value.to_string_lossy().to_string());
    for suffix in 1..=u32::MAX {
        let candidate_name = match &ext {
            Some(ext) => format!("{stem} ({suffix}).{ext}"),
            None => format!("{stem} ({suffix})"),
        };
        let candidate = directory.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    directory.join(format!("{name}.received"))
}
