#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use thiserror::Error;

pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 12;
pub const MAX_DATA_FRAME: usize = 2_048;
pub const MAX_CONTROL_FRAME: usize = 4_096;
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct PeerId(pub [u8; 32]);

#[derive(Debug, Error, Eq, PartialEq)]
#[error("invalid PeerId: expected 64 lowercase hexadecimal characters")]
pub struct PeerIdParseError;

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for PeerId {
    type Err = PeerIdParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let bytes = value.as_bytes();
        if bytes.len() != 64 {
            return Err(PeerIdParseError);
        }
        let mut out = [0u8; 32];
        let (chunks, _) = bytes.as_chunks::<2>();
        for (slot, chunk) in out.iter_mut().zip(chunks) {
            let hi = lower_hex_value(chunk[0]).ok_or(PeerIdParseError)?;
            let lo = lower_hex_value(chunk[1]).ok_or(PeerIdParseError)?;
            *slot = (hi << 4) | lo;
        }
        Ok(Self(out))
    }
}

fn lower_hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum CapabilityScope {
    Peer,
    Relay,
    Group,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum MessageType {
    HandshakeInit = 0x01,
    HandshakeResp = 0x02,
    Data = 0x03,
    Keepalive = 0x04,
    RelayAuth = 0x10,
    RelayBind = 0x11,
    RelayForward = 0x12,
}

impl TryFrom<u8> for MessageType {
    type Error = FrameError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::HandshakeInit),
            0x02 => Ok(Self::HandshakeResp),
            0x03 => Ok(Self::Data),
            0x04 => Ok(Self::Keepalive),
            0x10 => Ok(Self::RelayAuth),
            0x11 => Ok(Self::RelayBind),
            0x12 => Ok(Self::RelayForward),
            other => Err(FrameError::UnknownMessageType(other)),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameHeader {
    pub version: u8,
    pub message_type: MessageType,
    pub flags: u8,
    pub routing_id: [u8; 8],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Frame {
    pub header: FrameHeader,
    pub payload: Vec<u8>,
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum FrameError {
    #[error("frame is shorter than the 12-byte header")]
    TruncatedHeader,
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown message type 0x{0:02x}")]
    UnknownMessageType(u8),
    #[error("reserved header byte must be zero")]
    ReservedByte,
    #[error("unsupported flag bits 0x{0:02x}")]
    UnsupportedFlags(u8),
    #[error("frame size {actual} exceeds limit {limit}")]
    Oversized { actual: usize, limit: usize },
    #[error("keepalive frame must not have a payload")]
    KeepalivePayload,
    #[error("frame payload is not a valid postcard packet")]
    InvalidPacket,
    #[error("stream frame length prefix is truncated")]
    TruncatedLength,
    #[error("stream frame length does not match the payload")]
    LengthMismatch,
}

impl Frame {
    pub fn new(
        message_type: MessageType,
        routing_id: [u8; 8],
        flags: u8,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            header: FrameHeader {
                version: VERSION,
                message_type,
                flags,
                routing_id,
            },
            payload,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        self.validate()?;
        let limit = frame_limit(self.header.message_type);
        let size = HEADER_LEN + self.payload.len();
        if size > limit {
            return Err(FrameError::Oversized {
                actual: size,
                limit,
            });
        }
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&[
            self.header.version,
            self.header.message_type as u8,
            self.header.flags,
            0,
        ]);
        out.extend_from_slice(&self.header.routing_id);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        if bytes.len() < HEADER_LEN {
            return Err(FrameError::TruncatedHeader);
        }
        let version = bytes[0];
        if version != VERSION {
            return Err(FrameError::UnsupportedVersion(version));
        }
        let message_type = MessageType::try_from(bytes[1])?;
        let flags = bytes[2];
        if flags & !0x03 != 0 {
            return Err(FrameError::UnsupportedFlags(flags));
        }
        if bytes[3] != 0 {
            return Err(FrameError::ReservedByte);
        }
        let limit = frame_limit(message_type);
        if bytes.len() > limit {
            return Err(FrameError::Oversized {
                actual: bytes.len(),
                limit,
            });
        }
        let routing_id = bytes[4..12]
            .try_into()
            .map_err(|_| FrameError::TruncatedHeader)?;
        let payload = bytes[HEADER_LEN..].to_vec();
        if message_type == MessageType::Keepalive && !payload.is_empty() {
            return Err(FrameError::KeepalivePayload);
        }
        Ok(Self {
            header: FrameHeader {
                version,
                message_type,
                flags,
                routing_id,
            },
            payload,
        })
    }

    pub fn encode_stream(&self) -> Result<Vec<u8>, FrameError> {
        let body = self.encode()?;
        let len = u16::try_from(body.len()).map_err(|_| FrameError::Oversized {
            actual: body.len(),
            limit: u16::MAX as usize,
        })?;
        let mut out = Vec::with_capacity(body.len() + 2);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub fn decode_stream(bytes: &[u8]) -> Result<Self, FrameError> {
        if bytes.len() < 2 {
            return Err(FrameError::TruncatedLength);
        }
        let prefix = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
        if bytes.len() != prefix + 2 {
            return Err(FrameError::LengthMismatch);
        }
        Self::decode(&bytes[2..])
    }

    fn validate(&self) -> Result<(), FrameError> {
        if self.header.version != VERSION {
            return Err(FrameError::UnsupportedVersion(self.header.version));
        }
        if self.header.flags & !0x03 != 0 {
            return Err(FrameError::UnsupportedFlags(self.header.flags));
        }
        if self.header.message_type == MessageType::Keepalive && !self.payload.is_empty() {
            return Err(FrameError::KeepalivePayload);
        }
        Ok(())
    }
}

fn frame_limit(message_type: MessageType) -> usize {
    if message_type == MessageType::Data {
        MAX_DATA_FRAME
    } else {
        MAX_CONTROL_FRAME
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ControlPacket {
    Pair {
        peer: PeerId,
        scope: CapabilityScope,
    },
    RelayBind {
        target: [u8; 8],
    },
    IdentityProof {
        peer: PeerId,
        static_key: [u8; 32],
        signature: Vec<u8>,
    },
}

pub fn encode_control(packet: &ControlPacket) -> Result<Vec<u8>, FrameError> {
    postcard::to_allocvec(packet).map_err(|_| FrameError::InvalidPacket)
}

pub fn decode_control(bytes: &[u8]) -> Result<ControlPacket, FrameError> {
    postcard::from_bytes(bytes).map_err(|_| FrameError::InvalidPacket)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_frame(payload: Vec<u8>) -> Frame {
        Frame::new(MessageType::Data, [0x5a; 8], 0, payload)
    }

    #[test]
    fn data_frame_roundtrip() {
        let frame = data_frame(vec![0x41, 0x42]);
        assert_eq!(Frame::decode(&frame.encode().unwrap()), Ok(frame));
    }

    #[test]
    fn stream_frame_roundtrip() {
        let frame = data_frame(vec![1, 2, 3]);
        assert_eq!(
            Frame::decode_stream(&frame.encode_stream().unwrap()),
            Ok(frame)
        );
    }

    #[test]
    fn control_roundtrip() {
        let packet = ControlPacket::Pair {
            peer: PeerId([7; 32]),
            scope: CapabilityScope::Peer,
        };
        assert_eq!(
            decode_control(&encode_control(&packet).unwrap()),
            Ok(packet)
        );
    }

    #[test]
    fn malformed_frames_are_rejected_without_panicking() {
        for length in 0..HEADER_LEN {
            assert_eq!(
                Frame::decode(&vec![0; length]),
                Err(FrameError::TruncatedHeader)
            );
        }
        let mut invalid_version = vec![VERSION; HEADER_LEN];
        invalid_version[0] = 2;
        assert!(matches!(
            Frame::decode(&invalid_version),
            Err(FrameError::UnsupportedVersion(2))
        ));
        let mut invalid_type = vec![VERSION, 0xff, 0, 0];
        invalid_type.resize(HEADER_LEN, 0);
        assert!(matches!(
            Frame::decode(&invalid_type),
            Err(FrameError::UnknownMessageType(0xff))
        ));
        let mut bad_flags = vec![VERSION, MessageType::Data as u8, 0x80, 0];
        bad_flags.resize(HEADER_LEN, 0);
        assert!(matches!(
            Frame::decode(&bad_flags),
            Err(FrameError::UnsupportedFlags(0x80))
        ));
        let mut bad_reserved = vec![VERSION, MessageType::Data as u8, 0, 1];
        bad_reserved.resize(HEADER_LEN, 0);
        assert_eq!(Frame::decode(&bad_reserved), Err(FrameError::ReservedByte));
        let mut oversized_data = vec![VERSION, MessageType::Data as u8, 0, 0];
        oversized_data.resize(MAX_DATA_FRAME + 1, 0);
        assert!(matches!(
            Frame::decode(&oversized_data),
            Err(FrameError::Oversized { .. })
        ));
        let mut oversized_control = vec![VERSION, MessageType::HandshakeInit as u8, 0, 0];
        oversized_control.resize(MAX_CONTROL_FRAME + 1, 0);
        assert!(matches!(
            Frame::decode(&oversized_control),
            Err(FrameError::Oversized { .. })
        ));
        let keepalive = Frame::new(MessageType::Keepalive, [0; 8], 0, vec![1]);
        assert_eq!(keepalive.encode(), Err(FrameError::KeepalivePayload));
        assert_eq!(Frame::decode_stream(&[]), Err(FrameError::TruncatedLength));
        assert_eq!(Frame::decode_stream(&[0]), Err(FrameError::TruncatedLength));
        assert_eq!(
            Frame::decode_stream(&[0, 12]),
            Err(FrameError::LengthMismatch)
        );
        assert_eq!(
            Frame::decode_stream(&[0, 1, 0]),
            Err(FrameError::TruncatedHeader)
        );
        assert_eq!(decode_control(&[0xff]), Err(FrameError::InvalidPacket));
        assert_eq!(
            Frame::decode(&[0xff; 12]),
            Err(FrameError::UnsupportedVersion(255))
        );
        let mut garbage = vec![VERSION, MessageType::Keepalive as u8, 0, 0];
        garbage.resize(HEADER_LEN, 0);
        assert!(Frame::decode(&garbage).is_ok());
    }

    #[test]
    fn peer_id_display_and_from_str_roundtrip_strictly() {
        let peer = PeerId([0xab; 32]);
        let encoded = peer.to_string();
        assert_eq!(encoded.len(), 64);
        assert_eq!(encoded, "ab".repeat(32));
        assert_eq!(PeerId::from_str(&encoded), Ok(peer));

        let upper = encoded.to_ascii_uppercase();
        assert_eq!(PeerId::from_str(&upper), Err(PeerIdParseError));
        assert_eq!(PeerId::from_str(""), Err(PeerIdParseError));
        assert_eq!(PeerId::from_str(&"a".repeat(63)), Err(PeerIdParseError));
        assert_eq!(PeerId::from_str(&"a".repeat(65)), Err(PeerIdParseError));
        assert_eq!(PeerId::from_str(&"g".repeat(64)), Err(PeerIdParseError));
        assert_eq!(
            PeerId::from_str(&format!(" {} ", "a".repeat(62))),
            Err(PeerIdParseError)
        );
    }
}
