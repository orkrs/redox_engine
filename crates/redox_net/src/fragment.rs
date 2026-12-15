//! Fragmentation of reliable application messages below the ARQ layer (F10-01).
//!
//! Every reliable payload carries a one-byte tag: `0` means the rest is a whole message,
//! `1` means a fragment (`msg_seq u32 | index u16 | count u16 | total_len u32 | chunk`).
//! Splitting *below* ARQ makes fragments ordinary reliable payloads: the existing
//! retransmit and in-order delivery then reassemble large messages for free, and a lost
//! fragment is resent individually. Flag-day wire change: both peers must speak it.

use crate::frame::MAX_MESSAGE_BYTES;

/// Tag of a whole (unfragmented) reliable message.
pub const TAG_WHOLE: u8 = 0;
/// Tag of one fragment of a larger message.
pub const TAG_FRAGMENT: u8 = 1;
/// Fragment header after the tag byte.
const FRAGMENT_HEADER: usize = 4 + 2 + 2 + 4;

/// Splits one application message into reliable payloads of at most `chunk_cap` bytes
/// each (including tag/header). `chunk_cap` is the per-frame payload limit.
pub fn encode_reliable_chunks(msg_seq: u32, data: &[u8], chunk_cap: usize) -> Vec<Vec<u8>> {
    debug_assert!(chunk_cap > FRAGMENT_HEADER + 1);
    if data.len() + 1 <= chunk_cap {
        let mut payload = Vec::with_capacity(data.len() + 1);
        payload.push(TAG_WHOLE);
        payload.extend_from_slice(data);
        return vec![payload];
    }
    let body_cap = chunk_cap - 1 - FRAGMENT_HEADER;
    let count = data.len().div_ceil(body_cap).max(1);
    debug_assert!(count <= u16::MAX as usize);
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let start = index * body_cap;
        let end = ((index + 1) * body_cap).min(data.len());
        let mut payload = Vec::with_capacity(1 + FRAGMENT_HEADER + (end - start));
        payload.push(TAG_FRAGMENT);
        payload.extend_from_slice(&msg_seq.to_le_bytes());
        payload.extend_from_slice(&(index as u16).to_le_bytes());
        payload.extend_from_slice(&(count as u16).to_le_bytes());
        payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
        payload.extend_from_slice(&data[start..end]);
        out.push(payload);
    }
    out
}

struct Partial {
    msg_seq: u32,
    total_len: u32,
    count: u16,
    parts: Vec<Option<Vec<u8>>>,
    received: u16,
}

/// Reassembles tagged reliable payloads in delivery order.
#[derive(Default)]
pub struct Reassembler {
    partial: Option<Partial>,
}

impl Reassembler {
    /// Feeds one delivered reliable payload; returns the completed message when whole.
    /// Poisoned or oversized fragment headers drop the partial message (never allocate
    /// from the untrusted `total_len` beyond `MAX_MESSAGE_BYTES`).
    pub fn push(&mut self, payload: &[u8]) -> Option<Vec<u8>> {
        let (&tag, rest) = payload.split_first()?;
        match tag {
            TAG_WHOLE => Some(rest.to_vec()),
            TAG_FRAGMENT => self.push_fragment(rest),
            _ => None,
        }
    }

    fn push_fragment(&mut self, rest: &[u8]) -> Option<Vec<u8>> {
        let header: [u8; FRAGMENT_HEADER] = rest.get(..FRAGMENT_HEADER)?.try_into().ok()?;
        let msg_seq = u32::from_le_bytes(header[0..4].try_into().ok()?);
        let index = u16::from_le_bytes(header[4..6].try_into().ok()?);
        let count = u16::from_le_bytes(header[6..8].try_into().ok()?);
        let total_len = u32::from_le_bytes(header[8..12].try_into().ok()?);
        let chunk = &rest[FRAGMENT_HEADER..];
        if count == 0 || index >= count || total_len == 0 || total_len as usize > MAX_MESSAGE_BYTES
        {
            self.partial = None;
            return None;
        }
        let partial = match &mut self.partial {
            Some(p) if p.msg_seq == msg_seq && p.total_len == total_len && p.count == count => p,
            _ => {
                self.partial = Some(Partial {
                    msg_seq,
                    total_len,
                    count,
                    parts: (0..count).map(|_| None).collect(),
                    received: 0,
                });
                self.partial.as_mut()?
            }
        };
        if partial.parts[index as usize].is_none() {
            partial.parts[index as usize] = Some(chunk.to_vec());
            partial.received += 1;
        }
        if partial.received < partial.count {
            return None;
        }
        let done = self.partial.take()?;
        let mut message = Vec::with_capacity(done.total_len as usize);
        for part in done.parts {
            message.extend_from_slice(&part?);
        }
        (message.len() as u32 == done.total_len).then_some(message)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const CAP: usize = 64;

    #[test]
    fn small_messages_stay_whole() {
        let chunks = encode_reliable_chunks(7, b"hello", CAP);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0][0], TAG_WHOLE);
        let mut re = Reassembler::default();
        assert_eq!(re.push(&chunks[0]).unwrap(), b"hello");
    }

    #[test]
    fn large_messages_reassemble_in_order() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let chunks = encode_reliable_chunks(3, &data, CAP);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.len() <= CAP));
        let mut re = Reassembler::default();
        let mut done = None;
        for chunk in &chunks {
            if let Some(message) = re.push(chunk) {
                done = Some(message);
            }
        }
        assert_eq!(done.unwrap(), data);
    }

    #[test]
    fn duplicates_and_poison_do_not_corrupt() {
        let data = vec![9u8; 500];
        let chunks = encode_reliable_chunks(1, &data, CAP);
        let mut re = Reassembler::default();
        // Duplicate delivery of the first fragment is ignored.
        assert!(re.push(&chunks[0]).is_none());
        assert!(re.push(&chunks[0]).is_none());
        // A poisoned header (huge total) drops the partial instead of allocating.
        let mut poisoned = chunks[1].clone();
        poisoned[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(re.push(&poisoned).is_none());
        // The message restarts cleanly from its first fragment afterwards.
        let mut done = None;
        for chunk in &chunks {
            if let Some(message) = re.push(chunk) {
                done = Some(message);
            }
        }
        assert_eq!(done.unwrap(), data);
    }

    #[test]
    fn unknown_tags_and_empty_payloads_are_dropped() {
        let mut re = Reassembler::default();
        assert!(re.push(&[]).is_none());
        assert!(re.push(&[99, 1, 2]).is_none());
        assert!(re.push(&[TAG_FRAGMENT, 1]).is_none());
    }
}
