use mesh_ipc::NearbyPeer;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 83);
const MULTICAST_PORT: u16 = 44339;
const MAX_BEACON_BYTES: usize = 512;
const PEER_TTL: Duration = Duration::from_secs(15);
const BEACON_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LanBeacon {
    v: u8,
    peer_id: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    listen_addr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cert_fingerprint: Option<String>,
}

struct NearbyEntry {
    name: String,
    addr: String,
    listen_addr: Option<String>,
    cert_fingerprint: Option<String>,
    last_seen: Instant,
}

pub struct LanDiscovery {
    enabled: Arc<AtomicBool>,
    worker_started: AtomicBool,
    nearby: Arc<Mutex<BTreeMap<String, NearbyEntry>>>,
}

impl LanDiscovery {
    pub fn new() -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            worker_started: AtomicBool::new(false),
            nearby: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub fn set_enabled(
        &self,
        enabled: bool,
        local_peer_id: Option<String>,
        device_name: String,
        listen_addr: Option<String>,
        cert_fingerprint: Option<String>,
    ) {
        self.enabled.store(enabled, Ordering::SeqCst);
        if !enabled {
            if let Ok(mut map) = self.nearby.lock() {
                map.clear();
            }
            return;
        }
        if !self.worker_started.swap(true, Ordering::SeqCst) {
            let flag = Arc::clone(&self.enabled);
            let map = Arc::clone(&self.nearby);
            thread::spawn(move || {
                run_worker(
                    flag,
                    map,
                    local_peer_id,
                    device_name,
                    listen_addr,
                    cert_fingerprint,
                )
            });
        }
    }

    pub fn list_nearby(&self) -> Vec<NearbyPeer> {
        if !self.enabled.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let now = Instant::now();
        let Ok(mut map) = self.nearby.lock() else {
            return Vec::new();
        };
        map.retain(|_, entry| now.duration_since(entry.last_seen) <= PEER_TTL);
        map.iter()
            .map(|(peer_id, entry)| NearbyPeer {
                peer_id: peer_id.clone(),
                name: entry.name.clone(),
                addr: entry.addr.clone(),
                listen_addr: entry.listen_addr.clone(),
                cert_fingerprint: entry.cert_fingerprint.clone(),
                last_seen_secs: now.duration_since(entry.last_seen).as_secs(),
            })
            .collect()
    }
}

fn is_valid_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn run_worker(
    enabled: Arc<AtomicBool>,
    nearby: Arc<Mutex<BTreeMap<String, NearbyEntry>>>,
    local_peer_id: Option<String>,
    device_name: String,
    listen_addr: Option<String>,
    cert_fingerprint: Option<String>,
) {
    let bind_addr = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MULTICAST_PORT);
    let socket = match UdpSocket::bind(bind_addr) {
        Ok(s) => s,
        Err(_) => {
            // Fallback ephemeral port so outbound/local errors never crash daemon.
            match UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)) {
                Ok(s) => s,
                Err(_) => return,
            }
        }
    };
    let _ = socket.join_multicast_v4(&MULTICAST_ADDR, &Ipv4Addr::UNSPECIFIED);
    let _ = socket.set_multicast_loop_v4(false);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(500)));

    let dest = SocketAddrV4::new(MULTICAST_ADDR, MULTICAST_PORT);
    let mut last_send = Instant::now() - BEACON_INTERVAL;
    let mut buf = [0u8; MAX_BEACON_BYTES];

    loop {
        if enabled.load(Ordering::SeqCst) {
            if last_send.elapsed() >= BEACON_INTERVAL {
                if let Some(peer_id) = local_peer_id.as_deref()
                    && is_valid_hex64(peer_id)
                {
                    let beacon = LanBeacon {
                        v: 1,
                        peer_id: peer_id.to_owned(),
                        name: device_name.clone(),
                        listen_addr: listen_addr.clone(),
                        cert_fingerprint: cert_fingerprint.clone(),
                    };
                    if let Ok(bytes) = serde_json::to_vec(&beacon)
                        && bytes.len() <= MAX_BEACON_BYTES
                    {
                        let _ = socket.send_to(&bytes, dest);
                    }
                }
                last_send = Instant::now();
            }

            if let Ok((len, src)) = socket.recv_from(&mut buf)
                && len <= MAX_BEACON_BYTES
                && let Ok(beacon) = serde_json::from_slice::<LanBeacon>(&buf[..len])
                && beacon.v == 1
                && is_valid_hex64(&beacon.peer_id)
                && local_peer_id.as_deref() != Some(beacon.peer_id.as_str())
            {
                let safe_name: String = beacon
                    .name
                    .trim()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(48)
                    .collect();
                let name = if safe_name.is_empty() {
                    "Mesh Device".to_owned()
                } else {
                    safe_name
                };
                let safe_listen_addr = beacon
                    .listen_addr
                    .filter(|s| s.parse::<std::net::SocketAddr>().is_ok());
                let safe_fingerprint = beacon
                    .cert_fingerprint
                    .filter(|s| is_valid_hex64(s));
                if let Ok(mut map) = nearby.lock() {
                    map.insert(
                        beacon.peer_id,
                        NearbyEntry {
                            name,
                            addr: src.ip().to_string(),
                            listen_addr: safe_listen_addr,
                            cert_fingerprint: safe_fingerprint,
                            last_seen: Instant::now(),
                        },
                    );
                }
            }
        } else {
            thread::sleep(Duration::from_millis(350));
        }
    }
}
