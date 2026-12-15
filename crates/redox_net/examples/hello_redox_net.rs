//! Hello example for `redox_net` (F14-01).
//!
//! Run: `cargo run -p redox_net --example hello_redox_net --release`

#![allow(clippy::unwrap_used)]

use std::time::Duration;

use redox_net::{Channel, ClientId, LoopbackConditions, LoopbackWire, NetClient, NetServer};

const FRAME: Duration = Duration::from_millis(16);

fn main() {
    // Lossless, zero-latency loopback: handshake + one reliable round trip.
    let wire = LoopbackWire::new(LoopbackConditions {
        latency: Duration::ZERO,
        jitter: Duration::ZERO,
        loss: 0.0,
        duplicate: 0.0,
        seed: 1,
    });
    let mut server = NetServer::new(wire.server());
    let mut client = NetClient::new(wire.client(ClientId(1)));

    server.poll(FRAME);
    let client_events = client.poll(FRAME);
    println!("client events: {client_events:?}");

    client.send(Channel::Reliable, b"hello server").unwrap();
    server
        .send(ClientId(1), Channel::Reliable, b"hello client")
        .unwrap();
    // Reliable delivery needs ack round trips: pump both ends until both
    // messages surface (bounded, zero-latency wire settles in a few frames).
    let (mut got_server, mut got_client) = (None, None);
    for _ in 0..60 {
        server.poll(FRAME);
        client.poll(FRAME);
        if got_server.is_none() {
            got_server = server.recv(ClientId(1), Channel::Reliable);
        }
        if got_client.is_none() {
            got_client = client.recv(Channel::Reliable);
        }
        if got_server.is_some() && got_client.is_some() {
            break;
        }
    }
    println!(
        "server got: {:?}",
        got_server.map(|b| String::from_utf8_lossy(&b).into_owned())
    );
    println!(
        "client got: {:?}",
        got_client.map(|b| String::from_utf8_lossy(&b).into_owned())
    );
}
