use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use weave_tun::MobileResourceProfile;
use zeroize::Zeroizing;

use crate::{MessageRecord, StorageMode, WeaveFfiError};

const ENC_FILENAME: &str = "messages.enc";
const JSONL_FILENAME: &str = "messages.jsonl";
const KEY_CONTEXT: &[u8] = b"freeborn/weave-ffi/message-store/v1";
const AAD_PREFIX: &[u8] = b"freeborn-ffi-msg-v1:";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct StoredEnvelope {
    id: u64,
    peer_id: String,
    body: String,
    direction: String,
    timestamp_ms: u64,
}

impl From<&MessageRecord> for StoredEnvelope {
    fn from(value: &MessageRecord) -> Self {
        Self {
            id: value.id,
            peer_id: value.peer_id.clone(),
            body: value.body.clone(),
            direction: value.direction.clone(),
            timestamp_ms: value.timestamp_ms,
        }
    }
}

impl From<StoredEnvelope> for MessageRecord {
    fn from(value: StoredEnvelope) -> Self {
        Self {
            id: value.id,
            peer_id: value.peer_id,
            body: value.body,
            direction: value.direction,
            timestamp_ms: value.timestamp_ms,
        }
    }
}

pub(crate) fn derive_storage_key(ed25519_seed: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(*blake3::keyed_hash(ed25519_seed, KEY_CONTEXT).as_bytes())
}

pub(crate) fn ensure_private_dir(path: &Path) -> Result<(), WeaveFfiError> {
    if !path.exists() {
        fs::create_dir_all(path)
            .map_err(|err| WeaveFfiError::IoError(format!("create_dir_all failed: {err}")))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|err| WeaveFfiError::IoError(format!("chmod 0700 failed: {err}")))?;
    }
    Ok(())
}

pub(crate) fn check_private_regular_file(path: &Path) -> Result<(), WeaveFfiError> {
    let meta = fs::symlink_metadata(path)
        .map_err(|err| WeaveFfiError::IoError(format!("stat {} failed: {err}", path.display())))?;
    if !meta.file_type().is_file() {
        return Err(WeaveFfiError::InsecureState(format!(
            "{} must be a regular file (symlinks rejected)",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(WeaveFfiError::InsecureState(format!(
                "{} permissions are too broad; expected 0600",
                path.display()
            )));
        }
    }
    Ok(())
}

pub(crate) fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), WeaveFfiError> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or_else(|| WeaveFfiError::IoError("path has no parent directory".to_owned()))?;
    ensure_private_dir(parent)?;
    if fs::symlink_metadata(path).is_ok() {
        check_private_regular_file(path)?;
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let nonce = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .ok_or_else(|| WeaveFfiError::IoError("path has no file name".to_owned()))?;
    tmp_name.push(format!(".tmp-{}-{timestamp}-{nonce}", std::process::id()));
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let result = (|| -> Result<(), WeaveFfiError> {
        let mut file = opts
            .open(&tmp_path)
            .map_err(|err| WeaveFfiError::IoError(format!("create temp failed: {err}")))?;
        file.write_all(bytes)
            .map_err(|err| WeaveFfiError::IoError(format!("write temp failed: {err}")))?;
        file.sync_all()
            .map_err(|err| WeaveFfiError::IoError(format!("sync temp failed: {err}")))?;
        fs::rename(&tmp_path, path)
            .map_err(|err| WeaveFfiError::IoError(format!("rename temp failed: {err}")))?;
        fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|err| WeaveFfiError::IoError(format!("sync parent failed: {err}")))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

fn record_aad(seq: u64) -> Vec<u8> {
    let mut aad = Vec::with_capacity(AAD_PREFIX.len() + 8);
    aad.extend_from_slice(AAD_PREFIX);
    aad.extend_from_slice(&seq.to_be_bytes());
    aad
}

fn encrypt_record(key: &[u8; 32], seq: u64, msg: &MessageRecord) -> Result<Vec<u8>, WeaveFfiError> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce_bytes = [0u8; 24];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|err| WeaveFfiError::CryptoError(format!("CSPRNG failed: {err}")))?;
    let nonce = XNonce::from_slice(&nonce_bytes);
    let envelope = StoredEnvelope::from(msg);
    let plaintext = Zeroizing::new(
        serde_json::to_vec(&envelope)
            .map_err(|err| WeaveFfiError::StorageError(format!("serialize failed: {err}")))?,
    );
    let aad = record_aad(seq);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext.as_slice(),
                aad: &aad,
            },
        )
        .map_err(|_| WeaveFfiError::CryptoError("AEAD encrypt failed".to_owned()))?;
    let ct_len = u32::try_from(ciphertext.len())
        .map_err(|_| WeaveFfiError::StorageError("encrypted record exceeds u32".to_owned()))?;
    let mut out = Vec::with_capacity(8 + 24 + 4 + ciphertext.len());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct_len.to_be_bytes());
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn read_encrypted_records(
    path: &Path,
    key: &[u8; 32],
) -> Result<Vec<MessageRecord>, WeaveFfiError> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(Vec::new());
    }
    check_private_regular_file(path)?;
    let data = fs::read(path)
        .map_err(|err| WeaveFfiError::IoError(format!("read encrypted store failed: {err}")))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut pos = 0usize;
    let mut expected_seq = 1u64;
    let mut out = Vec::new();
    while pos < data.len() {
        if data.len() - pos < 8 + 24 + 4 {
            return Err(WeaveFfiError::StorageError(
                "truncated encrypted message record header".to_owned(),
            ));
        }
        let seq_bytes: [u8; 8] = data[pos..pos + 8]
            .try_into()
            .map_err(|_| WeaveFfiError::StorageError("invalid record seq".to_owned()))?;
        let seq = u64::from_be_bytes(seq_bytes);
        if seq != expected_seq {
            return Err(WeaveFfiError::StorageError(format!(
                "encrypted message sequence mismatch: expected {expected_seq}, got {seq}"
            )));
        }
        pos += 8;
        let nonce_bytes: [u8; 24] = data[pos..pos + 24]
            .try_into()
            .map_err(|_| WeaveFfiError::StorageError("invalid record nonce".to_owned()))?;
        pos += 24;
        let len_bytes: [u8; 4] = data[pos..pos + 4]
            .try_into()
            .map_err(|_| WeaveFfiError::StorageError("invalid record length".to_owned()))?;
        let ct_len = u32::from_be_bytes(len_bytes) as usize;
        pos += 4;
        if data.len() - pos < ct_len {
            return Err(WeaveFfiError::StorageError(
                "truncated encrypted message ciphertext".to_owned(),
            ));
        }
        let ct = &data[pos..pos + ct_len];
        pos += ct_len;
        let aad = record_aad(seq);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    XNonce::from_slice(&nonce_bytes),
                    Payload { msg: ct, aad: &aad },
                )
                .map_err(|_| {
                    WeaveFfiError::CryptoError("encrypted message authentication failed".to_owned())
                })?,
        );
        let env: StoredEnvelope = serde_json::from_slice(&plaintext).map_err(|err| {
            WeaveFfiError::StorageError(format!("invalid message payload JSON: {err}"))
        })?;
        out.push(env.into());
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or_else(|| WeaveFfiError::StorageError("record sequence overflow".to_owned()))?;
    }
    Ok(out)
}

fn read_jsonl_records(path: &Path) -> Result<Vec<MessageRecord>, WeaveFfiError> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(Vec::new());
    }
    check_private_regular_file(path)?;
    let file = fs::File::open(path)
        .map_err(|err| WeaveFfiError::IoError(format!("open jsonl store failed: {err}")))?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines() {
        let line =
            line.map_err(|err| WeaveFfiError::IoError(format!("read jsonl line failed: {err}")))?;
        if line.trim().is_empty() {
            continue;
        }
        let env: StoredEnvelope = serde_json::from_str(&line)
            .map_err(|err| WeaveFfiError::StorageError(format!("invalid jsonl record: {err}")))?;
        out.push(env.into());
    }
    Ok(out)
}

pub(crate) struct MobileMessageStore {
    mode: StorageMode,
    state_dir: PathBuf,
    key: Zeroizing<[u8; 32]>,
    profile: MobileResourceProfile,
    next_id: u64,
    by_peer: HashMap<String, VecDeque<MessageRecord>>,
}

impl MobileMessageStore {
    pub(crate) fn init(
        state_dir: PathBuf,
        mode: StorageMode,
        seed: &[u8; 32],
        profile: MobileResourceProfile,
    ) -> Result<Self, WeaveFfiError> {
        let key = derive_storage_key(seed);
        let loaded = match mode {
            StorageMode::Encrypted => read_encrypted_records(&state_dir.join(ENC_FILENAME), &key)?,
            StorageMode::Unencrypted => read_jsonl_records(&state_dir.join(JSONL_FILENAME))?,
            StorageMode::RamOnly => Vec::new(),
        };
        let mut store = Self {
            mode,
            state_dir,
            key,
            profile,
            next_id: 1,
            by_peer: HashMap::new(),
        };
        for record in loaded {
            if record.id >= store.next_id {
                store.next_id = record.id.saturating_add(1);
            }
            store.insert_bounded(record);
        }
        Ok(store)
    }

    fn insert_bounded(&mut self, msg: MessageRecord) {
        if !self.by_peer.contains_key(&msg.peer_id)
            && self.by_peer.len() >= self.profile.max_cached_peers
            && let Some(oldest_key) = self.by_peer.keys().next().cloned()
        {
            self.by_peer.remove(&oldest_key);
        }
        let queue = self.by_peer.entry(msg.peer_id.clone()).or_default();
        while queue.len() >= self.profile.max_messages_per_peer {
            queue.pop_front();
        }
        queue.push_back(msg);
    }

    fn ordered_records(&self) -> Vec<&MessageRecord> {
        let mut all: Vec<&MessageRecord> = self.by_peer.values().flatten().collect();
        all.sort_by_key(|m| m.id);
        all
    }

    fn flush_to_disk(&self) -> Result<(), WeaveFfiError> {
        match self.mode {
            StorageMode::RamOnly => Ok(()),
            StorageMode::Encrypted => {
                let mut buf = Vec::new();
                for (idx, msg) in self.ordered_records().into_iter().enumerate() {
                    let seq = (idx as u64) + 1;
                    buf.extend_from_slice(&encrypt_record(&self.key, seq, msg)?);
                }
                write_private_file_atomic(&self.state_dir.join(ENC_FILENAME), &buf)
            }
            StorageMode::Unencrypted => {
                let mut buf = Vec::new();
                for msg in self.ordered_records() {
                    let line =
                        serde_json::to_string(&StoredEnvelope::from(msg)).map_err(|err| {
                            WeaveFfiError::StorageError(format!("serialize jsonl failed: {err}"))
                        })?;
                    buf.extend_from_slice(line.as_bytes());
                    buf.push(b'\n');
                }
                write_private_file_atomic(&self.state_dir.join(JSONL_FILENAME), &buf)
            }
        }
    }

    pub(crate) fn push(
        &mut self,
        peer_id: String,
        body: String,
        direction: &str,
        timestamp_ms: u64,
    ) -> Result<MessageRecord, WeaveFfiError> {
        let record = MessageRecord {
            id: self.next_id,
            peer_id,
            body,
            direction: direction.to_owned(),
            timestamp_ms,
        };
        self.next_id = self.next_id.saturating_add(1);
        self.insert_bounded(record.clone());
        self.flush_to_disk()?;
        Ok(record)
    }

    pub(crate) fn list(&self, peer_id: &str, limit: usize) -> Vec<MessageRecord> {
        let Some(queue) = self.by_peer.get(peer_id) else {
            return Vec::new();
        };
        let cap = limit.min(self.profile.max_messages_per_peer);
        let skip = queue.len().saturating_sub(cap);
        queue.iter().skip(skip).cloned().collect()
    }

    pub(crate) fn clear(&mut self, peer_id: Option<&str>) -> Result<(), WeaveFfiError> {
        match peer_id {
            Some(id) => {
                self.by_peer.remove(id);
            }
            None => {
                self.by_peer.clear();
            }
        }
        self.flush_to_disk()
    }
}
