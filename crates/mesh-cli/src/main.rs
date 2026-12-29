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
    /// Send one encrypted text message to an explicitly paired private peer.
    Send {
        peer_id: String,
        address: SocketAddr,
        server_name: String,
        peer_certificate: PathBuf,
        message: String,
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
    address: SocketAddr,
    server_name: &'a str,
    peer_certificate_pem: String,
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
            address,
            server_name,
            peer_certificate,
            message,
        } => {
            let peer_certificate_pem = tokio::fs::read_to_string(peer_certificate).await?;
            let request = SendRequest {
                peer_id,
                address: *address,
                server_name,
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
