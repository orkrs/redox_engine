//! Networking foundation for the RedOx Engine: transport trait, authoritative server and client,
//! reliable, unreliable and snapshot channels, message codec and a deterministic loopback wire.
//!
//! Reliability and ordering are implemented in this crate on top of the transport's datagrams, so
//! every backend behaves the same. Decision record: `docs/adr/0008-networking.md`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod bits;
mod client;
mod error;
mod fragment;
mod frame;
mod loopback;
mod message;
mod peer;
pub mod predict;
mod reliable;
pub mod replicate;
mod rng;
mod sequence;
mod server;
mod tick;
mod transport;
mod transport_udp;

pub use bits::{BitReader, BitWriter, DecodeError};
pub use client::{ConnectionState, NetClient};
pub use error::NetError;
pub use frame::{
    MAX_MESSAGE_BYTES, MAX_PACKET_BYTES, MAX_RELIABLE_PAYLOAD, MAX_SNAPSHOT_FRAGMENT_PAYLOAD,
    MAX_SNAPSHOT_PAYLOAD, MAX_UNRELIABLE_PAYLOAD,
};
pub use loopback::{LoopbackConditions, LoopbackTransport, LoopbackWire};
pub use message::{Message, decode, encode, message_id};
pub use predict::{PredictionBuffer, smooth_correction};
pub use replicate::{
    ACK_TICK_MSG_ID, AckTickMsg, DESPAWN_MSG_ID, DespawnMsg, NetId, Replicated,
    ReplicationRegistry, SPAWN_MSG_ID, SnapshotDelta, SpawnMsg, decode_snapshot_delta,
    encode_snapshot_delta,
};
pub use rng::SplitMix64;
pub use server::{CLIENT_TIMEOUT, MAX_PLAYERS, NetServer, RESEND_INTERVAL};
pub use tick::{
    MAX_TICKS_PER_POLL, SERVER_TICK_DURATION, SERVER_TICK_RATE_HZ, TickEstimator, drain_fixed_ticks,
};
pub use transport::{Channel, ClientId, DisconnectReason, NetEvent, SERVER_PEER, Transport};
pub use transport_udp::{TransportStats, UdpTransport, secret_from_password};
