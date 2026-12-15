//! UDP backend for [`Transport`] over `std::net::UdpSocket`, with no async runtime.
//!
//! The socket is non-blocking and is drained once per [`Transport::poll`]. Every datagram starts with a
//! class byte: `DATA` carries one layer frame from the layer above, the other classes are connection
//! control (`HELLO`, `ACCEPT`, `BYE`) and clock probes (`PING`, `PONG`) that give the round-trip time.
//!
//! ASSUMPTION (updated by F10-01, ADR 0018): the handshake is cookie-based return-routability
//! (`HELLO1 -> CHALLENGE -> HELLO2 -> ACCEPT`), optionally upgraded with a shared-secret MAC
//! when the transport was built with `*_with_secret`. Legacy empty HELLOs are dropped. This
//! stops spoofed-source slot squatting and HELLO floods (token buckets below); it is not
//! encryption — a spoofed `BYE`/`DATA` from a known address is still honoured (ADR 0008).

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{Ipv6Addr, SocketAddr, UdpSocket};
use std::time::Duration;

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::frame::MAX_PACKET_BYTES;
use crate::transport::{Channel, ClientId, DisconnectReason, NetEvent, SERVER_PEER, Transport};

type HmacSha256 = Hmac<Sha256>;

const CLASS_DATA: u8 = 0x10;
const CLASS_HELLO: u8 = 0x20;
const CLASS_ACCEPT: u8 = 0x21;
const CLASS_BYE: u8 = 0x22;
const CLASS_PING: u8 = 0x23;
const CLASS_PONG: u8 = 0x24;
const CLASS_CHALLENGE: u8 = 0x25;

/// Handshake version byte (HELLO1/HELLO2 bodies start with it).
const HELLO_VERSION: u8 = 2;
/// Stateless cookie length (truncated HMAC-SHA256).
const COOKIE_LEN: usize = 16;
/// Shared-secret MAC length (truncated HMAC-SHA256).
const MAC_LEN: usize = 16;
/// Cookie lifetime window in seconds; the previous window is also accepted.
const COOKIE_EPOCH_SECS: u64 = 300;
/// Transport-level peer cap, mirroring `NetServer::MAX_PLAYERS`; beyond it a valid HELLO2
/// gets `BYE{Full}` without allocating a peer.
const MAX_TRANSPORT_PEERS: usize = 16;
/// Datagrams processed per poll; the rest stays in the socket buffer for the next poll.
const DATAGRAMS_PER_POLL: usize = 1024;
/// Per-address HELLO token bucket: burst and refill per second.
const HELLO_BUCKET_BURST: f64 = 8.0;
const HELLO_BUCKET_RATE: f64 = 4.0;
/// Global challenge budget: burst and refill per second.
const CHALLENGE_BUCKET_BURST: f64 = 256.0;
const CHALLENGE_BUCKET_RATE: f64 = 256.0;

/// Counters of dropped or limited unauthenticated traffic (diagnostics and tests).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransportStats {
    /// HELLO2 with a bad cookie/MAC, malformed HELLO bodies, bad challenges/accepts.
    pub dropped_unauth: u64,
    /// HELLO1 dropped by the per-address or global token buckets.
    pub hello_limited: u64,
    /// Oversized datagrams dropped before inboxing.
    pub oversized: u64,
    /// Challenges sent.
    pub challenges_sent: u64,
}

#[derive(Clone, Copy)]
struct TokenBucket {
    tokens: f64,
    last: Duration,
}

impl TokenBucket {
    fn new(now: Duration, burst: f64) -> Self {
        Self {
            tokens: burst,
            last: now,
        }
    }

    fn allow(&mut self, now: Duration, rate: f64, burst: f64) -> bool {
        let elapsed = now.saturating_sub(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * rate).min(burst);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Larger than any datagram the layer produces (frames are at most 1200 bytes plus the class byte).
const RECV_BUFFER_BYTES: usize = 2048;
/// How often a client repeats `HELLO` until the server accepts it.
const HELLO_INTERVAL: Duration = Duration::from_millis(250);
/// How often each connected peer is pinged for the round-trip time.
const PING_INTERVAL: Duration = Duration::from_millis(500);
/// Datagrams beyond this backlog are dropped, oldest first.
const INBOX_CAPACITY: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Server,
    Client,
}

struct RemotePeer {
    addr: SocketAddr,
    /// True once the peer accepted the connection (server side: once `HELLO` was seen).
    connected: bool,
    /// Client side only: keep sending `HELLO` until accepted or refused.
    wants_connection: bool,
    inbox: VecDeque<Vec<u8>>,
    /// Last measured round-trip time.
    rtt: Option<Duration>,
    /// Client handshake nonce (sent in HELLO1/HELLO2).
    hello_nonce: u64,
    /// Server-issued cookie from CHALLENGE (client side only).
    hello_cookie: Option<[u8; COOKIE_LEN]>,
}

impl RemotePeer {
    fn new(addr: SocketAddr, connected: bool, wants_connection: bool) -> Self {
        Self {
            addr,
            connected,
            wants_connection,
            inbox: VecDeque::new(),
            rtt: None,
            hello_nonce: random_u64(),
            hello_cookie: None,
        }
    }
}

fn random_u64() -> u64 {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_ok() {
        u64::from_le_bytes(bytes)
    } else {
        // Entropy unavailable (should not happen on supported platforms): a fixed mixer
        // value still keeps nonces distinct per process start only weakly — documented.
        0x9E37_79B9_7F4A_7C15
    }
}

fn server_cookie_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    if getrandom::fill(&mut key).is_ok() {
        return key;
    }
    // Fallback only when OS entropy is unavailable: hash pid + a random u64 draw attempt.
    use sha2::Digest;
    let mut hasher = Sha256::new();
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(random_u64().to_le_bytes());
    key.copy_from_slice(&hasher.finalize());
    key
}

fn hmac16(key: &[u8], parts: &[&[u8]]) -> [u8; 16] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts any key length");
    for part in parts {
        mac.update(part);
    }
    let digest = mac.finalize().into_bytes();
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest[..16]);
    out
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Derives a 32-byte handshake secret from a password string (SHA-256). Both peers must
/// derive the same secret; the password itself never goes on the wire.
pub fn secret_from_password(password: &str) -> [u8; 32] {
    use sha2::Digest;
    let digest = Sha256::digest(password.as_bytes());
    let mut secret = [0u8; 32];
    secret.copy_from_slice(&digest);
    secret
}

/// [`Transport`] over one UDP socket. Use [`UdpTransport::server`] on the host and
/// [`UdpTransport::client`] on the other end.
pub struct UdpTransport {
    socket: UdpSocket,
    role: Role,
    now: Duration,
    next_hello: Duration,
    next_ping: Duration,
    next_id: u32,
    peers: BTreeMap<ClientId, RemotePeer>,
    by_addr: BTreeMap<SocketAddr, ClientId>,
    events: Vec<NetEvent>,
    /// Server cookie key (random per transport instance).
    cookie_key: [u8; 32],
    /// Optional shared secret upgrading the cookie handshake to challenge-response MACs.
    secret: Option<[u8; 32]>,
    hello_buckets: BTreeMap<SocketAddr, TokenBucket>,
    challenge_bucket: TokenBucket,
    stats: TransportStats,
    /// Reused staging for outgoing datagrams (NET-03): header+payload are
    /// assembled here instead of a fresh `Vec` per send.
    send_scratch: Vec<u8>,
    /// Last HELLO-bucket sweep (NET-04): sweeping runs at most once a second
    /// instead of on every poll.
    last_bucket_sweep: Duration,
}

impl UdpTransport {
    /// A server socket bound to `bind`. Use port 0 to let the OS pick one (see [`Self::local_addr`]).
    /// Cookie-only handshake (return-routability, no shared secret).
    pub fn server(bind: SocketAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind)?;
        Self::with_socket(socket, Role::Server, None)
    }

    /// A server socket requiring the shared-secret MAC upgrade (both peers must agree).
    pub fn server_with_secret(bind: SocketAddr, secret: [u8; 32]) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind)?;
        Self::with_socket(socket, Role::Server, Some(secret))
    }

    /// A client socket on an ephemeral local port that connects to `server`.
    pub fn client(server: SocketAddr) -> io::Result<Self> {
        Self::client_inner(server, None)
    }

    /// A client socket that answers challenges with the shared-secret MAC.
    pub fn client_with_secret(server: SocketAddr, secret: [u8; 32]) -> io::Result<Self> {
        Self::client_inner(server, Some(secret))
    }

    fn client_inner(server: SocketAddr, secret: Option<[u8; 32]>) -> io::Result<Self> {
        let local = if server.is_ipv4() {
            SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))
        };
        let socket = UdpSocket::bind(local)?;
        let mut transport = Self::with_socket(socket, Role::Client, secret)?;
        transport
            .peers
            .insert(SERVER_PEER, RemotePeer::new(server, false, true));
        transport.by_addr.insert(server, SERVER_PEER);
        Ok(transport)
    }

    /// Counters of dropped/limited unauthenticated traffic.
    pub fn transport_stats(&self) -> TransportStats {
        self.stats
    }

    /// The local address of the socket.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    fn with_socket(socket: UdpSocket, role: Role, secret: Option<[u8; 32]>) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            role,
            now: Duration::ZERO,
            next_hello: Duration::ZERO,
            next_ping: Duration::ZERO,
            next_id: 1,
            peers: BTreeMap::new(),
            by_addr: BTreeMap::new(),
            events: Vec::new(),
            cookie_key: server_cookie_key(),
            secret,
            hello_buckets: BTreeMap::new(),
            challenge_bucket: TokenBucket::new(Duration::ZERO, CHALLENGE_BUCKET_BURST),
            stats: TransportStats::default(),
            send_scratch: Vec::with_capacity(MAX_PACKET_BYTES),
            last_bucket_sweep: Duration::ZERO,
        })
    }

    fn is_server(&self) -> bool {
        self.role == Role::Server
    }

    fn peer_id(&self, from: SocketAddr) -> Option<ClientId> {
        self.by_addr.get(&from).copied()
    }

    fn connected_addr(&self, client: ClientId) -> Option<SocketAddr> {
        self.peers
            .get(&client)
            .filter(|peer| peer.connected)
            .map(|peer| peer.addr)
    }

    fn receive_all(&mut self) {
        let mut buffer = [0u8; RECV_BUFFER_BYTES];
        // Budget per poll: an unbounded drain lets a flood starve every other poll duty;
        // the remainder stays in the socket buffer (the OS sheds beyond its own queue).
        for _ in 0..DATAGRAMS_PER_POLL {
            match self.socket.recv_from(&mut buffer) {
                Ok((len, from)) => self.handle(from, &buffer[..len]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                // Windows reports an earlier ICMP port-unreachable as ConnectionReset on the next receive.
                Err(error) if error.kind() == ErrorKind::ConnectionReset => continue,
                Err(error) => {
                    log::warn!("udp receive failed: {error}");
                    break;
                }
            }
        }
    }

    fn handle(&mut self, from: SocketAddr, datagram: &[u8]) {
        if datagram.len() >= RECV_BUFFER_BYTES {
            // A datagram filling the whole receive buffer was truncated by the socket;
            // legitimate datagrams are at most MAX_PACKET_BYTES + 1.
            self.stats.oversized += 1;
            return;
        }
        let Some((&class, body)) = datagram.split_first() else {
            return;
        };
        match class {
            CLASS_HELLO if self.is_server() => self.on_hello(from, body),
            CLASS_CHALLENGE if !self.is_server() => self.on_challenge(from, body),
            CLASS_ACCEPT if !self.is_server() => self.on_accept(from, body),
            CLASS_BYE => self.on_bye(from, body),
            CLASS_DATA => self.on_data(from, body),
            CLASS_PING => self.on_ping(from, body),
            CLASS_PONG => self.on_pong(from, body),
            _ => {}
        }
    }

    fn epoch(&self) -> u64 {
        self.now.as_secs() / COOKIE_EPOCH_SECS
    }

    fn cookie(&self, from: SocketAddr, nonce: u64, epoch: u64) -> [u8; COOKIE_LEN] {
        // Stateless return-routability proof: HMAC over (source addr, nonce, epoch window).
        // A spoofed source cannot receive the challenge, so it can never answer it.
        hmac16(
            &self.cookie_key,
            &[
                from.to_string().as_bytes(),
                &nonce.to_le_bytes(),
                &epoch.to_le_bytes(),
            ],
        )
    }

    fn cookie_valid(&self, from: SocketAddr, nonce: u64, cookie: &[u8]) -> bool {
        let epoch = self.epoch();
        [epoch, epoch.saturating_sub(1)]
            .iter()
            .any(|&window| ct_eq(cookie, &self.cookie(from, nonce, window)))
    }

    fn mac_for(&self, cookie: &[u8], nonce: u64) -> [u8; MAC_LEN] {
        let secret = self.secret.expect("mac_for requires a configured secret");
        hmac16(&secret, &[cookie, &nonce.to_le_bytes()])
    }

    fn hello_bucket_allow(&mut self, from: SocketAddr) -> bool {
        let now = self.now;
        self.hello_buckets
            .entry(from)
            .or_insert_with(|| TokenBucket::new(now, HELLO_BUCKET_BURST))
            .allow(now, HELLO_BUCKET_RATE, HELLO_BUCKET_BURST)
    }

    fn on_hello(&mut self, from: SocketAddr, body: &[u8]) {
        // HELLO1: [version][nonce] -> CHALLENGE[cookie]
        if body.len() == 9 && body[0] == HELLO_VERSION {
            if !self.hello_bucket_allow(from)
                || !self.challenge_bucket.allow(
                    self.now,
                    CHALLENGE_BUCKET_RATE,
                    CHALLENGE_BUCKET_BURST,
                )
            {
                self.stats.hello_limited += 1;
                return;
            }
            let nonce = u64::from_le_bytes(body[1..9].try_into().expect("9-byte body"));
            let cookie = self.cookie(from, nonce, self.epoch());
            self.stats.challenges_sent += 1;
            self.send_control(from, CLASS_CHALLENGE, &cookie);
            return;
        }
        // HELLO2: [version][nonce][cookie][mac?]
        let expected_len = 9 + COOKIE_LEN + if self.secret.is_some() { MAC_LEN } else { 0 };
        if body.len() == expected_len && body[0] == HELLO_VERSION {
            let nonce = u64::from_le_bytes(body[1..9].try_into().expect("nonce"));
            let cookie = &body[9..9 + COOKIE_LEN];
            if !self.cookie_valid(from, nonce, cookie) {
                self.stats.dropped_unauth += 1;
                return;
            }
            if let Some(secret) = &self.secret {
                let mac = &body[9 + COOKIE_LEN..];
                let expected = {
                    let mut h = HmacSha256::new_from_slice(secret).expect("HMAC key");
                    h.update(cookie);
                    h.update(&nonce.to_le_bytes());
                    h.finalize().into_bytes()
                };
                if !ct_eq(mac, &expected[..MAC_LEN]) {
                    self.stats.dropped_unauth += 1;
                    return;
                }
            }
            let mut cookie_arr = [0u8; COOKIE_LEN];
            cookie_arr.copy_from_slice(cookie);
            if self.peer_id(from).is_some() {
                // Repeated HELLO2 (our ACCEPT was lost): resend it, allocate nothing.
                self.send_accept(from, &cookie_arr, nonce);
                return;
            }
            if self.peers.len() >= MAX_TRANSPORT_PEERS {
                self.send_control(
                    from,
                    CLASS_BYE,
                    &[reason_code(crate::transport::DisconnectReason::Full)],
                );
                return;
            }
            let id = ClientId(self.next_id);
            self.next_id = self.next_id.saturating_add(1);
            self.peers.insert(id, RemotePeer::new(from, true, false));
            self.by_addr.insert(from, id);
            self.events.push(NetEvent::Connected(id));
            self.send_accept(from, &cookie_arr, nonce);
            return;
        }
        // Legacy empty HELLOs and any other shape are unauthenticated traffic now.
        self.stats.dropped_unauth += 1;
    }

    fn send_accept(&mut self, from: SocketAddr, cookie: &[u8; COOKIE_LEN], nonce: u64) {
        if self.secret.is_some() {
            self.send_control(from, CLASS_ACCEPT, &self.mac_for(cookie, nonce));
        } else {
            self.send_control(from, CLASS_ACCEPT, &[]);
        }
    }

    fn on_challenge(&mut self, from: SocketAddr, body: &[u8]) {
        if self.peer_id(from) != Some(SERVER_PEER) {
            return;
        }
        let Ok(cookie) = <[u8; COOKIE_LEN]>::try_from(body) else {
            self.stats.dropped_unauth += 1;
            return;
        };
        let Some(peer) = self.peers.get(&SERVER_PEER) else {
            return;
        };
        if peer.connected {
            return;
        }
        let nonce = peer.hello_nonce;
        let addr = peer.addr;
        let mut body = Vec::with_capacity(9 + COOKIE_LEN + MAC_LEN);
        body.push(HELLO_VERSION);
        body.extend_from_slice(&nonce.to_le_bytes());
        body.extend_from_slice(&cookie);
        if self.secret.is_some() {
            body.extend_from_slice(&self.mac_for(&cookie, nonce));
        }
        if let Some(peer) = self.peers.get_mut(&SERVER_PEER) {
            peer.hello_cookie = Some(cookie);
        }
        self.send_control(addr, CLASS_HELLO, &body);
    }

    /// HELLO1 before a challenge, HELLO2 after (with the secret MAC when configured).
    fn hello_body(&self, peer: &RemotePeer) -> Vec<u8> {
        let mut body = Vec::with_capacity(9 + COOKIE_LEN + MAC_LEN);
        body.push(HELLO_VERSION);
        body.extend_from_slice(&peer.hello_nonce.to_le_bytes());
        if let Some(cookie) = &peer.hello_cookie {
            body.extend_from_slice(cookie);
            if self.secret.is_some() {
                body.extend_from_slice(&self.mac_for(cookie, peer.hello_nonce));
            }
        }
        body
    }

    fn on_accept(&mut self, from: SocketAddr, body: &[u8]) {
        if self.peer_id(from) != Some(SERVER_PEER) {
            return;
        }
        if self.secret.is_some() {
            let Some(peer) = self.peers.get(&SERVER_PEER) else {
                return;
            };
            let Some(cookie) = &peer.hello_cookie else {
                self.stats.dropped_unauth += 1;
                return;
            };
            let expected = self.mac_for(cookie, peer.hello_nonce);
            if !ct_eq(body, &expected) {
                self.stats.dropped_unauth += 1;
                return;
            }
        }
        if let Some(peer) = self
            .peers
            .get_mut(&SERVER_PEER)
            .filter(|peer| !peer.connected)
        {
            peer.connected = true;
            peer.wants_connection = false;
            self.events.push(NetEvent::Connected(SERVER_PEER));
        }
    }

    fn on_bye(&mut self, from: SocketAddr, body: &[u8]) {
        let Some(id) = self.peer_id(from) else {
            return;
        };
        let reason = reason_from_code(body.first().copied());
        if self.is_server() {
            self.remove_peer(id);
            self.events.push(NetEvent::Disconnected(id, reason));
        } else {
            if let Some(peer) = self.peers.get_mut(&SERVER_PEER) {
                peer.connected = false;
                peer.wants_connection = false;
            }
            self.events
                .push(NetEvent::Disconnected(SERVER_PEER, reason));
        }
    }

    fn on_data(&mut self, from: SocketAddr, body: &[u8]) {
        if body.len() > MAX_PACKET_BYTES {
            self.stats.oversized += 1;
            return;
        }
        let Some(id) = self.peer_id(from) else {
            return;
        };
        let Some(peer) = self.peers.get_mut(&id) else {
            return;
        };
        if !peer.connected {
            return;
        }
        if peer.inbox.len() >= INBOX_CAPACITY {
            peer.inbox.pop_front();
        }
        peer.inbox.push_back(body.to_vec());
    }

    fn on_ping(&mut self, from: SocketAddr, body: &[u8]) {
        if self.peer_id(from).is_some() {
            self.send_control(from, CLASS_PONG, body);
        }
    }

    fn on_pong(&mut self, from: SocketAddr, body: &[u8]) {
        let Some(id) = self.peer_id(from) else {
            return;
        };
        let Some(sent) = read_micros(body) else {
            return;
        };
        let sent = Duration::from_micros(sent);
        if self.now < sent {
            return;
        }
        if let Some(peer) = self.peers.get_mut(&id) {
            peer.rtt = Some(self.now - sent);
        }
    }

    fn send_timers(&mut self) {
        let hello_due = self.now >= self.next_hello;
        if hello_due
            && let Some(peer) = self
                .peers
                .get(&SERVER_PEER)
                .filter(|peer| peer.wants_connection && !peer.connected)
        {
            let body = self.hello_body(peer);
            let addr = peer.addr;
            self.send_control(addr, CLASS_HELLO, &body);
            self.next_hello = self.now + HELLO_INTERVAL;
        }
        if self.now >= self.next_ping {
            let stamp = micros(self.now).to_le_bytes();
            let targets: Vec<SocketAddr> = self
                .peers
                .values()
                .filter(|peer| peer.connected)
                .map(|peer| peer.addr)
                .collect();
            for addr in targets {
                self.send_control(addr, CLASS_PING, &stamp);
            }
            self.next_ping = self.now + PING_INTERVAL;
        }
    }

    fn remove_peer(&mut self, id: ClientId) -> Option<RemotePeer> {
        let peer = self.peers.remove(&id)?;
        self.by_addr.remove(&peer.addr);
        Some(peer)
    }

    fn send_data(&mut self, addr: SocketAddr, data: &[u8]) {
        self.send_scratch.clear();
        self.send_scratch.push(CLASS_DATA);
        self.send_scratch.extend_from_slice(data);
        let datagram = std::mem::take(&mut self.send_scratch);
        self.send_datagram(addr, &datagram);
        self.send_scratch = datagram;
    }

    fn send_control(&mut self, addr: SocketAddr, class: u8, body: &[u8]) {
        self.send_scratch.clear();
        self.send_scratch.push(class);
        self.send_scratch.extend_from_slice(body);
        let datagram = std::mem::take(&mut self.send_scratch);
        self.send_datagram(addr, &datagram);
        self.send_scratch = datagram;
    }

    fn send_datagram(&self, addr: SocketAddr, datagram: &[u8]) {
        // Unreliable by design: a full socket buffer drops the datagram, and the layer above resends
        // reliable frames. Only real errors are logged.
        if let Err(error) = self.socket.send_to(datagram, addr)
            && error.kind() != ErrorKind::WouldBlock
        {
            log::warn!("udp send to {addr} failed: {error}");
        }
    }
}

impl Transport for UdpTransport {
    fn poll(&mut self, dt: Duration) {
        self.now += dt;
        self.receive_all();
        self.send_timers();
        // Sweep idle HELLO buckets so the map stays bounded under addr rotation
        // floods — at most once a second, not on every poll (NET-04).
        if self.now.saturating_sub(self.last_bucket_sweep) >= Duration::from_secs(1) {
            self.last_bucket_sweep = self.now;
            let now = self.now;
            self.hello_buckets
                .retain(|_, bucket| now.saturating_sub(bucket.last) < Duration::from_secs(60));
        }
    }

    fn send(&mut self, client: ClientId, _channel: Channel, data: &[u8]) {
        if let Some(addr) = self.connected_addr(client) {
            self.send_data(addr, data);
        }
    }

    fn broadcast(&mut self, _channel: Channel, data: &[u8]) {
        let targets: Vec<SocketAddr> = self
            .peers
            .values()
            .filter(|peer| peer.connected)
            .map(|peer| peer.addr)
            .collect();
        for addr in targets {
            self.send_data(addr, data);
        }
    }

    fn recv(&mut self, client: ClientId, _channel: Channel) -> Option<Vec<u8>> {
        self.peers.get_mut(&client)?.inbox.pop_front()
    }

    fn events(&mut self) -> Vec<NetEvent> {
        std::mem::take(&mut self.events)
    }

    fn rtt(&self, client: ClientId) -> Option<Duration> {
        self.peers
            .get(&client)
            .filter(|peer| peer.connected)
            .and_then(|peer| peer.rtt)
    }

    fn disconnect(&mut self, client: ClientId, reason: DisconnectReason) {
        let code = reason_code(reason);
        if self.is_server() {
            if let Some(peer) = self.remove_peer(client) {
                self.send_control(peer.addr, CLASS_BYE, &[code]);
            }
            return;
        }
        let Some(peer) = self.peers.get_mut(&SERVER_PEER) else {
            return;
        };
        let addr = peer.addr;
        let was_connected = peer.connected;
        peer.connected = false;
        peer.wants_connection = false;
        if was_connected {
            self.send_control(addr, CLASS_BYE, &[code]);
        }
    }
}

fn reason_code(reason: DisconnectReason) -> u8 {
    match reason {
        DisconnectReason::Full => 1,
        DisconnectReason::Timeout => 2,
        DisconnectReason::Closed => 3,
    }
}

/// Unknown codes map to `Closed`, so a newer peer cannot make an older one fail.
fn reason_from_code(code: Option<u8>) -> DisconnectReason {
    match code {
        Some(1) => DisconnectReason::Full,
        Some(2) => DisconnectReason::Timeout,
        _ => DisconnectReason::Closed,
    }
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

fn read_micros(body: &[u8]) -> Option<u64> {
    let raw: [u8; 8] = body.get(..8)?.try_into().ok()?;
    Some(u64::from_le_bytes(raw))
}
