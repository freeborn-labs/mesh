#![forbid(unsafe_code)]

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use snow::{Builder, HandshakeState, params::NoiseParams};
use thiserror::Error;
use weave_proto::PeerId;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop};

const NOISE_XX: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid Noise protocol parameters")]
    InvalidParameters,
    #[error("Noise handshake failed")]
    Handshake(#[from] snow::Error),
    #[error("Noise session is not complete")]
    HandshakeIncomplete,
    #[error("invalid Ed25519 public key")]
    InvalidPeerId,
    #[error("Noise static key is not bound to the Ed25519 peer identity")]
    InvalidStaticKeyBinding,
}

#[derive(Zeroize, ZeroizeOnDrop)]
pub struct Identity {
    ed25519_seed: [u8; 32],
    x25519_seed: [u8; 32],
}

impl Identity {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let x25519_seed = *blake3::keyed_hash(&seed, b"weave/x25519/identity/v1").as_bytes();
        Self {
            ed25519_seed: seed,
            x25519_seed,
        }
    }

    fn signing_key(&self) -> SigningKey {
        SigningKey::from_bytes(&self.ed25519_seed)
    }

    pub fn peer_id(&self) -> PeerId {
        PeerId(self.signing_key().verifying_key().to_bytes())
    }

    pub fn x25519_public_key(&self) -> [u8; 32] {
        X25519PublicKey::from(&StaticSecret::from(self.x25519_seed)).to_bytes()
    }

    pub fn sign_static_key_binding(&self) -> [u8; 64] {
        let mut message = b"freeborn-weave-static-key-v1".to_vec();
        message.extend_from_slice(&self.x25519_public_key());
        self.signing_key().sign(&message).to_bytes()
    }

    pub fn verify_peer_id(peer: PeerId) -> Result<VerifyingKey, CryptoError> {
        VerifyingKey::from_bytes(&peer.0).map_err(|_| CryptoError::InvalidPeerId)
    }

    pub fn verify_static_key_binding(
        peer: PeerId,
        x25519_public: [u8; 32],
        signature: &[u8],
    ) -> Result<(), CryptoError> {
        let key = Self::verify_peer_id(peer)?;
        let signature =
            Signature::try_from(signature).map_err(|_| CryptoError::InvalidStaticKeyBinding)?;
        let mut message = b"freeborn-weave-static-key-v1".to_vec();
        message.extend_from_slice(&x25519_public);
        key.verify(&message, &signature)
            .map_err(|_| CryptoError::InvalidStaticKeyBinding)
    }
}

pub struct NoiseHandshake {
    state: HandshakeState,
}

impl NoiseHandshake {
    pub fn initiator(identity: &Identity) -> Result<Self, CryptoError> {
        Self::build(true, identity)
    }

    pub fn responder(identity: &Identity) -> Result<Self, CryptoError> {
        Self::build(false, identity)
    }

    pub fn initiator_ik(identity: &Identity, remote_static: [u8; 32]) -> Result<Self, CryptoError> {
        Self::build_ik(true, identity, remote_static)
    }

    pub fn responder_ik(identity: &Identity, remote_static: [u8; 32]) -> Result<Self, CryptoError> {
        Self::build_ik(false, identity, remote_static)
    }

    fn build(initiator: bool, identity: &Identity) -> Result<Self, CryptoError> {
        let params: NoiseParams = NOISE_XX
            .parse()
            .map_err(|_| CryptoError::InvalidParameters)?;
        let builder = Builder::new(params).local_private_key(&identity.x25519_seed);
        let state = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        Ok(Self { state })
    }

    fn build_ik(
        initiator: bool,
        identity: &Identity,
        remote_static: [u8; 32],
    ) -> Result<Self, CryptoError> {
        let params: NoiseParams = "Noise_IK_25519_ChaChaPoly_BLAKE2s"
            .parse()
            .map_err(|_| CryptoError::InvalidParameters)?;
        let mut builder = Builder::new(params).local_private_key(&identity.x25519_seed);
        builder = builder.remote_public_key(&remote_static);
        let state = if initiator {
            builder.build_initiator()?
        } else {
            builder.build_responder()?
        };
        Ok(Self { state })
    }

    pub fn write_message(
        &mut self,
        payload: &[u8],
        output: &mut [u8],
    ) -> Result<usize, CryptoError> {
        Ok(self.state.write_message(payload, output)?)
    }

    pub fn read_message(&mut self, input: &[u8], output: &mut [u8]) -> Result<usize, CryptoError> {
        Ok(self.state.read_message(input, output)?)
    }

    pub fn is_finished(&self) -> bool {
        self.state.is_handshake_finished()
    }

    pub fn remote_static(&self) -> Option<[u8; 32]> {
        self.state.get_remote_static()?.try_into().ok()
    }

    pub fn into_session(self) -> Result<NoiseSession, CryptoError> {
        if !self.state.is_handshake_finished() {
            return Err(CryptoError::HandshakeIncomplete);
        }
        Ok(NoiseSession {
            state: self.state.into_transport_mode()?,
        })
    }
}

pub struct NoiseSession {
    state: snow::TransportState,
}

impl NoiseSession {
    pub fn encrypt(&mut self, plaintext: &[u8], output: &mut [u8]) -> Result<usize, CryptoError> {
        Ok(self.state.write_message(plaintext, output)?)
    }

    pub fn decrypt(&mut self, ciphertext: &[u8], output: &mut [u8]) -> Result<usize, CryptoError> {
        Ok(self.state.read_message(ciphertext, output)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_stable_and_validates_peer_id() -> Result<(), CryptoError> {
        let identity = Identity::from_seed([42; 32]);
        assert_eq!(identity.peer_id(), Identity::from_seed([42; 32]).peer_id());
        assert!(Identity::verify_peer_id(identity.peer_id()).is_ok());
        let binding = identity.sign_static_key_binding();
        Identity::verify_static_key_binding(
            identity.peer_id(),
            identity.x25519_public_key(),
            &binding,
        )?;
        assert!(
            Identity::verify_static_key_binding(identity.peer_id(), [0; 32], &binding).is_err()
        );
        Ok(())
    }

    #[test]
    fn noise_xx_handshake_encrypts_payload() -> Result<(), CryptoError> {
        let initiator_identity = Identity::from_seed([11; 32]);
        let responder_identity = Identity::from_seed([12; 32]);
        let mut initiator = NoiseHandshake::initiator(&initiator_identity)?;
        let mut responder = NoiseHandshake::responder(&responder_identity)?;
        let mut first = [0; 256];
        let first_len = initiator.write_message(b"", &mut first)?;
        let mut scratch = [0; 256];
        responder.read_message(&first[..first_len], &mut scratch)?;
        let mut second = [0; 256];
        let second_len = responder.write_message(b"", &mut second)?;
        initiator.read_message(&second[..second_len], &mut scratch)?;
        let mut third = [0; 256];
        let third_len = initiator.write_message(b"", &mut third)?;
        responder.read_message(&third[..third_len], &mut scratch)?;
        let mut initiator_session = initiator.into_session()?;
        let mut responder_session = responder.into_session()?;
        let mut ciphertext = [0; 128];
        let ciphertext_len = initiator_session.encrypt(b"packet", &mut ciphertext)?;
        let mut plaintext = [0; 128];
        let plaintext_len =
            responder_session.decrypt(&ciphertext[..ciphertext_len], &mut plaintext)?;
        assert_eq!(&plaintext[..plaintext_len], b"packet");
        Ok(())
    }

    #[test]
    fn noise_ik_uses_paired_static_keys() -> Result<(), CryptoError> {
        let initiator_identity = Identity::from_seed([1; 32]);
        let responder_identity = Identity::from_seed([2; 32]);
        let mut initiator = NoiseHandshake::initiator_ik(
            &initiator_identity,
            responder_identity.x25519_public_key(),
        )?;
        let mut responder = NoiseHandshake::responder_ik(
            &responder_identity,
            initiator_identity.x25519_public_key(),
        )?;
        let mut first = [0; 256];
        let first_len = initiator.write_message(b"", &mut first)?;
        let mut scratch = [0; 256];
        responder.read_message(&first[..first_len], &mut scratch)?;
        let mut second = [0; 256];
        let second_len = responder.write_message(b"", &mut second)?;
        initiator.read_message(&second[..second_len], &mut scratch)?;
        assert!(initiator.is_finished());
        assert!(responder.is_finished());
        Ok(())
    }
}
