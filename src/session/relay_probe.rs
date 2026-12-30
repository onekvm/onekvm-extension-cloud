//! Short, credential-free STUN samples for Cloud's authorized relay candidates.
use std::{
    collections::HashSet,
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use futures_util::{future::join_all, stream, StreamExt};
use rand::{rngs::OsRng, RngCore};
use tokio::{
    net::UdpSocket,
    sync::mpsc,
    task::JoinSet,
    time::{sleep_until, timeout_at, Instant},
};

use super::{empty_envelope, Envelope};

const COOLDOWN: Duration = Duration::from_secs(5);
const RUN_WINDOW: Duration = Duration::from_secs(20);
const SAMPLES: usize = 3;
const V1_MAX_TARGETS: usize = 4;
const V1_TIMEOUT: Duration = Duration::from_millis(800);
const V1_STAGGER: Duration = Duration::from_millis(50);
const V1_SAMPLE_TIMEOUT: Duration = Duration::from_millis(600);
const V2_MAX_TARGETS: usize = 32;
const V2_CONCURRENCY: usize = 8;
const V2_TIMEOUT: Duration = Duration::from_millis(2200);
const V2_SAMPLE_TIMEOUT: Duration = Duration::from_millis(450);

// Only a consecutive batch on this socket can continue inside the cooldown.
// Keep the per-run sets until expiry so an endpoint cannot be retried in
// another batch, even under a fresh challenge nonce.
struct Run {
    id: String,
    deadline: Instant,
    sessions: HashSet<String>,
    seen: HashSet<SocketAddrV4>,
}

// The throttle survives reconnects. Dropping the socket's JoinSet cancels the
// whole group, including when the parent session is aborted on a binding change.
pub(super) struct Probes<'a> {
    next: &'a mut Instant,
    active: JoinSet<()>,
    run: Option<Run>,
}

impl<'a> Probes<'a> {
    pub(super) fn new(next: &'a mut Instant) -> Self {
        Self {
            next,
            active: JoinSet::new(),
            run: None,
        }
    }

    pub(super) async fn expire(&mut self) {
        if let Some(run) = &self.run {
            sleep_until(run.deadline.min(*self.next)).await;
            self.run = None;
        } else {
            std::future::pending().await
        }
    }

    pub(super) fn handle(&mut self, message: Envelope, tx: &mpsc::Sender<Envelope>) {
        // relay_probe_v1 is a hello capability, never a challenge flag.
        if message.relay_probe_v1
            || message.relay_probe_v3 != message.relay_probe_run.is_some()
            || message.relay_probe_v3 != message.relay_probe_batch.is_some()
        {
            return;
        }
        if let Some(targets) = targets(
            &message.session_id,
            &message.ice_servers,
            message.relay_probe_v2,
            message.relay_probe_v3,
        ) {
            self.start(message, targets, tx);
        }
    }

    fn accept(&mut self, message: &Envelope, targets: &[SocketAddrV4], now: Instant) -> bool {
        if now >= *self.next {
            if !message.relay_probe_v3 {
                self.run = None;
                return true;
            }
            if message.relay_probe_batch != Some(1)
                || message.relay_probe_run.as_ref() != Some(&message.session_id)
                || targets.len() != V2_MAX_TARGETS
            {
                return false;
            }
            self.run = Some(Run {
                id: message.session_id.clone(),
                deadline: now + RUN_WINDOW,
                sessions: HashSet::new(),
                seen: HashSet::new(),
            });
        }
        let Some(run) = &mut self.run else {
            return false;
        };
        if !message.relay_probe_v3
            || now >= run.deadline
            || message.relay_probe_run.as_ref() != Some(&run.id)
            || message.relay_probe_batch != Some(run.sessions.len() as u64 + 1)
            || run.sessions.contains(&message.session_id)
            || targets.iter().any(|addr| run.seen.contains(addr))
        {
            return false;
        }
        if targets.len() < V2_MAX_TARGETS {
            // A short batch is the end of the snapshot.
            self.run = None;
        } else {
            run.sessions.insert(message.session_id.clone());
            run.seen.extend(targets);
        }
        true
    }

    fn start(
        &mut self,
        message: Envelope,
        targets: Vec<SocketAddrV4>,
        tx: &mpsc::Sender<Envelope>,
    ) {
        self.active.try_join_next();
        let now = Instant::now();
        if !self.active.is_empty() || !self.accept(&message, &targets, now) {
            return;
        }
        *self.next = now + COOLDOWN;
        let tx = tx.clone();
        self.active.spawn(async move {
            let relay_rtt_ms = if message.relay_probe_v2 || message.relay_probe_v3 {
                measure_v2(&targets, now + V2_TIMEOUT).await
            } else {
                join_all(targets.into_iter().map(|addr| measure_v1(addr, now))).await
            };
            // Best effort only. Never wait behind or hold up console traffic.
            let _ = tx.try_send(Envelope {
                kind: "relay_rtt".into(),
                session_id: message.session_id,
                relay_probe_v2: message.relay_probe_v2,
                relay_probe_v3: message.relay_probe_v3,
                relay_probe_run: message.relay_probe_run,
                relay_probe_batch: message.relay_probe_batch,
                relay_rtt_ms,
                ..empty_envelope()
            });
        });
    }
}

fn targets(session_id: &str, servers: &[String], v2: bool, v3: bool) -> Option<Vec<SocketAddrV4>> {
    let id = session_id.strip_prefix("rtt_")?;
    if id.len() != 32
        || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || servers.is_empty()
        || servers.len() > V2_MAX_TARGETS
        || (v3 && v2)
        || (!v3 && (servers.len() < 2 || v2 != (servers.len() > V1_MAX_TARGETS)))
    {
        return None;
    }
    let mut targets = Vec::with_capacity(servers.len());
    for server in servers {
        let value = server.strip_prefix("stun:")?;
        if value.len() > "255.255.255.255:65535".len() {
            return None;
        }
        let addr: SocketAddrV4 = value.parse().ok()?;
        if addr.port() < 1024
            || !public(*addr.ip())
            || addr.to_string() != value
            || targets.contains(&addr)
        {
            return None;
        }
        targets.push(addr);
    }
    Some(targets)
}

// Keep this public-address policy in sync with the Cloud relay.
fn public(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_documentation()
        && !matches!(
            ip.octets(),
            [0, ..]
                | [100, 64..=127, ..]
                | [192, 0, 0, _]
                | [192, 88, 99, _]
                | [198, 18..=19, ..]
                | [240..=255, ..]
                | [168, 63, 129, 16]
        )
}

async fn measure_v1(addr: SocketAddrV4, start: Instant) -> u32 {
    // Each transaction has its own socket, so slow or out-of-order responses
    // cannot consume another sample's time or be read by the wrong receiver.
    let attempts = (0..SAMPLES).map(|i| async move {
        if i != 0 {
            sleep_until(start + V1_STAGGER * i as u32).await;
        }
        attempt(addr, V1_SAMPLE_TIMEOUT, start + V1_TIMEOUT).await
    });
    let mut samples: Vec<_> = join_all(attempts).await.into_iter().flatten().collect();
    median_ms(&mut samples)
}

async fn measure_v2(targets: &[SocketAddrV4], deadline: Instant) -> Vec<u32> {
    let mut samples = vec![Vec::new(); targets.len()];
    // Finish a complete pass before spending a slot on a second sample.
    // All futures belong to this group and drop their sockets on cancellation.
    'rounds: for _ in 0..SAMPLES {
        let mut round = stream::iter(targets.iter().copied().enumerate())
            .map(|(index, addr)| async move {
                (index, attempt(addr, V2_SAMPLE_TIMEOUT, deadline).await)
            })
            .buffer_unordered(V2_CONCURRENCY);
        while let Some((index, result)) = round.next().await {
            if let Some(rtt) = result {
                samples[index].push(rtt);
            }
            if Instant::now() >= deadline {
                break 'rounds;
            }
        }
    }
    samples.iter_mut().map(|s| median_ms(s)).collect()
}

async fn attempt(addr: SocketAddrV4, limit: Duration, deadline: Instant) -> Option<Duration> {
    let now = Instant::now();
    if now >= deadline {
        return None;
    }
    let end = deadline.min(now + limit);
    let rtt = timeout_at(end, sample(addr)).await.ok()??;
    (Instant::now() < end).then_some(rtt)
}

fn median_ms(samples: &mut [Duration]) -> u32 {
    let n = samples.len();
    if n == 0 {
        return 0;
    }
    samples.sort_unstable();
    let median = (samples[(n - 1) / 2] + samples[n / 2]) / 2;
    ((median + Duration::from_micros(500)).as_millis() as u32).max(1)
}

async fn sample(addr: SocketAddrV4) -> Option<Duration> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    // A connected UDP socket accepts datagrams only from this IP and port.
    socket.connect(addr).await.ok()?;
    let mut request = [0; 20];
    // RFC 8489 Binding Request, no attributes, magic cookie, fresh 96-bit ID.
    request[..8].copy_from_slice(&[0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
    OsRng.try_fill_bytes(&mut request[8..]).ok()?;
    let start = Instant::now();
    socket.send(&request).await.ok()?;
    // Bound both receive work and accepted size. An extra byte detects truncation.
    let mut response = [0; 513];
    for _ in 0..8 {
        let n = socket.recv(&mut response).await.ok()?;
        if binding_success(&response[..n], &request) {
            return Some(start.elapsed());
        }
    }
    None
}

fn binding_success(packet: &[u8], request: &[u8; 20]) -> bool {
    if packet.len() < 20
        || packet.len() % 4 != 0
        || packet[..2] != [1, 1]
        || packet[4..20] != request[4..]
        || u16::from_be_bytes([packet[2], packet[3]]) as usize != packet.len() - 20
    {
        return false;
    }
    // Check attribute framing and the required XOR-MAPPED-ADDRESS shape only.
    // Never decode, log or send the reflexive address to Cloud.
    let mut attrs = &packet[20..];
    let mut mapped = false;
    while !attrs.is_empty() {
        let len = u16::from_be_bytes([attrs[2], attrs[3]]) as usize;
        let padded = (len + 3) & !3;
        if attrs.len() < 4 + padded {
            return false;
        }
        if attrs[..2] == [0, 0x20] {
            if len != 8 || attrs[5] != 1 {
                return false;
            }
            mapped = true;
        }
        attrs = &attrs[4 + padded..];
    }
    mapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::SocketAddr;
    use tokio::time::timeout;

    const ID: &str = "rtt_0123456789abcdef0123456789abcdef";

    #[test]
    fn only_accepts_complete_canonical_probe_groups() {
        let servers: Vec<String> = [
            "stun:223.255.255.255:1024",
            "stun:223.255.255.255:65535",
            "stun:198.20.0.0:3478",
            "stun:172.32.0.0:5349",
            "stun:100.128.0.0:65534",
        ]
        .map(String::from)
        .into();
        for n in 0..=5 {
            assert_eq!(
                targets(ID, &servers[..n], false, false).is_some(),
                (2..=4).contains(&n)
            );
        }
        let message: Envelope = serde_json::from_value(json!({
            "type": "relay_probe", "session_id": ID, "ice_servers": &servers[..2]
        }))
        .unwrap();
        assert_eq!(message.kind, "relay_probe");
        let parsed = targets(
            &message.session_id,
            &message.ice_servers,
            message.relay_probe_v2,
            message.relay_probe_v3,
        )
        .unwrap();
        assert_eq!(parsed[0].port(), 1024);
        assert_eq!(parsed[1].port(), 65535);

        for id in [
            "",
            &ID[1..],
            &ID[..35],
            &ID.to_uppercase(),
            &format!("{ID}0"),
            &ID.replace('a', "A"),
            &ID.replace('0', "g"),
        ] {
            assert!(targets(id, &servers[..2], false, false).is_none(), "{id}");
        }
        for bad in [
            "stun:223.255.255.255:1024",
            "stun:223.255.255.255:0",
            "stun:223.255.255.255:1023",
            "stun:223.255.255.255:65536",
            "stun:223.255.255.255:03478",
            "stun:223.255.255.255:+3478",
            "stun:223.255.255.01:3478",
            "stun:example.test:3478",
            "stun:223.255.255.255",
            "stun:[::ffff:223.255.255.255]:3478",
            "stun://223.255.255.255:3478",
            "stun:user@223.255.255.255:3478",
            "stuns:223.255.255.255:3478",
            "turn:223.255.255.255:3478",
            "STUN:223.255.255.255:3478",
            " stun:223.255.255.255:3478",
            "stun:223.255.255.255:3478 ",
            "stun:223.255.255.255:3478?transport=udp",
        ] {
            assert!(
                targets(ID, &[servers[0].clone(), bad.into()], false, false).is_none(),
                "{bad}"
            );
        }
    }

    #[test]
    fn version_and_target_count_must_agree_for_the_whole_challenge() {
        let mut servers: Vec<_> = (0..33)
            .map(|i| format!("stun:223.255.255.255:{}", 3478 + i))
            .collect();
        for n in 0..=33 {
            for v2 in [false, true] {
                let expected = if v2 { 5..=32 } else { 2..=4 };
                assert_eq!(
                    targets(ID, &servers[..n], v2, false).is_some(),
                    expected.contains(&n),
                    "count {n}, v2 {v2}"
                );
            }
        }
        let mut probe = json!({
            "type": "relay_probe", "session_id": ID, "ice_servers": &servers[..32],
            "relay_probe_v2": true
        });
        let message: Envelope = serde_json::from_value(probe.clone()).unwrap();
        assert!(message.relay_probe_v2);
        for flag in [json!(1), json!("true"), json!(false), json!(null)] {
            probe["relay_probe_v2"] = flag;
            assert!(serde_json::from_value::<Envelope>(probe.clone()).is_err());
        }
        servers[31] = servers[0].clone();
        assert!(targets(ID, &servers[..32], true, false).is_none());
        servers[31] = "stun:127.0.0.1:3478".into();
        assert!(targets(ID, &servers[..32], true, false).is_none());
    }

    #[test]
    fn excludes_the_same_non_public_networks_as_cloud() {
        for ip in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.0",
            "100.127.255.255",
            "127.0.0.1",
            "168.63.129.16",
            "169.254.169.254",
            "172.16.0.0",
            "172.31.255.255",
            "192.0.0.9",
            "192.0.2.15",
            "192.88.99.7",
            "192.168.0.1",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.0",
            "255.255.255.255",
        ] {
            assert!(
                targets(
                    ID,
                    &["stun:100.128.0.0:3478".into(), format!("stun:{ip}:3478")],
                    false,
                    false
                )
                .is_none(),
                "{ip}"
            );
        }
        for ip in [
            "100.63.255.255",
            "100.128.0.0",
            "168.63.129.17",
            "172.32.0.0",
            "198.20.0.0",
            "223.255.255.255",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn median_uses_only_successful_samples_and_reserves_zero() {
        let ms = Duration::from_millis;
        assert_eq!(median_ms(&mut []), 0);
        assert_eq!(median_ms(&mut [Duration::ZERO]), 1);
        assert_eq!(median_ms(&mut [ms(11), ms(6)]), 9);
        assert_eq!(median_ms(&mut [ms(25), ms(240), ms(1)]), 25);
    }

    fn challenge(v2: bool) -> Envelope {
        Envelope {
            kind: "relay_probe".into(),
            session_id: ID.into(),
            relay_probe_v2: v2,
            ..empty_envelope()
        }
    }

    fn success(request: &[u8; 20]) -> Vec<u8> {
        let mut packet = vec![1, 1, 0, 12];
        packet.extend_from_slice(&request[4..]);
        packet.extend_from_slice(&[0, 0x20, 0, 8, 0, 1, 0x13, 0x45, 1, 2, 3, 4]);
        packet
    }

    #[test]
    fn rejects_malformed_or_unrelated_stun_messages() {
        let request = [42; 20];
        let valid = success(&request);
        assert!(binding_success(&valid, &request));
        for offset in [0, 1, 3, 4, 8, 19, 21, 23, 25] {
            let mut wrong = valid.clone();
            wrong[offset] ^= 1;
            assert!(!binding_success(&wrong, &request), "byte {offset}");
        }
        for n in 0..valid.len() {
            assert!(!binding_success(&valid[..n], &request));
        }
        let mut padded = valid;
        padded[3] = 20;
        padded.extend_from_slice(&[0x80, 0x22, 0, 1, b'x', 0, 0, 0]);
        assert!(binding_success(&padded, &request));
        padded[35] = 5;
        assert!(!binding_success(&padded, &request));
    }

    async fn listener() -> UdpSocket {
        UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap()
    }

    fn address(socket: &UdpSocket) -> SocketAddrV4 {
        let SocketAddr::V4(addr) = socket.local_addr().unwrap() else {
            unreachable!()
        };
        addr
    }

    async fn request(socket: &UdpSocket) -> (SocketAddr, [u8; 20]) {
        let mut buf = [0; 21];
        let (n, peer) = socket.recv_from(&mut buf).await.unwrap();
        assert_eq!(n, 20);
        assert_eq!(buf[..8], [0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42]);
        (peer, buf[..20].try_into().unwrap())
    }

    #[tokio::test]
    async fn v1_overlaps_three_independent_slow_transactions() {
        let socket = listener().await;
        let answer = async {
            let mut pending = Vec::new();
            let mut ids = HashSet::new();
            for _ in 0..3 {
                let (peer, packet) = request(&socket).await;
                assert!(ids.insert(packet[8..].to_vec()));
                pending.push((Instant::now() + Duration::from_millis(300), peer, packet));
            }
            // All three requests must start before the first reply.
            for (due, peer, packet) in pending {
                sleep_until(due).await;
                socket.send_to(&success(&packet), peer).await.unwrap();
            }
        };
        let (ms, ()) = timeout(Duration::from_secs(1), async {
            tokio::join!(measure_v1(address(&socket), Instant::now()), answer)
        })
        .await
        .unwrap();
        assert!((300..=600).contains(&ms), "{ms}");
    }

    #[tokio::test]
    async fn v2_covers_every_target_before_retrying_and_preserves_positions() {
        for count in [5, 32] {
            let sockets = join_all((0..count).map(|_| listener())).await;
            let (tx, mut rx) = mpsc::channel(1);
            let mut next = Instant::now();
            let mut probes = Probes::new(&mut next);
            probes.start(challenge(true), sockets.iter().map(address).collect(), &tx);
            let mut ids = HashSet::new();
            let answer = async {
                for _ in 0..3 {
                    for (i, batch) in sockets.chunks(8).enumerate() {
                        let pending = join_all(batch.iter().map(request)).await;
                        if i == 0 && count > 8 {
                            assert!(timeout(Duration::from_millis(20), request(&sockets[8]))
                                .await
                                .is_err());
                        }
                        if i == 3 {
                            assert!(timeout(Duration::from_millis(20), request(&sockets[0]))
                                .await
                                .is_err());
                        }
                        for (socket, (peer, packet)) in batch.iter().zip(pending).rev() {
                            assert!(ids.insert(packet[8..].to_vec()));
                            if count == 5 && address(socket) == address(&sockets[1]) {
                                continue; // Always missing. The other four still get all three samples.
                            }
                            socket.send_to(&success(&packet), peer).await.unwrap();
                        }
                    }
                }
            };
            let (reply, ()) = timeout(Duration::from_secs(3), async {
                tokio::join!(rx.recv(), answer)
            })
            .await
            .unwrap();
            assert_eq!(ids.len(), 3 * count);
            let reply = reply.unwrap();
            let rtt = &reply.relay_rtt_ms;
            assert_eq!(rtt.len(), count);
            for (i, &ms) in rtt.iter().enumerate() {
                assert_eq!(ms == 0, count == 5 && i == 1);
            }
            assert_eq!(
                serde_json::to_value(&reply).unwrap(),
                json!({
                    "type": "relay_rtt", "session_id": ID, "relay_probe_v2": true, "relay_rtt_ms": rtt
                })
            );
        }
    }

    fn batch(n: u64) -> Envelope {
        Envelope {
            relay_probe_v3: true,
            relay_probe_run: Some(ID.into()),
            relay_probe_batch: Some(n),
            session_id: if n == 1 {
                ID.into()
            } else {
                format!("rtt_{n:032x}")
            },
            ..challenge(false)
        }
    }

    #[tokio::test]
    async fn v3_needs_a_fresh_ordered_challenge_and_distinct_endpoints() {
        let mut servers: Vec<String> = (0..33)
            .map(|i| format!("stun:223.255.255.255:{}", 3478 + i))
            .collect();
        for n in 0..=33 {
            assert_eq!(
                targets(ID, &servers[..n], false, true).is_some(),
                (1..=32).contains(&n)
            );
            assert!(targets(ID, &servers[..n], true, true).is_none());
        }
        let mut wire = serde_json::to_value(batch(1)).unwrap();
        wire["ice_servers"] = json!(servers[..32]);
        for key in ["relay_probe_batch", "relay_probe_run", "relay_probe_v3"] {
            let mut invalid = wire.clone();
            invalid[key] = json!(null);
            assert!(serde_json::from_value::<Envelope>(invalid.clone()).is_err());
            invalid.as_object_mut().unwrap().remove(key);
            let mut next = Instant::now();
            let mut probes = Probes::new(&mut next);
            probes.handle(
                serde_json::from_value(invalid).unwrap(),
                &mpsc::channel(1).0,
            );
            assert!(probes.active.is_empty() && probes.run.is_none());
        }
        let first = targets(ID, &servers[..32], false, true).unwrap();
        let tail = targets(ID, &servers[32..], false, true).unwrap();
        servers[31] = servers[0].clone();
        assert!(targets(ID, &servers[..32], false, true).is_none());
        servers[31] = "stun:127.0.0.1:3478".into();
        assert!(targets(ID, &servers[..32], false, true).is_none());
        let now = Instant::now();
        let mut next = now;
        let mut probes = Probes::new(&mut next);
        assert!(!probes.accept(&batch(1), &tail, now));
        assert!(!probes.accept(&batch(2), &first, now));
        assert!(probes.accept(&serde_json::from_value(wire).unwrap(), &first, now));
        *probes.next = now + COOLDOWN;
        let wrong_run = Envelope {
            relay_probe_run: Some(format!("rtt_{:032x}", 42)),
            ..batch(2)
        };
        let reused = Envelope {
            session_id: ID.into(),
            ..batch(2)
        };
        for invalid in [challenge(true), batch(1), batch(3), wrong_run, reused] {
            assert!(!probes.accept(&invalid, &tail, now));
        }
        assert!(!probes.accept(&batch(2), &first[1..], now));
        assert!(!probes.accept(&batch(2), &tail, now + COOLDOWN));
        *probes.next = now + RUN_WINDOW + COOLDOWN;
        assert!(!probes.accept(&batch(2), &tail, now + RUN_WINDOW));
        *probes.next = now;
        probes.expire().await;
        assert!(probes.run.is_none());
    }

    #[tokio::test]
    async fn v3_measures_65_loopback_targets_including_the_singleton_inside_one_cooldown() {
        let sockets = join_all((0..65).map(|_| listener())).await;
        let (tx, mut rx) = mpsc::channel(1);
        let mut next = Instant::now();
        let mut probes = Probes::new(&mut next);
        for (i, sockets) in sockets.chunks(32).enumerate() {
            let n = (i + 1) as u64;
            probes.start(batch(n), sockets.iter().map(address).collect(), &tx);
            let answer = join_all(sockets.iter().map(|socket| async move {
                for _ in 0..3 {
                    let (peer, packet) = request(socket).await;
                    socket.send_to(&success(&packet), peer).await.unwrap();
                }
            }));
            let (reply, _) = timeout(Duration::from_secs(2), async {
                tokio::join!(rx.recv(), answer)
            })
            .await
            .unwrap();
            let reply = reply.unwrap();
            assert_eq!(reply.relay_rtt_ms.len(), sockets.len());
            assert!(reply.relay_rtt_ms.iter().all(|&ms| ms > 0));
            assert_eq!(
                serde_json::to_value(&reply).unwrap(),
                json!({
                    "type": "relay_rtt", "session_id": batch(n).session_id, "relay_probe_v3": true,
                    "relay_probe_run": ID, "relay_probe_batch": n, "relay_rtt_ms": reply.relay_rtt_ms
                })
            );
        }
        assert!(probes.run.is_none());
        probes.start(batch(4), vec![address(&sockets[0])], &tx);
        assert!(probes.active.is_empty());
        drop(probes);
        let mut reconnected = Probes::new(&mut next);
        reconnected.start(batch(1), sockets[..32].iter().map(address).collect(), &tx);
        assert!(reconnected.active.is_empty());
    }

    #[tokio::test]
    async fn v2_deadline_retains_completed_samples_and_stops_the_queue() {
        let sockets = join_all((0..32).map(|_| listener())).await;
        let targets: Vec<_> = sockets.iter().map(address).collect();
        let start = Instant::now();
        let answer = async {
            let (peer, packet) = request(&sockets[0]).await;
            sockets[0].send_to(&success(&packet), peer).await.unwrap();
            request(&sockets[8]).await
        };
        let (rtt, _) = timeout(Duration::from_secs(1), async {
            tokio::join!(
                measure_v2(&targets, start + Duration::from_millis(150)),
                answer
            )
        })
        .await
        .unwrap();
        assert!(rtt[0] > 0);
        assert_eq!(rtt[1..], [0; 31]);
        assert!(timeout(Duration::from_millis(20), request(&sockets[9]))
            .await
            .is_err());
    }

    #[tokio::test]
    async fn parallel_loopback_reports_only_ordered_samples_from_matching_peers() {
        let (silent, good, wrong, partial) = (
            listener().await,
            listener().await,
            listener().await,
            listener().await,
        );
        let group = [&silent, &good, &wrong, &partial].map(address).to_vec();
        let (tx, mut rx) = mpsc::channel(1);
        let mut next = Instant::now();
        let mut probes = Probes::new(&mut next);
        probes.start(challenge(false), group, &tx);

        async fn answer(socket: &UdpSocket, skip: usize) {
            let mut ids = HashSet::new();
            for i in 0..3 {
                let (peer, packet) = request(socket).await;
                assert!(ids.insert(packet[8..].to_vec()));
                if i >= skip {
                    socket.send_to(&success(&packet), peer).await.unwrap();
                }
            }
        }
        let mismatches = async {
            let other = listener().await;
            for _ in 0..3 {
                let (peer, packet) = request(&wrong).await;
                let mut data = success(&packet);
                other.send_to(&data, peer).await.unwrap();
                data[8] ^= 1;
                wrong.send_to(&data, peer).await.unwrap();
            }
        };
        let (reply, ..) = timeout(Duration::from_millis(1400), async {
            tokio::join!(
                rx.recv(),
                answer(&silent, 3),
                answer(&good, 0),
                mismatches,
                answer(&partial, 2)
            )
        })
        .await
        .unwrap();
        let reply = reply.unwrap();
        let rtt = &reply.relay_rtt_ms;
        assert_eq!(rtt.len(), 4);
        assert!(rtt[0] == 0 && rtt[1] > 0 && rtt[2] == 0 && rtt[3] > 0);
        assert_eq!(
            serde_json::to_value(&reply).unwrap(),
            json!({
                "type": "relay_rtt", "session_id": ID, "relay_rtt_ms": rtt,
            })
        );
    }

    #[tokio::test]
    async fn disconnect_cancels_probes_and_reconnecting_keeps_the_cooldown() {
        for count in [2, 32] {
            let sockets = join_all((0..count).map(|_| listener())).await;
            let group: Vec<_> = sockets.iter().map(address).collect();
            let (tx, mut rx) = mpsc::channel(1);
            let before = Instant::now();
            let mut next = before;
            let mut probes = Probes::new(&mut next);
            probes.handle(
                Envelope {
                    kind: "relay_probe".into(),
                    session_id: ID.into(),
                    relay_probe_v2: count > 4,
                    ice_servers: group.iter().map(|addr| format!("stun:{addr}")).collect(),
                    ..empty_envelope()
                },
                &tx,
            );
            assert!(probes.active.is_empty());
            probes.start(challenge(count > 4), group.clone(), &tx);
            timeout(Duration::from_secs(1), request(&sockets[0]))
                .await
                .unwrap();
            probes.start(challenge(count > 4), group.clone(), &tx);
            assert_eq!(probes.active.len(), 1);
            drop(probes);
            assert!(next >= before + Duration::from_secs(5));
            let mut reconnected = Probes::new(&mut next);
            reconnected.start(challenge(false), group[..2].to_vec(), &tx);
            assert!(reconnected.active.is_empty());
            drop(tx);
            assert!(timeout(Duration::from_millis(500), rx.recv())
                .await
                .unwrap()
                .is_none());
            let pending = if count > 4 { &sockets[8] } else { &sockets[0] };
            assert!(timeout(Duration::from_millis(500), request(pending))
                .await
                .is_err());
        }
    }
}
