//! Per-sender jitter buffer: sequence-ordered playout with a small startup
//! delay, gap concealment signals and late-packet drops. Pure logic (no audio
//! device); the consumer decodes `Packet`s and synthesizes `Plc` frames.

use std::collections::BTreeMap;

/// Playback delay in frames (20 ms each) absorbed before playout starts.
///
/// Semantics (VOICE-02): the first packet anchors the cursor this many frames
/// *ahead*, so audio shipped before the cursor (the first
/// `PLAYOUT_DELAY_FRAMES` packets) is dropped rather than played late.
/// This trades the opening ~40 ms for bounded startup latency instead of
/// accumulating a full delay buffer before starting; gaps after the cursor
/// still conceal via PLC.
pub const PLAYOUT_DELAY_FRAMES: u32 = 2;
/// Buffered packets kept at most; the oldest beyond this is dropped as late.
const MAX_BUFFERED: usize = 10;

/// What the playback clock should emit for one frame slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Playout {
    /// A received packet (sequence, opus bytes).
    Packet(u32, Vec<u8>),
    /// A gap: conceal with the decoder PLC for this sequence.
    Plc(u32),
}

/// Sequence-ordered buffer for one sender.
#[derive(Debug, Default)]
pub struct JitterBuffer {
    packets: BTreeMap<u32, Vec<u8>>,
    next_seq: Option<u32>,
}

/// Serial-number distance from `next` to `seq` (RFC 1982 style): negative
/// means `seq` is behind the playout cursor, zero is due now, positive is in
/// the future. Plain `<` comparisons break across the u32 wrap.
fn serial_diff(seq: u32, next: u32) -> i32 {
    seq.wrapping_sub(next) as i32
}

impl JitterBuffer {
    /// An empty buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Buffers one packet. The first packet anchors playout `PLAYOUT_DELAY_FRAMES`
    /// later; packets older than the playout cursor are late and dropped.
    ///
    /// Overflow policy: while more than [`MAX_BUFFERED`] packets are buffered,
    /// the serially oldest is evicted; evicting the packet due now advances
    /// the cursor past it (its slot will be concealed or skipped), so the
    /// buffer length never exceeds the cap.
    pub fn push(&mut self, seq: u32, data: Vec<u8>) {
        if let Some(next) = self.next_seq
            && serial_diff(seq, next) < 0
        {
            return; // late: its slot already played (or was concealed)
        }
        if self.next_seq.is_none() {
            self.next_seq = Some(seq.wrapping_add(PLAYOUT_DELAY_FRAMES));
        }
        self.packets.insert(seq, data);
        while self.packets.len() > MAX_BUFFERED {
            let next = self.next_seq.expect("anchored by the insert above");
            let oldest = *self
                .packets
                .keys()
                .min_by_key(|&&k| serial_diff(k, next))
                .expect("non-empty");
            self.packets.remove(&oldest);
            if oldest == next {
                self.next_seq = Some(next.wrapping_add(1));
            }
        }
    }

    /// The frame due now: the expected packet, a PLC marker for a gap in front of
    /// buffered audio, or `None` before playout starts / when starved.
    pub fn pop(&mut self) -> Option<Playout> {
        let next = self.next_seq?;
        // Drop pre-delay packets the cursor has already passed.
        self.packets.retain(|&seq, _| serial_diff(seq, next) >= 0);
        if let Some(data) = self.packets.remove(&next) {
            self.next_seq = Some(next.wrapping_add(1));
            return Some(Playout::Packet(next, data));
        }
        // Gap: only conceal when later audio is already buffered (a real hole in
        // the stream), not while merely waiting for the first packets.
        let has_later = self
            .packets
            .keys()
            .min_by_key(|&&k| serial_diff(k, next))
            .is_some_and(|&first| serial_diff(first, next) > 0);
        if has_later {
            self.next_seq = Some(next.wrapping_add(1));
            return Some(Playout::Plc(next));
        }
        None
    }

    /// Buffered packet count.
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// True when nothing is buffered.
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn packets_play_out_in_sequence_after_the_startup_delay() {
        let mut buffer = JitterBuffer::new();
        buffer.push(10, vec![10]);
        buffer.push(11, vec![11]);
        buffer.push(12, vec![12]);
        assert_eq!(buffer.pop(), Some(Playout::Packet(12, vec![12])));
        assert_eq!(buffer.pop(), None, "cursor moved past the buffered packets");
    }

    #[test]
    fn a_gap_before_buffered_audio_is_concealed_once() {
        let mut buffer = JitterBuffer::new();
        buffer.push(0, vec![0]);
        buffer.push(1, vec![1]);
        buffer.push(3, vec![3]); // seq 2 will be late/lost
        // Playout starts at 2 (0 + delay): the gap conceals once, then 3 plays.
        assert_eq!(buffer.pop(), Some(Playout::Plc(2)));
        assert_eq!(buffer.pop(), Some(Playout::Packet(3, vec![3])));
    }

    #[test]
    fn late_packets_are_dropped() {
        let mut buffer = JitterBuffer::new();
        buffer.push(5, vec![5]);
        buffer.push(6, vec![6]);
        buffer.push(7, vec![7]);
        assert!(buffer.pop().is_some()); // plays 7 (5 + delay 2)
        buffer.push(6, vec![6]); // late arrival for a played-out slot
        assert_eq!(buffer.pop(), None, "nothing new buffered");
        assert_eq!(
            buffer.len(),
            0,
            "pre-delay packets are swept once the cursor passes them"
        );
    }

    #[test]
    fn starved_buffer_waits_instead_of_concealing() {
        let mut buffer = JitterBuffer::new();
        assert_eq!(buffer.pop(), None, "never started");
        buffer.push(100, vec![100]);
        // Playout starts at 102; nothing buffered there yet and nothing later.
        assert_eq!(buffer.pop(), None);
    }

    #[test]
    fn overflow_evicts_oldest_and_never_exceeds_the_cap() {
        let mut buffer = JitterBuffer::new();
        for seq in 0..40u32 {
            buffer.push(seq, vec![seq as u8]);
        }
        assert_eq!(buffer.len(), MAX_BUFFERED, "cap holds without any playout");
        assert_eq!(buffer.pop(), Some(Playout::Packet(30, vec![30])));
    }

    #[test]
    fn sequence_numbers_wrap_around_u32() {
        let mut buffer = JitterBuffer::new();
        buffer.push(u32::MAX - 1, vec![1]);
        buffer.push(u32::MAX, vec![2]);
        buffer.push(0, vec![3]);
        buffer.push(1, vec![4]);
        // Cursor anchored at (MAX-1)+2, which wraps to 0: packet 0 is due
        // now, packet 1 follows; MAX arrived as a pre-delay packet.
        assert_eq!(buffer.pop(), Some(Playout::Packet(0, vec![3])));
        assert_eq!(buffer.pop(), Some(Playout::Packet(1, vec![4])));
        buffer.push(2, vec![5]);
        assert_eq!(buffer.pop(), Some(Playout::Packet(2, vec![5])));
    }
}
