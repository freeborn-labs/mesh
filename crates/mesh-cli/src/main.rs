use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, path::PathBuf};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
};

#[derive(Parser)]
#[command(
    name = "freeborn-mesh",
    about = "Control the local Freeborn Mesh daemon"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show daemon state and the selected transport policy.
    Status,
    /// Add a peer's 32-byte Ed25519 PeerId as 64 hexadecimal characters.
    Pair { peer_id: String },
    /// Set the local relay preference; daemon traffic stays direct.
    Relay { mode: RelayMode },
    /// Send encrypted text through the selected direct or relay path.
    Send {
        peer_id: String,
        message: String,
        /// Direct peer address; required when relay preference is off.
        #[arg(long)]
        address: Option<SocketAddr>,
        /// TLS name for the direct peer.
        #[arg(long)]
        server_name: Option<String>,
        /// Pinned peer certificate for the direct connection.
        #[arg(long)]
        peer_certificate: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum RelayMode {
    On,
    Off,
}

#[derive(Serialize)]
struct Request<'a> {
    command: &'a str,
    value: Option<&'a str>,
}

#[derive(Serialize)]
struct SendRequest<'a> {
    peer_id: &'a str,
    address: Option<SocketAddr>,
    server_name: Option<&'a str>,
    peer_certificate_pem: Option<String>,
    message: &'a str,
}

#[derive(Deserialize)]
struct Response {
    ok: bool,
    message: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let (command, value) = match &cli.command {
        Command::Status => ("status", None),
        Command::Pair { peer_id } => ("pair", Some(peer_id.as_str())),
        Command::Relay { mode } => (
            "relay",
            Some(match mode {
                RelayMode::On => "on",
                RelayMode::Off => "off",
            }),
        ),
        Command::Send {
            peer_id,
            message,
            address,
            server_name,
            peer_certificate,
        } => {
            let peer_certificate_pem = match peer_certificate {
                Some(path) => Some(tokio::fs::read_to_string(path).await?),
                None => None,
            };
            let request = SendRequest {
                peer_id,
                address: *address,
                server_name: server_name.as_deref(),
                peer_certificate_pem,
                message,
            };
            let request = serde_json::to_string(&request)?;
            return request_daemon("send", Some(&request)).await;
        }
    };
    request_daemon(command, value).await
}

async fn request_daemon(command: &str, value: Option<&str>) -> Result<()> {
    let path =
        std::env::var("FREEBORN_MESH_SOCKET").unwrap_or_else(|_| "/tmp/freeborn-meshd.sock".into());
    let mut stream = UnixStream::connect(path)
        .await
        .context("could not connect to the local Mesh daemon")?;
    let request = serde_json::to_vec(&Request { command, value })?;
    stream.write_all(&request).await?;
    stream.write_all(b"\n").await?;
    let mut response = String::new();
    BufReader::new(&mut stream).read_line(&mut response).await?;
    let response: Response = serde_json::from_str(&response)?;
    println!("{}", response.message);
    if !response.ok {
        std::process::exit(2);
    }
    Ok(())
}
