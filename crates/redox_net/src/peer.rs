//! Per-connection state shared by the server (one per client) and the client (one for the server).

use std::collections::VecDeque;
use std::time::Duration;

use crate::error::NetError;
use crate::fragment::{Reassembler, encode_reliable_chunks};
use crate::frame::{
    Frame, MAX_MESSAGE_BYTES, MAX_RELIABLE_PAYLOAD, MAX_SNAPSHOT_FRAGMENT_PAYLOAD,
    MAX_SNAPSHOT_PAYLOAD, MAX_UNRELIABLE_PAYLOAD,
};
use crate::reliable::{ReliableReceiver, ReliableSender};
use crate::sequence::{DuplicateFilter, LatestGate};
use crate::transport::Channel;

/// Unreliable packets beyond this backlog are dropped, oldest first.
const UNRELIABLE_INBOX_CAPACITY: usize = 1024;
/// A partial snapshot older than this is discarded (a fresher snapshot supersedes it anyway).
const SNAPSHOT_PARTIAL_TIMEOUT: Duration = Duration::from_secs(1);

/// One in-flight fragmented snapshot being reassembled.
struct SnapshotPartial {
    seq: u32,
    tick: u64,
    total_len: u32,
    count: u16,
    parts: Vec<Option<Vec<u8>>>,
    received: u16,
    first_seen: Duration,
}

#[derive(Default)]
struct Inbox {
    unreliable: VecDeque<Vec<u8>>,
    reliable: VecDeque<Vec<u8>>,
    snapshot: Option<(u64, Vec<u8>)>,
}

/// Connection state for one remote peer.
pub(crate) struct Peer {
    reliable_tx: ReliableSender,
    reliable_rx: ReliableReceiver,
    /// Application-message sequence for reliable fragmentation (F10-01).
    reliable_msg_seq: u32,
    reassembler: Reassembler,
    unreliable_seq: u32,
    unreliable_filter: DuplicateFilter,
    snapshot_seq: u32,
    snapshot_gate: LatestGate,
    snapshot_partial: Option<SnapshotPartial>,
    /// Encoded unreliable and snapshot frames waiting for the next flush.
    outgoing: Vec<Vec<u8>>,
    inbox: Inbox,
    last_heard: Duration,
}

impl Peer {
    /// A peer that was last heard from at `now`.
    pub(crate) fn new(now: Duration) -> Self {
        Self {
            reliable_tx: ReliableSender::default(),
            reliable_rx: ReliableReceiver::default(),
            reliable_msg_seq: 0,
            reassembler: Reassembler::default(),
            unreliable_seq: 0,
            unreliable_filter: DuplicateFilter::default(),
            snapshot_seq: 0,
            snapshot_gate: LatestGate::default(),
            snapshot_partial: None,
            outgoing: Vec::new(),
            inbox: Inbox::default(),
            last_heard: now,
        }
    }

    /// Queues an application payload on `channel`. `tick` is stamped on snapshots.
    pub(crate) fn send(
        &mut self,
        channel: Channel,
        data: &[u8],
        tick: u64,
    ) -> Result<(), NetError> {
        match channel {
            Channel::Reliable => {
                check_len(data.len(), MAX_MESSAGE_BYTES)?;
                let msg_seq = self.reliable_msg_seq;
                self.reliable_msg_seq = self.reliable_msg_seq.wrapping_add(1);
                for chunk in encode_reliable_chunks(msg_seq, data, MAX_RELIABLE_PAYLOAD) {
                    self.reliable_tx.queue(chunk);
                }
            }
            Channel::Unreliable => {
                check_len(data.len(), MAX_UNRELIABLE_PAYLOAD)?;
                let seq = self.unreliable_seq;
                self.unreliable_seq = self.unreliable_seq.wrapping_add(1);
                let frame = Frame::Unreliable {
                    seq,
                    payload: data.to_vec(),
                };
                self.outgoing.push(frame.encode()?);
            }
            Channel::Snapshots => {
                check_len(data.len(), MAX_MESSAGE_BYTES)?;
                let seq = self.snapshot_seq;
                self.snapshot_seq = self.snapshot_seq.wrapping_add(1);
                if data.len() <= MAX_SNAPSHOT_PAYLOAD {
                    let frame = Frame::Snapshot {
                        seq,
                        tick,
                        payload: data.to_vec(),
                    };
                    self.outgoing.push(frame.encode()?);
                } else {
                    let count = data.len().div_ceil(MAX_SNAPSHOT_FRAGMENT_PAYLOAD);
                    debug_assert!(count <= u16::MAX as usize);
                    for (index, chunk) in data.chunks(MAX_SNAPSHOT_FRAGMENT_PAYLOAD).enumerate() {
                        let frame = Frame::SnapshotFragment {
                            seq,
                            tick,
                            index: index as u16,
                            count: count as u16,
                            total_len: data.len() as u32,
                            payload: chunk.to_vec(),
                        };
                        self.outgoing.push(frame.encode()?);
                    }
                }
            }
        }
        Ok(())
    }

    /// Encoded datagrams to transmit now: fresh and due reliable frames, queued unreliable frames,
    /// and one acknowledgement.
    pub(crate) fn flush(&mut self, now: Duration, resend_after: Duration) -> Vec<Vec<u8>> {
        let mut out = std::mem::take(&mut self.outgoing);
        for frame in self.reliable_tx.due(now, resend_after) {
            push_encoded(&mut out, &frame);
        }
        let ack = Frame::Ack {
            next_expected: self.reliable_rx.next_expected(),
        };
        push_encoded(&mut out, &ack);
        out
    }

    /// Applies one received frame. Returns the server tick when a fresh snapshot was accepted.
    pub(crate) fn receive(&mut self, frame: Frame, now: Duration) -> Option<u64> {
        self.last_heard = now;
        if self.snapshot_partial.as_ref().is_some_and(|partial| {
            now.saturating_sub(partial.first_seen) > SNAPSHOT_PARTIAL_TIMEOUT
        }) {
            self.snapshot_partial = None;
        }
        match frame {
            Frame::Unreliable { seq, payload } => {
                if self.unreliable_filter.accept(seq) {
                    push_bounded(&mut self.inbox.unreliable, payload);
                }
                None
            }
            Frame::Reliable { seq, payload } => {
                self.reliable_rx.on_data(seq, payload);
                while let Some(ready) = self.reliable_rx.pop() {
                    // Reassembly is identity for whole messages (tag 0) and only
                    // completes fragmented ones once every fragment landed.
                    if let Some(message) = self.reassembler.push(&ready) {
                        self.inbox.reliable.push_back(message);
                    }
                }
                None
            }
            Frame::Ack { next_expected } => {
                self.reliable_tx.on_ack(next_expected);
                None
            }
            Frame::Snapshot { seq, tick, payload } => {
                if self.snapshot_gate.accept(seq) {
                    self.snapshot_partial = None;
                    self.inbox.snapshot = Some((tick, payload));
                    Some(tick)
                } else {
                    None
                }
            }
            Frame::SnapshotFragment {
                seq,
                tick,
                index,
                count,
                total_len,
                payload,
            } => self.receive_snapshot_fragment(seq, tick, index, count, total_len, payload, now),
        }
    }

    /// One fragment of a large snapshot: the claim on `seq` is taken by its first fragment,
    /// older partials are discarded, and the tick is reported only on completion.
    #[allow(clippy::too_many_arguments)]
    fn receive_snapshot_fragment(
        &mut self,
        seq: u32,
        tick: u64,
        index: u16,
        count: u16,
        total_len: u32,
        payload: Vec<u8>,
        now: Duration,
    ) -> Option<u64> {
        if count == 0 || index >= count || total_len == 0 || total_len as usize > MAX_MESSAGE_BYTES
        {
            if self.snapshot_partial.as_ref().is_some_and(|p| p.seq == seq) {
                self.snapshot_partial = None;
            }
            return None;
        }
        let continuing = self
            .snapshot_partial
            .as_ref()
            .is_some_and(|partial| partial.seq == seq);
        if !continuing {
            if !self.snapshot_gate.accept(seq) {
                return None;
            }
            self.snapshot_partial = Some(SnapshotPartial {
                seq,
                tick,
                total_len,
                count,
                parts: (0..count).map(|_| None).collect(),
                received: 0,
                first_seen: now,
            });
        }
        let partial = self.snapshot_partial.as_mut()?;
        if partial.total_len != total_len || partial.count != count || partial.tick != tick {
            self.snapshot_partial = None;
            return None;
        }
        if partial.parts[index as usize].is_none() {
            partial.parts[index as usize] = Some(payload);
            partial.received += 1;
        }
        if partial.received < partial.count {
            return None;
        }
        let done = self.snapshot_partial.take()?;
        let mut message = Vec::with_capacity(done.total_len as usize);
        for part in done.parts {
            message.extend_from_slice(&part?);
        }
        if message.len() as u32 != done.total_len {
            return None;
        }
        self.inbox.snapshot = Some((done.tick, message));
        Some(done.tick)
    }

    /// Takes the next payload received on `channel`.
    pub(crate) fn pop(&mut self, channel: Channel) -> Option<Vec<u8>> {
        match channel {
            Channel::Reliable => self.inbox.reliable.pop_front(),
            Channel::Unreliable => self.inbox.unreliable.pop_front(),
            Channel::Snapshots => self.inbox.snapshot.take().map(|(_, payload)| payload),
        }
    }

    /// Takes the next snapshot together with its server tick.
    pub(crate) fn pop_snapshot(&mut self) -> Option<(u64, Vec<u8>)> {
        self.inbox.snapshot.take()
    }

    /// Front reliable payload without consuming it (replication peeks message ids here so
    /// game messages on the same channel are never eaten by the replication systems).
    pub(crate) fn peek_reliable(&self) -> Option<&[u8]> {
        self.inbox.reliable.front().map(Vec::as_slice)
    }

    /// Front unreliable payload without consuming it (prediction peeks input packets here).
    pub(crate) fn peek_unreliable(&self) -> Option<&[u8]> {
        self.inbox.unreliable.front().map(Vec::as_slice)
    }

    /// True when nothing was received for longer than `timeout`.
    pub(crate) fn is_silent(&self, now: Duration, timeout: Duration) -> bool {
        now.saturating_sub(self.last_heard) > timeout
    }
}

fn check_len(len: usize, max: usize) -> Result<(), NetError> {
    if len > max {
        Err(NetError::TooLarge { len, max })
    } else {
        Ok(())
    }
}

fn push_bounded(queue: &mut VecDeque<Vec<u8>>, payload: Vec<u8>) {
    if queue.len() >= UNRELIABLE_INBOX_CAPACITY {
        queue.pop_front();
    }
    queue.push_back(payload);
}

fn push_encoded(out: &mut Vec<Vec<u8>>, frame: &Frame) {
    match frame.encode() {
        Ok(bytes) => out.push(bytes),
        Err(error) => log::warn!("dropping outgoing frame: {error}"),
    }
}
