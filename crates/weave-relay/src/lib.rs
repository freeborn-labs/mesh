use std::{collections::HashMap, net::SocketAddr};
use weave_proto::{Frame, FrameError, MessageType};

#[derive(Default)]
pub struct RelayTable {
    slots: HashMap<[u8; 8], SocketAddr>,
}

impl RelayTable {
    pub fn bind(&mut self, slot: [u8; 8], address: SocketAddr) {
        self.slots.insert(slot, address);
    }

    pub fn unbind(&mut self, slot: &[u8; 8]) {
        self.slots.remove(slot);
    }

    pub fn destination(&self, frame: &[u8]) -> Result<Option<SocketAddr>, FrameError> {
        let parsed = Frame::decode(frame)?;
        match parsed.header.message_type {
            MessageType::RelayBind => Ok(None),
            MessageType::RelayForward => Ok(self.slots.get(&parsed.header.routing_id).copied()),
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_only_routes_registered_ciphertext_slots() -> Result<(), FrameError> {
        let mut relay = RelayTable::default();
        let source: SocketAddr = "127.0.0.1:1001"
            .parse()
            .map_err(|_| FrameError::TruncatedHeader)?;
        let destination: SocketAddr = "127.0.0.1:1002"
            .parse()
            .map_err(|_| FrameError::TruncatedHeader)?;
        relay.bind([1; 8], source);
        relay.bind([2; 8], destination);
        let packet = Frame::new(MessageType::RelayForward, [2; 8], 0, vec![0x80, 0xff]).encode()?;
        assert_eq!(relay.destination(&packet)?, Some(destination));
        relay.unbind(&[2; 8]);
        assert_eq!(relay.destination(&packet)?, None);
        Ok(())
    }
}
