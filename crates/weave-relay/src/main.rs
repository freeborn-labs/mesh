use std::net::SocketAddr;
use tokio::net::UdpSocket;
use weave_proto::{Frame, MessageType};
use weave_relay::RelayTable;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address: SocketAddr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "0.0.0.0:4433".to_owned())
        .parse()?;
    let socket = UdpSocket::bind(address).await?;
    let mut routes = RelayTable::default();
    let mut buffer = vec![0; 4096];
    loop {
        let (size, source) = socket.recv_from(&mut buffer).await?;
        let bytes = &buffer[..size];
        let frame = match Frame::decode(bytes) {
            Ok(frame) => frame,
            Err(_) => continue,
        };
        match frame.header.message_type {
            MessageType::RelayBind => routes.bind(frame.header.routing_id, source),
            MessageType::RelayForward => {
                if let Some(destination) = routes.destination(bytes)? {
                    socket.send_to(bytes, destination).await?;
                }
            }
            _ => {}
        }
    }
}
