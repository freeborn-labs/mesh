use anyhow::{Context, Result};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use mesh_ipc::{MessageStorageMode, StorageModeResponse, StoredMessage};
use std::{
    collections::{HashMap, VecDeque},
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

pub const MAX_MESSAGES_PER_PEER: usize = 200;
const ENC_FILENAME: &str = "messages.enc";
const JSONL_FILENAME: &str = "messages.jsonl";
const MODE_FILENAME: &str = "storage_mode.json";
const AAD_PREFIX: &[u8] = b"freeborn-msg-v1:";
const KEY_CONTEXT: &[u8] = b"freeborn/mesh/message-store/v1";

pub fn derive_storage_key(ed25519_seed: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(*blake3::keyed_hash(ed25519_seed, KEY_CONTEXT).as_bytes())
}

fn check_private_regular_file(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("failed to inspect {}", path.display()))?;
    if !meta.file_type().is_file() {
        anyhow::bail!(
            "{} must be a regular file (symlinks rejected)",
            path.display()
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            anyhow::bail!(
                "{} permissions are too broad; expected 0600",
                path.display()
            );
        }
    }
    Ok(())
}

fn open_private_append(path: &Path) -> Result<fs::File> {
    if fs::symlink_metadata(path).is_ok() {
        check_private_regular_file(path)?;
    } else if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .with_context(|| format!("failed to open {}", path.display()))
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .with_context(|| format!("path {} has no parent directory", path.display()))?;
    if fs::symlink_metadata(path).is_ok() {
        check_private_regular_file(path)?;
    } else {
        fs::create_dir_all(parent)?;
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let nonce = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .with_context(|| format!("path {} has no file name", path.display()))?;
    tmp_name.push(format!(".tmp-{}-{timestamp}-{nonce}", std::process::id()));
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let result = (|| -> Result<()> {
        let mut file = opts
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&tmp_path, path).with_context(|| {
            format!(
                "failed to rename {} to {}",
                tmp_path.display(),
                path.display()
            )
        })?;
        fs::File::open(parent)?.sync_all()?;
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

fn encrypt_record(key: &[u8; 32], seq: u64, msg: &StoredMessage) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut nonce_bytes = [0u8; 24];
    getrandom::fill(&mut nonce_bytes)
        .map_err(|err| anyhow::anyhow!("CSPRNG failed generating message nonce: {err}"))?;
    let nonce = XNonce::from_slice(&nonce_bytes);
    let plaintext = Zeroizing::new(serde_json::to_vec(msg)?);
    let aad = record_aad(seq);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext.as_slice(),
                aad: &aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("failed to encrypt message record"))?;
    let ct_len = u32::try_from(ciphertext.len())
        .map_err(|_| anyhow::anyhow!("encrypted message record too large"))?;
    let mut out = Vec::with_capacity(8 + 24 + 4 + ciphertext.len());
    out.extend_from_slice(&seq.to_be_bytes());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct_len.to_be_bytes());
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn read_encrypted_records(path: &Path, key: &[u8; 32]) -> Result<Vec<StoredMessage>> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(Vec::new());
    }
    check_private_regular_file(path)?;
    let data = fs::read(path)
        .with_context(|| format!("failed to read encrypted store {}", path.display()))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let mut pos = 0usize;
    let mut expected_seq = 1u64;
    let mut out = Vec::new();
    while pos < data.len() {
        if data.len() - pos < 8 + 24 + 4 {
            anyhow::bail!("truncated encrypted message record header");
        }
        let seq_bytes: [u8; 8] = data[pos..pos + 8]
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid record seq"))?;
        let seq = u64::from_be_bytes(seq_bytes);
        if seq != expected_seq {
            anyhow::bail!(
                "encrypted message record sequence mismatch: expected {expected_seq}, got {seq}"
            );
        }
        pos += 8;
        let nonce_bytes: [u8; 24] = data[pos..pos + 24]
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid record nonce"))?;
        pos += 24;
        let len_bytes: [u8; 4] = data[pos..pos + 4]
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid record length"))?;
        let ct_len = u32::from_be_bytes(len_bytes) as usize;
        pos += 4;
        if data.len() - pos < ct_len {
            anyhow::bail!("truncated encrypted message record body");
        }
        let ciphertext = &data[pos..pos + ct_len];
        pos += ct_len;
        let aad = record_aad(expected_seq);
        let plaintext = Zeroizing::new(
            cipher
                .decrypt(
                    XNonce::from_slice(&nonce_bytes),
                    Payload {
                        msg: ciphertext,
                        aad: &aad,
                    },
                )
                .map_err(|_| {
                    anyhow::anyhow!("failed to decrypt message record (wrong key or tampered data)")
                })?,
        );
        let msg: StoredMessage = serde_json::from_slice(plaintext.as_slice())
            .context("invalid JSON inside encrypted message record")?;
        out.push(msg);
        expected_seq = expected_seq
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("encrypted message record sequence overflow"))?;
    }
    Ok(out)
}

fn read_jsonl_records(path: &Path) -> Result<Vec<StoredMessage>> {
    if fs::symlink_metadata(path).is_err() {
        return Ok(Vec::new());
    }
    check_private_regular_file(path)?;
    let file = fs::File::open(path)?;
    let reader = BufReader::new(file);
    let mut out = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let msg: StoredMessage =
            serde_json::from_str(trimmed).context("invalid JSONL message record")?;
        out.push(msg);
    }
    Ok(out)
}

struct SealedRamText {
    nonce: [u8; 24],
    ciphertext: Vec<u8>,
}

impl Drop for SealedRamText {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.nonce.zeroize();
        self.ciphertext.zeroize();
    }
}

fn generate_ephemeral_ram_key() -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    let _ = getrandom::fill(&mut *key);
    key
}

fn ram_aad(id: u64) -> [u8; 24] {
    let mut aad = [0u8; 24];
    aad[..16].copy_from_slice(b"freeborn-ram-v1:");
    aad[16..].copy_from_slice(&id.to_be_bytes());
    aad
}

fn seal_ram_text(key: &[u8; 32], id: u64, text: &str) -> Result<SealedRamText> {
    let mut nonce = [0u8; 24];
    getrandom::fill(&mut nonce)
        .map_err(|err| anyhow::anyhow!("CSPRNG failed for RAM message nonce: {err}"))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let aad = ram_aad(id);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: text.as_bytes(),
                aad: &aad,
            },
        )
        .map_err(|_| anyhow::anyhow!("failed to encrypt RAM message"))?;
    Ok(SealedRamText { nonce, ciphertext })
}

fn open_ram_text(key: &[u8; 32], id: u64, sealed: &SealedRamText) -> Option<String> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let aad = ram_aad(id);
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                XNonce::from_slice(&sealed.nonce),
                Payload {
                    msg: &sealed.ciphertext,
                    aad: &aad,
                },
            )
            .ok()?,
    );
    String::from_utf8(plain.to_vec()).ok()
}

struct StoredEntry {
    id: u64,
    peer_id: String,
    direction: String,
    text: Zeroizing<String>,
    timestamp_ms: u64,
    transport: String,
    expires_at_ms: Option<u64>,
}

impl StoredEntry {
    fn from_stored(msg: StoredMessage) -> Self {
        Self {
            id: msg.id,
            peer_id: msg.peer_id,
            direction: msg.direction,
            text: Zeroizing::new(msg.text),
            timestamp_ms: msg.timestamp_ms,
            transport: msg.transport,
            expires_at_ms: msg.expires_at_ms,
        }
    }

    fn to_stored(&self) -> StoredMessage {
        StoredMessage {
            id: self.id,
            peer_id: self.peer_id.clone(),
            direction: self.direction.clone(),
            text: (*self.text).clone(),
            timestamp_ms: self.timestamp_ms,
            transport: self.transport.clone(),
            expires_at_ms: self.expires_at_ms,
        }
    }
}
struct StoreInner {
    mode: MessageStorageMode,
    state_dir: Option<PathBuf>,
    key: Option<Zeroizing<[u8; 32]>>,
    ram_key: Zeroizing<[u8; 32]>,
    sealed_ram: HashMap<u64, SealedRamText>,
    seq: u64,
    threads: HashMap<String, VecDeque<StoredEntry>>,
}

impl StoreInner {
    fn enc_path(&self) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|d| d.join(ENC_FILENAME))
    }

    fn jsonl_path(&self) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|d| d.join(JSONL_FILENAME))
    }

    fn mode_path(&self) -> Option<PathBuf> {
        self.state_dir.as_ref().map(|d| d.join(MODE_FILENAME))
    }

    fn disk_files_present(&self) -> bool {
        let enc = self
            .enc_path()
            .is_some_and(|p| fs::symlink_metadata(p).is_ok());
        let jsonl = self
            .jsonl_path()
            .is_some_and(|p| fs::symlink_metadata(p).is_ok());
        enc || jsonl
    }

    fn push_memory(&mut self, mut msg: StoredEntry) -> bool {
        if self.mode == MessageStorageMode::RamOnly
            && let Ok(sealed) = seal_ram_text(&self.ram_key, msg.id, &msg.text)
        {
            self.sealed_ram.insert(msg.id, sealed);
            msg.text.clear();
        }
        let queue = self.threads.entry(msg.peer_id.clone()).or_default();
        let mut evicted = false;
        while queue.len() >= MAX_MESSAGES_PER_PEER {
            if let Some(removed) = queue.pop_front() {
                self.sealed_ram.remove(&removed.id);
            }
            evicted = true;
        }
        queue.push_back(msg);
        evicted
    }

    fn materialize(&self, entry: &StoredEntry) -> StoredMessage {
        let mut msg = entry.to_stored();
        if let Some(sealed) = self.sealed_ram.get(&entry.id)
            && let Some(text) = open_ram_text(&self.ram_key, entry.id, sealed)
        {
            msg.text = text;
        }
        msg
    }

    fn all_messages(&self) -> Vec<StoredMessage> {
        let mut all: Vec<StoredMessage> = self
            .threads
            .values()
            .flat_map(|q| q.iter().map(|m| self.materialize(m)))
            .collect();
        all.sort_by_key(|m| m.id);
        all
    }

    fn rewrite_disk(&mut self, remaining: &[StoredMessage], context: &str) {
        match self.mode {
            MessageStorageMode::Encrypted => {
                if let (Some(path), Some(key)) = (self.enc_path(), self.key.as_deref()) {
                    if remaining.is_empty() {
                        if let Err(err) = fs::remove_file(&path)
                            && err.kind() != std::io::ErrorKind::NotFound
                        {
                            tracing::warn!(error = %err, path = %path.display(), "failed to remove encrypted message store ({context})");
                        }
                        self.seq = 0;
                    } else {
                        match rewrite_encrypted_buffer(key, remaining) {
                            Ok(bytes) => {
                                if let Err(err) = write_private_file(&path, &bytes) {
                                    tracing::warn!(error = %err, path = %path.display(), "failed to rewrite encrypted message store ({context})");
                                }
                                self.seq = remaining.len() as u64;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "failed to serialize encrypted message store ({context})");
                            }
                        }
                    }
                }
            }
            MessageStorageMode::Unencrypted => {
                if let Some(path) = self.jsonl_path() {
                    if remaining.is_empty() {
                        if let Err(err) = fs::remove_file(&path)
                            && err.kind() != std::io::ErrorKind::NotFound
                        {
                            tracing::warn!(error = %err, path = %path.display(), "failed to remove plaintext message store ({context})");
                        }
                    } else {
                        match rewrite_jsonl_buffer(remaining) {
                            Ok(bytes) => {
                                if let Err(err) = write_private_file(&path, &bytes) {
                                    tracing::warn!(error = %err, path = %path.display(), "failed to rewrite plaintext message store ({context})");
                                }
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "failed to serialize plaintext message store ({context})");
                            }
                        }
                    }
                }
            }
            MessageStorageMode::RamOnly => {}
        }
    }

    fn purge_expired(&mut self) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let mut pruned = false;
        for queue in self.threads.values_mut() {
            let before = queue.len();
            let sealed_ram = &mut self.sealed_ram;
            queue.retain(|m| {
                let keep = m.expires_at_ms.is_none_or(|exp| exp > now_ms);
                if !keep {
                    sealed_ram.remove(&m.id);
                }
                keep
            });
            if queue.len() != before {
                pruned = true;
            }
        }
        self.threads.retain(|_, q| !q.is_empty());
        if pruned {
            let remaining = self.all_messages();
            self.rewrite_disk(&remaining, "TTL purge");
        }
    }
}

pub struct MessageStore {
    next_id: AtomicU64,
    inner: Mutex<StoreInner>,
}

impl MessageStore {
    pub fn new_ram_only() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            inner: Mutex::new(StoreInner {
                mode: MessageStorageMode::RamOnly,
                state_dir: None,
                key: None,
                ram_key: generate_ephemeral_ram_key(),
                sealed_ram: HashMap::new(),
                seq: 0,
                threads: HashMap::new(),
            }),
        }
    }

    pub fn init(&self, state_dir: &Path, storage_key: Zeroizing<[u8; 32]>) -> Result<()> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("message store mutex poisoned"))?;
        guard.state_dir = Some(state_dir.to_path_buf());
        guard.key = Some(storage_key);

        let mode = if let Some(mode_path) = guard.mode_path()
            && fs::symlink_metadata(&mode_path).is_ok()
        {
            check_private_regular_file(&mode_path)?;
            let raw = fs::read_to_string(&mode_path)?;
            serde_json::from_str::<MessageStorageMode>(raw.trim()).unwrap_or_default()
        } else {
            MessageStorageMode::Encrypted
        };
        guard.mode = mode;

        let loaded = match mode {
            MessageStorageMode::Encrypted => {
                if let (Some(path), Some(key)) = (guard.enc_path(), guard.key.as_deref()) {
                    read_encrypted_records(&path, key)?
                } else {
                    Vec::new()
                }
            }
            MessageStorageMode::Unencrypted => {
                if let Some(path) = guard.jsonl_path() {
                    read_jsonl_records(&path)?
                } else {
                    Vec::new()
                }
            }
            MessageStorageMode::RamOnly => Vec::new(),
        };

        let mut max_id = 0u64;
        guard.threads.clear();
        guard.sealed_ram.clear();
        guard.seq = 0;
        let mut evicted = false;
        for msg in loaded {
            if msg.id > max_id {
                max_id = msg.id;
            }
            guard.seq += 1;
            evicted |= guard.push_memory(StoredEntry::from_stored(msg));
        }
        guard.purge_expired();
        if evicted {
            let remaining = guard.all_messages();
            guard.rewrite_disk(&remaining, "init compaction");
        }
        self.next_id.store(max_id + 1, Ordering::Relaxed);
        Ok(())
    }

    pub fn push(
        &self,
        peer_id: &str,
        direction: &str,
        text: &str,
        transport: &str,
    ) -> StoredMessage {
        self.push_with_ttl(peer_id, direction, text, transport, None)
    }

    pub fn push_with_ttl(
        &self,
        peer_id: &str,
        direction: &str,
        text: &str,
        transport: &str,
        ttl_secs: Option<u64>,
    ) -> StoredMessage {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let expires_at_ms = ttl_secs
            .filter(|&s| s > 0)
            .map(|s| now_ms.saturating_add(s.saturating_mul(1000)));
        let msg = StoredMessage {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            peer_id: peer_id.to_owned(),
            direction: direction.to_owned(),
            text: text.to_owned(),
            timestamp_ms: now_ms,
            transport: transport.to_owned(),
            expires_at_ms,
        };
        if let Ok(mut guard) = self.inner.lock() {
            let evicted = guard.push_memory(StoredEntry::from_stored(msg.clone()));
            if evicted {
                let remaining = guard.all_messages();
                guard.rewrite_disk(&remaining, "cap compaction");
            } else {
                match guard.mode {
                    MessageStorageMode::Encrypted => {
                        guard.seq += 1;
                        let seq = guard.seq;
                        if let (Some(path), Some(key)) = (guard.enc_path(), guard.key.as_deref()) {
                            match encrypt_record(key, seq, &msg) {
                                Ok(record) => match open_private_append(&path) {
                                    Ok(mut file) => {
                                        if let Err(err) =
                                            file.write_all(&record).and_then(|()| file.sync_all())
                                        {
                                            tracing::warn!(
                                                error = %err,
                                                path = %path.display(),
                                                "failed to write/sync encrypted message record"
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        tracing::warn!(
                                            error = %err,
                                            path = %path.display(),
                                            "failed to open encrypted message store for append"
                                        );
                                    }
                                },
                                Err(err) => {
                                    tracing::warn!(error = %err, "failed to encrypt message record");
                                }
                            }
                        }
                    }
                    MessageStorageMode::Unencrypted => {
                        if let Some(path) = guard.jsonl_path() {
                            match serde_json::to_vec(&msg) {
                                Ok(mut line) => {
                                    line.push(b'\n');
                                    match open_private_append(&path) {
                                        Ok(mut file) => {
                                            if let Err(err) =
                                                file.write_all(&line).and_then(|()| file.sync_all())
                                            {
                                                tracing::warn!(
                                                    error = %err,
                                                    path = %path.display(),
                                                    "failed to write/sync plaintext message record"
                                                );
                                            }
                                        }
                                        Err(err) => {
                                            tracing::warn!(
                                                error = %err,
                                                path = %path.display(),
                                                "failed to open plaintext message store for append"
                                            );
                                        }
                                    }
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "failed to serialize message record");
                                }
                            }
                        }
                    }
                    MessageStorageMode::RamOnly => {}
                }
            }
        }
        msg
    }

    pub fn list(&self, peer_id: Option<&str>) -> Vec<StoredMessage> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard.purge_expired();
        match peer_id {
            Some(peer) => guard
                .threads
                .get(peer)
                .map(|q| q.iter().map(|m| guard.materialize(m)).collect())
                .unwrap_or_default(),
            None => guard.all_messages(),
        }
    }

    pub fn clear(&self, peer_id: Option<&str>) -> usize {
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        let removed = match peer_id {
            Some(peer) => guard.threads.remove(peer).map_or(0, |q| {
                let len = q.len();
                for m in q {
                    guard.sealed_ram.remove(&m.id);
                }
                len
            }),
            None => {
                let count: usize = guard.threads.values().map(|q| q.len()).sum();
                guard.threads.clear();
                guard.sealed_ram.clear();
                count
            }
        };
        let remaining = guard.all_messages();
        guard.rewrite_disk(&remaining, "clear");
        removed
    }

    pub fn storage_status(&self) -> StorageModeResponse {
        let Ok(guard) = self.inner.lock() else {
            return StorageModeResponse {
                mode: MessageStorageMode::Encrypted,
                disk_files_present: false,
            };
        };
        StorageModeResponse {
            mode: guard.mode,
            disk_files_present: guard.disk_files_present(),
        }
    }

    pub fn set_mode(
        &self,
        next: MessageStorageMode,
        migrate: bool,
        wipe_disk: bool,
    ) -> Result<StorageModeResponse> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| anyhow::anyhow!("message store mutex poisoned"))?;
        let existing = if migrate {
            guard.all_messages()
        } else {
            Vec::new()
        };

        // Remove old store files so plaintext and ciphertext never coexist.
        if wipe_disk || migrate {
            if let Some(p) = guard.enc_path()
                && fs::symlink_metadata(&p).is_ok()
            {
                let _ = fs::remove_file(&p);
            }
            if let Some(p) = guard.jsonl_path()
                && fs::symlink_metadata(&p).is_ok()
            {
                let _ = fs::remove_file(&p);
            }
        }

        if migrate && !existing.is_empty() {
            match next {
                MessageStorageMode::Encrypted => {
                    if let (Some(path), Some(key)) = (guard.enc_path(), guard.key.as_deref()) {
                        let bytes = rewrite_encrypted_buffer(key, &existing)?;
                        write_private_file(&path, &bytes)?;
                        guard.seq = existing.len() as u64;
                    }
                }
                MessageStorageMode::Unencrypted => {
                    if let Some(path) = guard.jsonl_path() {
                        let bytes = rewrite_jsonl_buffer(&existing)?;
                        write_private_file(&path, &bytes)?;
                    }
                }
                MessageStorageMode::RamOnly => {}
            }
        } else if !migrate {
            guard.threads.clear();
            guard.seq = 0;
        }

        guard.mode = next;
        if let Some(mode_path) = guard.mode_path() {
            let encoded = serde_json::to_vec(&next)?;
            write_private_file(&mode_path, &encoded)?;
        }

        Ok(StorageModeResponse {
            mode: guard.mode,
            disk_files_present: guard.disk_files_present(),
        })
    }
}

fn rewrite_encrypted_buffer(key: &[u8; 32], messages: &[StoredMessage]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (idx, msg) in messages.iter().enumerate() {
        let rec = encrypt_record(key, (idx + 1) as u64, msg)?;
        out.extend_from_slice(&rec);
    }
    Ok(out)
}

fn rewrite_jsonl_buffer(messages: &[StoredMessage]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for msg in messages {
        out.extend_from_slice(&serde_json::to_vec(msg)?);
        out.push(b'\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("freeborn-msg-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn encrypted_mode_roundtrips_across_restart() {
        let dir = temp_dir("enc");
        let key = derive_storage_key(&[7u8; 32]);
        let store1 = MessageStore::new_ram_only();
        store1.init(&dir, key.clone()).unwrap();
        store1.push("peer_a", "out", "hello encrypted", "direct");
        drop(store1);

        let store2 = MessageStore::new_ram_only();
        store2.init(&dir, key).unwrap();
        let list = store2.list(Some("peer_a"));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].text, "hello encrypted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ram_only_creates_no_message_files() {
        let dir = temp_dir("ram");
        let key = derive_storage_key(&[9u8; 32]);
        let store = MessageStore::new_ram_only();
        store.init(&dir, key.clone()).unwrap();
        store
            .set_mode(MessageStorageMode::RamOnly, false, true)
            .unwrap();
        store.push("peer_a", "in", "ephemeral", "direct");
        assert!(!dir.join(ENC_FILENAME).exists());
        assert!(!dir.join(JSONL_FILENAME).exists());

        let store2 = MessageStore::new_ram_only();
        store2.init(&dir, key).unwrap();
        assert!(store2.list(None).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unencrypted_writes_0600_and_wipes_on_switch() {
        let dir = temp_dir("plain");
        let key = derive_storage_key(&[3u8; 32]);
        let store = MessageStore::new_ram_only();
        store.init(&dir, key).unwrap();
        store
            .set_mode(MessageStorageMode::Unencrypted, false, true)
            .unwrap();
        store.push("peer_b", "in", "plaintext test", "relay");
        let jsonl = dir.join(JSONL_FILENAME);
        assert!(jsonl.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&jsonl).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        // Switch Unencrypted -> Encrypted with migrate: deletes plaintext file!
        store
            .set_mode(MessageStorageMode::Encrypted, true, true)
            .unwrap();
        assert!(!jsonl.exists());
        assert!(dir.join(ENC_FILENAME).exists());
        assert_eq!(store.list(Some("peer_b")).len(), 1);

        // Switch to RamOnly with wipe_disk: deletes encrypted file!
        store
            .set_mode(MessageStorageMode::RamOnly, false, true)
            .unwrap();
        assert!(!dir.join(ENC_FILENAME).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expired_messages_are_purged_from_memory_and_disk() {
        let dir = temp_dir("ttl");
        let key = derive_storage_key(&[5u8; 32]);
        let store = MessageStore::new_ram_only();
        store.init(&dir, key).unwrap();
        let mut msg = store.push_with_ttl("peer_ttl", "out", "vanish", "direct", Some(1));
        msg.expires_at_ms = Some(1); // already expired
        if let Ok(mut guard) = store.inner.lock() {
            guard.threads.get_mut("peer_ttl").unwrap()[0] = StoredEntry::from_stored(msg);
        }
        assert!(store.list(Some("peer_ttl")).is_empty());
        assert!(!dir.join(ENC_FILENAME).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expired_messages_are_purged_on_init() {
        let dir = temp_dir("ttl-init");
        let key = derive_storage_key(&[11u8; 32]);
        let expired = StoredMessage {
            id: 1,
            peer_id: "peer_old".into(),
            direction: "out".into(),
            text: "stale".into(),
            timestamp_ms: 1,
            transport: "direct".into(),
            expires_at_ms: Some(1),
        };
        let bytes = rewrite_encrypted_buffer(&key, &[expired]).unwrap();
        let enc_path = dir.join(ENC_FILENAME);
        write_private_file(&enc_path, &bytes).unwrap();

        let store = MessageStore::new_ram_only();
        store.init(&dir, key).unwrap();
        assert!(!enc_path.exists());
        assert!(store.list(None).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn encrypted_store_rejects_reordered_duplicated_and_deleted_records() {
        let dir = temp_dir("seq-aad");
        let key = derive_storage_key(&[13u8; 32]);
        let msg1 = StoredMessage {
            id: 1,
            peer_id: "peer_a".into(),
            direction: "out".into(),
            text: "first".into(),
            timestamp_ms: 10,
            transport: "direct".into(),
            expires_at_ms: None,
        };
        let msg2 = StoredMessage {
            id: 2,
            peer_id: "peer_a".into(),
            direction: "out".into(),
            text: "second".into(),
            timestamp_ms: 20,
            transport: "direct".into(),
            expires_at_ms: None,
        };
        let rec1 = encrypt_record(&key, 1, &msg1).unwrap();
        let rec2 = encrypt_record(&key, 2, &msg2).unwrap();
        let enc_path = dir.join(ENC_FILENAME);

        // Baseline: valid sequence 1, 2 succeeds.
        write_private_file(&enc_path, &[rec1.clone(), rec2.clone()].concat()).unwrap();
        assert_eq!(read_encrypted_records(&enc_path, &key).unwrap().len(), 2);

        // Reordered: 2, 1 rejected.
        write_private_file(&enc_path, &[rec2.clone(), rec1.clone()].concat()).unwrap();
        assert!(read_encrypted_records(&enc_path, &key).is_err());

        // Duplicated: 1, 1 rejected.
        write_private_file(&enc_path, &[rec1.clone(), rec1].concat()).unwrap();
        assert!(read_encrypted_records(&enc_path, &key).is_err());

        // Deleted first record: 2 alone rejected.
        write_private_file(&enc_path, &rec2).unwrap();
        assert!(read_encrypted_records(&enc_path, &key).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pushing_past_cap_compacts_ram_and_disk_encrypted_and_jsonl() {
        let total = MAX_MESSAGES_PER_PEER + 10;

        // Encrypted mode compaction.
        let enc_dir = temp_dir("compact-enc");
        let key = derive_storage_key(&[17u8; 32]);
        let enc_store = MessageStore::new_ram_only();
        enc_store.init(&enc_dir, key.clone()).unwrap();
        for i in 0..total {
            enc_store.push("peer_cap", "out", &format!("msg-{i}"), "direct");
        }
        let ram_msgs = enc_store.list(Some("peer_cap"));
        assert_eq!(ram_msgs.len(), MAX_MESSAGES_PER_PEER);
        assert_eq!(ram_msgs[0].text, "msg-10");
        assert_eq!(ram_msgs.last().unwrap().text, format!("msg-{}", total - 1));

        let disk_msgs = read_encrypted_records(&enc_dir.join(ENC_FILENAME), &key).unwrap();
        assert_eq!(disk_msgs.len(), MAX_MESSAGES_PER_PEER);
        assert_eq!(disk_msgs[0].text, "msg-10");
        assert_eq!(disk_msgs.last().unwrap().text, format!("msg-{}", total - 1));

        // Reload confirms monotonic seq and exact compaction across restart.
        let reloaded = MessageStore::new_ram_only();
        reloaded.init(&enc_dir, key).unwrap();
        assert_eq!(reloaded.list(Some("peer_cap")).len(), MAX_MESSAGES_PER_PEER);
        let _ = fs::remove_dir_all(&enc_dir);

        // Unencrypted JSONL mode compaction.
        let jsonl_dir = temp_dir("compact-jsonl");
        let key2 = derive_storage_key(&[19u8; 32]);
        let jsonl_store = MessageStore::new_ram_only();
        jsonl_store.init(&jsonl_dir, key2).unwrap();
        jsonl_store
            .set_mode(MessageStorageMode::Unencrypted, false, true)
            .unwrap();
        for i in 0..total {
            jsonl_store.push("peer_cap", "in", &format!("line-{i}"), "relay");
        }
        assert_eq!(
            jsonl_store.list(Some("peer_cap")).len(),
            MAX_MESSAGES_PER_PEER
        );
        let jsonl_disk = read_jsonl_records(&jsonl_dir.join(JSONL_FILENAME)).unwrap();
        assert_eq!(jsonl_disk.len(), MAX_MESSAGES_PER_PEER);
        assert_eq!(jsonl_disk[0].text, "line-10");
        assert_eq!(
            jsonl_disk.last().unwrap().text,
            format!("line-{}", total - 1)
        );
        let _ = fs::remove_dir_all(&jsonl_dir);
    }

    #[test]
    fn clear_and_purge_expired_drop_and_zeroize_entries() {
        let dir = temp_dir("zeroize-clear-purge");
        let key = derive_storage_key(&[23u8; 32]);
        let store = MessageStore::new_ram_only();
        store.init(&dir, key.clone()).unwrap();

        let keep = store.push("peer_a", "out", "keep me", "direct");
        let expired_msg = store.push_with_ttl("peer_a", "out", "expire me", "direct", Some(1));
        store.push("peer_b", "in", "clear me", "relay");

        // Mark only the second message of peer_a as expired.
        if let Ok(mut guard) = store.inner.lock() {
            let entry = StoredEntry::from_stored(StoredMessage {
                expires_at_ms: Some(1),
                ..expired_msg
            });
            guard.threads.get_mut("peer_a").unwrap()[1] = entry;
        }

        // purge_expired drops expired entry and retains non-expired entries.
        let peer_a = store.list(Some("peer_a"));
        assert_eq!(peer_a.len(), 1);
        assert_eq!(peer_a[0].id, keep.id);
        let disk_after_purge = read_encrypted_records(&dir.join(ENC_FILENAME), &key).unwrap();
        assert_eq!(disk_after_purge.len(), 2);

        // clear(Some(peer)) drops only that peer's entries and rewrites disk.
        assert_eq!(store.clear(Some("peer_a")), 1);
        assert!(store.list(Some("peer_a")).is_empty());
        assert_eq!(store.list(Some("peer_b")).len(), 1);
        let disk_after_partial = read_encrypted_records(&dir.join(ENC_FILENAME), &key).unwrap();
        assert_eq!(disk_after_partial.len(), 1);

        // clear(None) drops remaining entries and removes disk file.
        assert_eq!(store.clear(None), 1);
        assert!(store.list(None).is_empty());
        assert!(!dir.join(ENC_FILENAME).exists());

        // Mode transition without migrate drops in-memory entries cleanly.
        store.push("peer_c", "out", "ephemeral secret", "direct");
        store
            .set_mode(MessageStorageMode::RamOnly, false, true)
            .unwrap();
        assert!(store.list(None).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
