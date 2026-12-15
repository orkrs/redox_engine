//! Behaviour of server and client over the deterministic loopback wire. No sockets are used.

use std::collections::BTreeSet;
use std::time::Duration;

use redox_net::{
    Channel, ClientId, ConnectionState, DisconnectReason, LoopbackConditions, LoopbackWire,
    MAX_MESSAGE_BYTES, MAX_PLAYERS, MAX_SNAPSHOT_PAYLOAD, NetClient, NetEvent, NetServer,
    SERVER_PEER,
};

/// One frame at 60 Hz.
const FRAME: Duration = Duration::from_micros(16_667);

#[test]
fn a_client_connects_and_the_server_sees_it() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));

    let server_events = server.poll(FRAME);
    let client_events = client.poll(FRAME);

    assert_eq!(server_events, vec![NetEvent::Connected(ClientId(1))]);
    assert_eq!(client_events, vec![NetEvent::Connected(SERVER_PEER)]);
    assert_eq!(client.state(), ConnectionState::Connected);
    assert_eq!(server.client_ids(), vec![ClientId(1)]);
}

#[test]
fn the_player_limit_is_enforced() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server = NetServer::new(wire.server());
    let mut clients: Vec<NetClient<_>> = (1..=MAX_PLAYERS as u32 + 1)
        .map(|id| NetClient::new(wire.client(ClientId(id))))
        .collect();

    server.poll(FRAME);
    for client in &mut clients {
        client.poll(FRAME);
    }

    assert_eq!(server.client_ids().len(), MAX_PLAYERS);
    let refused = clients.last().expect("seventeen clients were created");
    assert_eq!(
        refused.state(),
        ConnectionState::Disconnected(DisconnectReason::Full)
    );
}

#[test]
fn reliable_messages_arrive_in_order_despite_losses() {
    let conditions = LoopbackConditions {
        latency: Duration::from_millis(20),
        jitter: Duration::from_millis(15),
        loss: 0.3,
        duplicate: 0.1,
        seed: 9,
    };
    let wire = LoopbackWire::new(conditions);
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    server.poll(FRAME);
    client.poll(FRAME);

    for index in 0..1000u32 {
        server
            .send(ClientId(1), Channel::Reliable, &index.to_le_bytes())
            .expect("the client is connected");
    }

    let mut received = Vec::new();
    // Two minutes of simulated time at 60 Hz is far more than the retransmissions need.
    for _ in 0..(60 * 120) {
        server.poll(FRAME);
        client.poll(FRAME);
        while let Some(bytes) = client.recv(Channel::Reliable) {
            let raw: [u8; 4] = bytes.try_into().expect("every payload is four bytes");
            received.push(u32::from_le_bytes(raw));
        }
        if received.len() == 1000 {
            break;
        }
    }

    assert_eq!(received, (0..1000).collect::<Vec<u32>>());
}

#[test]
fn unreliable_messages_may_be_lost_but_never_duplicated_to_the_game() {
    let conditions = LoopbackConditions {
        latency: Duration::from_millis(20),
        jitter: Duration::from_millis(15),
        loss: 0.3,
        duplicate: 0.5,
        seed: 3,
    };
    let wire = LoopbackWire::new(conditions);
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    server.poll(FRAME);
    client.poll(FRAME);

    for index in 0..1000u32 {
        server
            .send(ClientId(1), Channel::Unreliable, &index.to_le_bytes())
            .expect("the client is connected");
    }

    let mut received = Vec::new();
    for _ in 0..120 {
        server.poll(FRAME);
        client.poll(FRAME);
        while let Some(bytes) = client.recv(Channel::Unreliable) {
            let raw: [u8; 4] = bytes.try_into().expect("every payload is four bytes");
            received.push(u32::from_le_bytes(raw));
        }
    }

    let unique: BTreeSet<u32> = received.iter().copied().collect();
    assert_eq!(
        unique.len(),
        received.len(),
        "no payload reaches the game twice"
    );
    assert!(
        received.len() < 1000,
        "some datagrams are lost at 30 % loss"
    );
    assert!(!received.is_empty());
}

#[test]
fn a_disconnect_is_reported_when_packets_stop() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    server.poll(FRAME);
    client.poll(FRAME);

    // The client is never polled again, so the server hears nothing for six seconds.
    let mut events = Vec::new();
    for _ in 0..(6 * 60) {
        events.extend(server.poll(FRAME));
    }

    assert!(events.contains(&NetEvent::Disconnected(
        ClientId(1),
        DisconnectReason::Timeout
    )));
    assert!(server.client_ids().is_empty());
}

#[test]
fn large_snapshot_is_delivered_over_loopback() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    server.poll(FRAME);
    client.poll(FRAME);

    // Exactly one frame, then a fragmented one, then the cap boundary.
    let single = vec![7u8; MAX_SNAPSHOT_PAYLOAD];
    server
        .send(ClientId(1), Channel::Snapshots, &single)
        .expect("single-frame snapshot fits");
    for _ in 0..10 {
        server.poll(FRAME);
        client.poll(FRAME);
        if let Some(got) = client.recv(Channel::Snapshots) {
            assert_eq!(got, single);
            break;
        }
    }

    let big: Vec<u8> = (0..32 * 1024u32).map(|i| (i % 251) as u8).collect();
    server
        .send(ClientId(1), Channel::Snapshots, &big)
        .expect("32 KiB snapshot fragments");
    let mut delivered = None;
    for _ in 0..120 {
        server.poll(FRAME);
        client.poll(FRAME);
        if let Some(got) = client.recv(Channel::Snapshots) {
            delivered = Some(got);
            break;
        }
    }
    assert_eq!(delivered.expect("fragmented snapshot arrives"), big);

    let at_cap = vec![1u8; MAX_MESSAGE_BYTES];
    assert!(
        server
            .send(ClientId(1), Channel::Snapshots, &at_cap)
            .is_ok()
    );
    let over_cap = vec![1u8; MAX_MESSAGE_BYTES + 1];
    assert!(matches!(
        server.send(ClientId(1), Channel::Snapshots, &over_cap),
        Err(redox_net::NetError::TooLarge { .. })
    ));
    assert!(matches!(
        server.send(ClientId(1), Channel::Reliable, &over_cap),
        Err(redox_net::NetError::TooLarge { .. })
    ));
}

#[test]
fn large_reliable_message_survives_loss_and_reordering() {
    let conditions = LoopbackConditions {
        latency: Duration::from_millis(20),
        jitter: Duration::from_millis(15),
        loss: 0.3,
        duplicate: 0.1,
        seed: 4,
    };
    let wire = LoopbackWire::new(conditions);
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));
    server.poll(FRAME);
    client.poll(FRAME);

    let big: Vec<u8> = (0..32 * 1024u32).map(|i| ((i * 7) % 253) as u8).collect();
    server
        .send(ClientId(1), Channel::Reliable, b"before")
        .unwrap();
    server.send(ClientId(1), Channel::Reliable, &big).unwrap();
    server
        .send(ClientId(1), Channel::Reliable, b"after")
        .unwrap();

    let mut received: Vec<Vec<u8>> = Vec::new();
    for _ in 0..(60 * 120) {
        server.poll(FRAME);
        client.poll(FRAME);
        while let Some(bytes) = client.recv(Channel::Reliable) {
            received.push(bytes);
        }
        if received.len() == 3 {
            break;
        }
    }
    assert_eq!(received.len(), 3, "all three messages delivered");
    assert_eq!(received[0], b"before");
    assert_eq!(received[1], big);
    assert_eq!(received[2], b"after");
}
