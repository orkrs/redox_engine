//! HELLO validation and fragment delivery over real UDP sockets (F10-01): floods never
//! allocate a slot, a wrong shared secret never connects, a replayed HELLO2 from another
//! source address is rejected, and large messages arrive intact.

#![allow(clippy::unwrap_used)]

use std::io::ErrorKind;
use std::net::{SocketAddr, UdpSocket};
use std::thread::sleep;
use std::time::{Duration, Instant};

use redox_net::{
    Channel, ClientId, NetClient, NetEvent, NetServer, SERVER_PEER, Transport, UdpTransport,
    secret_from_password,
};

const TIMEOUT: Duration = Duration::from_secs(10);
const FRAME: Duration = Duration::from_millis(5);

fn localhost_any() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

fn pump_transport(t: &mut UdpTransport, for_duration: Duration, events: &mut Vec<NetEvent>) {
    let start = Instant::now();
    while start.elapsed() < for_duration {
        t.poll(FRAME);
        events.extend(t.events());
        sleep(Duration::from_millis(1));
    }
}

fn raw_socket() -> UdpSocket {
    let sock = UdpSocket::bind(localhost_any()).unwrap();
    sock.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    sock
}

fn recv_until(sock: &UdpSocket, want_class: u8, timeout: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 2048];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((len, _)) if buf[0] == want_class => return Some(buf[..len].to_vec()),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if Instant::now() >= deadline {
                    return None;
                }
            }
            Err(e) => panic!("raw socket receive failed: {e}"),
        }
    }
}

#[test]
fn spam_hello_does_not_down_the_server() {
    let mut server = UdpTransport::server(localhost_any()).unwrap();
    let addr = server.local_addr().unwrap();
    let attackers: Vec<UdpSocket> = (0..3).map(|_| raw_socket()).collect();
    let mut server_events = Vec::new();

    // Flood: empty legacy HELLOs, garbage HELLO1-shaped bodies and oversized DATA.
    for round in 0..70 {
        for sock in &attackers {
            let _ = sock.send_to(&[0x20], addr);
            // HELLO1-shaped flood (version + nonce): answered until the buckets run dry.
            let mut hello1 = vec![0x20u8, 2];
            hello1.extend_from_slice(&(round as u64).to_le_bytes());
            let _ = sock.send_to(&hello1, addr);
            let _ = sock.send_to(&vec![0x10u8; 2048], addr);
        }
        pump_transport(&mut server, Duration::from_millis(10), &mut server_events);
    }
    let stats = server.transport_stats();
    assert!(
        stats.hello_limited > 0,
        "flood HELLO1s were limited: {stats:?}"
    );
    assert!(
        stats.challenges_sent < 64,
        "challenges stayed bounded under flood: {stats:?}"
    );
    assert!(
        stats.oversized > 0,
        "oversized datagrams dropped: {stats:?}"
    );
    assert!(
        !server_events
            .iter()
            .any(|e| matches!(e, NetEvent::Connected(_))),
        "no attacker was connected: {server_events:?}"
    );

    // A legitimate client still connects afterwards.
    let mut client = UdpTransport::client(addr).unwrap();
    let mut client_events = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    while !client_events.contains(&NetEvent::Connected(SERVER_PEER)) {
        assert!(
            Instant::now() < deadline,
            "legit client did not connect after the flood"
        );
        client.poll(FRAME);
        client_events.extend(client.events());
        server.poll(FRAME);
        server_events.extend(server.events());
        sleep(Duration::from_millis(1));
    }
    let connected: Vec<&NetEvent> = server_events
        .iter()
        .filter(|e| matches!(e, NetEvent::Connected(_)))
        .collect();
    assert_eq!(
        connected.len(),
        1,
        "only the legit client connected: {server_events:?}"
    );
}

#[test]
fn a_wrong_secret_never_connects_but_the_right_one_does() {
    let mut server =
        UdpTransport::server_with_secret(localhost_any(), secret_from_password("right")).unwrap();
    let addr = server.local_addr().unwrap();
    let mut server_events = Vec::new();

    let mut wrong = UdpTransport::client_with_secret(addr, secret_from_password("wrong")).unwrap();
    let mut wrong_events = Vec::new();
    pump_transport(&mut wrong, Duration::from_millis(700), &mut wrong_events);
    pump_transport(&mut server, Duration::from_millis(50), &mut server_events);
    assert!(
        !wrong_events.contains(&NetEvent::Connected(SERVER_PEER)),
        "wrong secret must not connect"
    );
    assert!(
        !server_events
            .iter()
            .any(|e| matches!(e, NetEvent::Connected(_))),
        "server saw no connection from the wrong secret"
    );

    let mut right = UdpTransport::client_with_secret(addr, secret_from_password("right")).unwrap();
    let mut right_events = Vec::new();
    let deadline = Instant::now() + TIMEOUT;
    while !right_events.contains(&NetEvent::Connected(SERVER_PEER)) {
        assert!(Instant::now() < deadline, "right secret did not connect");
        right.poll(FRAME);
        right_events.extend(right.events());
        server.poll(FRAME);
        server_events.extend(server.events());
        sleep(Duration::from_millis(1));
    }
    assert!(server_events.contains(&NetEvent::Connected(ClientId(1))));
}

#[test]
fn a_replayed_hello2_from_another_socket_is_rejected() {
    let mut server = UdpTransport::server(localhost_any()).unwrap();
    let addr = server.local_addr().unwrap();
    let mut server_events = Vec::new();
    let nonce: u64 = 0x1122_3344_5566_7788;

    let a = raw_socket();
    let mut hello1 = vec![0x20u8, 2];
    hello1.extend_from_slice(&nonce.to_le_bytes());
    a.send_to(&hello1, addr).unwrap();
    pump_transport(&mut server, Duration::from_millis(50), &mut server_events);
    let challenge = recv_until(&a, 0x25, Duration::from_secs(2)).expect("challenge arrives");
    assert_eq!(challenge.len(), 1 + 16);
    let cookie = &challenge[1..];

    let mut hello2 = vec![0x20u8, 2];
    hello2.extend_from_slice(&nonce.to_le_bytes());
    hello2.extend_from_slice(cookie);
    a.send_to(&hello2, addr).unwrap();
    let mut accept = None;
    for _ in 0..40 {
        pump_transport(&mut server, Duration::from_millis(25), &mut server_events);
        if let Some(got) = recv_until(&a, 0x21, Duration::from_millis(50)) {
            accept = Some(got);
            break;
        }
    }
    let accept = accept.expect("accept arrives");
    assert_eq!(accept, vec![0x21]);
    pump_transport(&mut server, Duration::from_millis(50), &mut server_events);
    assert!(server_events.contains(&NetEvent::Connected(ClientId(1))));

    // Replay the exact HELLO2 bytes from a different source address: the cookie is bound
    // to the original address, so this must be dropped silently.
    let b = raw_socket();
    b.send_to(&hello2, addr).unwrap();
    pump_transport(&mut server, Duration::from_millis(300), &mut server_events);
    assert!(recv_until(&b, 0x21, Duration::from_millis(300)).is_none());
    assert_eq!(
        server_events
            .iter()
            .filter(|e| matches!(e, NetEvent::Connected(_)))
            .count(),
        1,
        "replay did not allocate a second slot"
    );
    assert!(server.transport_stats().dropped_unauth > 0);
}

#[test]
fn large_snapshot_and_reliable_arrive_over_udp() {
    let transport = UdpTransport::server(localhost_any()).unwrap();
    let addr = transport.local_addr().unwrap();
    let mut server = NetServer::new(transport);
    let mut client = NetClient::new(UdpTransport::client(addr).unwrap());
    let mut last = Instant::now();
    let deadline = Instant::now() + TIMEOUT;
    let mut pump = |server: &mut NetServer<UdpTransport>, client: &mut NetClient<UdpTransport>| {
        let now = Instant::now();
        let dt = now.duration_since(last);
        last = now;
        server.poll(dt);
        client.poll(dt);
        sleep(Duration::from_millis(1));
    };
    while client.state() != redox_net::ConnectionState::Connected {
        assert!(Instant::now() < deadline, "client did not connect");
        pump(&mut server, &mut client);
    }
    let id = server.client_ids()[0];
    let big: Vec<u8> = (0..32 * 1024u32).map(|i| (i % 251) as u8).collect();
    server.send(id, Channel::Snapshots, &big).unwrap();
    server.send(id, Channel::Reliable, &big).unwrap();

    let mut snapshot = None;
    let mut reliable = None;
    while snapshot.is_none() || reliable.is_none() {
        assert!(Instant::now() < deadline, "large payloads did not arrive");
        pump(&mut server, &mut client);
        if snapshot.is_none() {
            snapshot = client.recv(Channel::Snapshots);
        }
        if reliable.is_none() {
            reliable = client.recv(Channel::Reliable);
        }
    }
    assert_eq!(snapshot.unwrap(), big);
    assert_eq!(reliable.unwrap(), big);
}
