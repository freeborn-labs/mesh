use mesh_ipc::NearbyPeer;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use weave_transport::pem::is_private_or_local;

const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 83);
const MULTICAST_PORT: u16 = 44339;
const MAX_BEACON_BYTES: usize = 512;
const MAX_NEARBY_PEERS: usize = 64;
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

fn record_nearby_beacon(
    map: &mut BTreeMap<String, NearbyEntry>,
    beacon: LanBeacon,
    src_ip: IpAddr,
    local_peer_id: Option<&str>,
    now: Instant,
) -> bool {
    if beacon.v != 1
        || !is_valid_hex64(&beacon.peer_id)
        || local_peer_id == Some(beacon.peer_id.as_str())
        || !is_private_or_local(src_ip)
    {
        return false;
    }
    let safe_listen_addr = match beacon.listen_addr {
        Some(s) => {
            let Ok(addr) = s.parse::<SocketAddr>() else {
                return false;
            };
            if !is_private_or_local(addr.ip()) || !(addr.port() == 443 || addr.port() >= 1024) {
                return false;
            }
            Some(addr.to_string())
        }
        None => None,
    };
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
    let safe_fingerprint = beacon.cert_fingerprint.filter(|s| is_valid_hex64(s));
    map.retain(|_, entry| now.duration_since(entry.last_seen) <= PEER_TTL);
    if !map.contains_key(&beacon.peer_id) && map.len() >= MAX_NEARBY_PEERS {
        return false;
    }
    map.insert(
        beacon.peer_id,
        NearbyEntry {
            name,
            addr: src_ip.to_string(),
            listen_addr: safe_listen_addr,
            cert_fingerprint: safe_fingerprint,
            last_seen: now,
        },
    );
    true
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
                && let Ok(mut map) = nearby.lock()
            {
                let _ = record_nearby_beacon(
                    &mut map,
                    beacon,
                    src.ip(),
                    local_peer_id.as_deref(),
                    Instant::now(),
                );
            }
        } else {
            thread::sleep(Duration::from_millis(350));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer_id(idx: u8) -> String {
        format!("{idx:064x}")
    }

    fn sample_beacon(idx: u8, listen_addr: Option<&str>) -> LanBeacon {
        LanBeacon {
            v: 1,
            peer_id: peer_id(idx),
            name: format!("peer-{idx}"),
            listen_addr: listen_addr.map(str::to_owned),
            cert_fingerprint: None,
        }
    }

    #[test]
    fn nearby_table_enforces_cap_and_prunes_expired_entries() {
        let mut map = BTreeMap::new();
        let t0 = Instant::now();
        let private_ip: IpAddr = "192.168.1.10".parse().unwrap();

        for i in 0..MAX_NEARBY_PEERS {
            assert!(record_nearby_beacon(
                &mut map,
                sample_beacon(i as u8, Some("192.168.1.10:4433")),
                private_ip,
                None,
                t0,
            ));
        }
        assert_eq!(map.len(), MAX_NEARBY_PEERS);

        // New peer rejected while table is full and entries are fresh.
        assert!(!record_nearby_beacon(
            &mut map,
            sample_beacon(200, Some("192.168.1.10:4433")),
            private_ip,
            None,
            t0 + Duration::from_secs(1),
        ));
        assert_eq!(map.len(), MAX_NEARBY_PEERS);

        // Existing peer can still refresh while table is full.
        assert!(record_nearby_beacon(
            &mut map,
            sample_beacon(0, Some("192.168.1.10:4433")),
            private_ip,
            None,
            t0 + Duration::from_secs(5),
        ));
        assert_eq!(map.len(), MAX_NEARBY_PEERS);

        // After TTL elapses for peers 1..64, a new peer prunes stale entries and succeeds.
        let t_later = t0 + PEER_TTL + Duration::from_secs(1);
        assert!(record_nearby_beacon(
            &mut map,
            sample_beacon(201, Some("192.168.1.10:4433")),
            private_ip,
            None,
            t_later,
        ));
        assert_eq!(map.len(), 2);
        assert!(map.contains_key(&peer_id(0)));
        assert!(map.contains_key(&peer_id(201)));
    }

    #[test]
    fn nearby_rejects_public_src_and_invalid_listen_addr() {
        let mut map = BTreeMap::new();
        let now = Instant::now();
        let private_ip: IpAddr = "10.0.0.5".parse().unwrap();
        let public_ip: IpAddr = "8.8.8.8".parse().unwrap();

        assert!(!record_nearby_beacon(
            &mut map,
            sample_beacon(1, None),
            public_ip,
            None,
            now,
        ));
        assert!(!record_nearby_beacon(
            &mut map,
            sample_beacon(2, Some("not-a-socket-addr")),
            private_ip,
            None,
            now,
        ));
        assert!(!record_nearby_beacon(
            &mut map,
            sample_beacon(3, Some("8.8.8.8:4433")),
            private_ip,
            None,
            now,
        ));
        assert!(!record_nearby_beacon(
            &mut map,
            sample_beacon(4, Some("10.0.0.5:80")),
            private_ip,
            None,
            now,
        ));
        assert!(map.is_empty());
    }
}
