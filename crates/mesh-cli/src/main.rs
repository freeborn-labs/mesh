use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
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
    /// Select relay routing; direct mode is the default.
    Relay { mode: RelayMode },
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
    };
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
