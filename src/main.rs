// SPDX-License-Identifier: AGPL-3.0-or-later
use anyhow::{Context, Result, bail};
use iroh::{
    Endpoint, EndpointAddr, TransportAddr,
    endpoint::{RelayMode, presets},
};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use std::{env, net::SocketAddr, sync::Arc, time::Duration};

const ALPN: &[u8] = b"freeborn/mesh-proto/0.1";

fn hybrid_provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    })
}

async fn endpoint() -> Result<Endpoint> {
    Ok(Endpoint::builder(presets::Minimal)
        .alpns(vec![ALPN.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .crypto_provider(hybrid_provider())
        .bind_addr("127.0.0.1:0")?
        .bind()
        .await?)
}

async fn serve(addr_file: &str, output_file: &str) -> Result<()> {
    let ep = endpoint().await?;
    let addr: SocketAddr = ep
        .addr()
        .addrs
        .into_iter()
        .find_map(|a| match a {
            TransportAddr::Ip(a) => Some(a),
            _ => None,
        })
        .context("no direct socket address")?;
    tokio::fs::write(addr_file, format!("{}\n{}", ep.id(), addr)).await?;
    eprintln!("READY id={} addr={}", ep.id(), addr);
    let conn = ep.accept().await.context("endpoint closed")?.await?;
    eprintln!("CONNECTED remote={}", conn.remote_id());
    let (mut send, mut recv) = conn.accept_bi().await?;
    let text = recv.read_to_end(1024).await?;
    let line = String::from_utf8(text).context("text payload was not UTF-8")?;
    let parts: Vec<_> = line.splitn(2, '\n').collect();
    if parts.len() != 2 {
        bail!("expected text and file content");
    }
    tokio::fs::write(output_file, parts[1].as_bytes()).await?;
    send.write_all(b"ACK X25519MLKEM768\n").await?;
    send.finish()?;
    conn.closed().await;
    Ok(())
}

async fn connect(addr_file: &str, input_file: &str, classical: bool) -> Result<()> {
    let ep = if classical {
        Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .alpns(vec![ALPN.to_vec()])
            .crypto_provider(Arc::new(CryptoProvider {
                kx_groups: vec![aws_lc_rs::kx_group::X25519],
                ..aws_lc_rs::default_provider()
            }))
            .bind_addr("127.0.0.1:0")?
            .bind()
            .await?
    } else {
        endpoint().await?
    };
    let data = tokio::fs::read_to_string(addr_file).await?;
    let mut lines = data.lines();
    let id = lines.next().context("missing endpoint id")?.parse()?;
    let socket: SocketAddr = lines.next().context("missing socket address")?.parse()?;
    let addr = EndpointAddr::new(id).with_ip_addr(socket);
    let conn = match tokio::time::timeout(Duration::from_secs(8), ep.connect(addr, ALPN)).await {
        Ok(Ok(conn)) => conn,
        Ok(Err(err)) if classical => {
            println!("REJECTED classical-only peer: {err}");
            return Ok(());
        }
        Ok(Err(err)) => return Err(err.into()),
        Err(_) if classical => {
            println!("REJECTED classical-only peer: timeout");
            return Ok(());
        }
        Err(_) => bail!("hybrid connection timed out"),
    };
    if classical {
        bail!("classical-only peer unexpectedly connected");
    }
    let mut payload = b"hello from Freeborn mesh\n".to_vec();
    payload.extend(tokio::fs::read(input_file).await?);
    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_all(&payload).await?;
    send.finish()?;
    let reply = recv.read_to_end(128).await?;
    println!(
        "CONNECTED group=X25519MLKEM768 reply={}",
        String::from_utf8_lossy(&reply).trim()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("listen") if args.len() == 4 => serve(&args[2], &args[3]).await,
        Some("send") if args.len() == 4 => connect(&args[2], &args[3], false).await,
        Some("classical-probe") if args.len() == 3 => connect(&args[2], "", true).await,
        _ => bail!(
            "usage: mesh-proto listen <addr-file> <output-file> | send <addr-file> <input-file> | classical-probe <addr-file>"
        ),
    }
}
