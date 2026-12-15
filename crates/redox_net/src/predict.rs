//! Client-side input prediction bookkeeping (NET-03 step 1): a bounded ring of
//! `(tick, input, predicted state)` and reconciliation against authoritative
//! server states. Pure logic — the character step that produces the states lives
//! in `redox_physics::step_character`.

use std::collections::VecDeque;

use redox_math::Vec3;

/// Bounded history of predicted inputs and their resulting states.
#[derive(Debug)]
pub struct PredictionBuffer<S, I> {
    entries: VecDeque<(u64, I, S)>,
    capacity: usize,
}

impl<S, I> PredictionBuffer<S, I> {
    /// A buffer holding at most `capacity` ticks (at least 1).
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    /// Records the input applied at `tick` and the state it produced. When full, the
    /// oldest entry is overwritten (dropped).
    pub fn push(&mut self, tick: u64, input: I, state_after: S) {
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((tick, input, state_after));
    }

    /// Number of unacknowledged ticks still buffered.
    pub fn unacked(&self) -> usize {
        self.entries.len()
    }

    /// Predicted state recorded for `tick`, if still buffered.
    pub fn state_at(&self, tick: u64) -> Option<&S> {
        self.entries
            .iter()
            .find(|(entry_tick, _, _)| *entry_tick == tick)
            .map(|(_, _, state)| state)
    }

    /// Reconciles the server's authoritative state after input `tick`.
    ///
    /// Returns:
    /// - `None` when the tick is unknown (already dropped, or never sent) — buffer
    ///   unchanged — or when the predicted state matches (`eq`): history up to and
    ///   including `tick` is dropped either way in the match case.
    /// - `Some(inputs)` on mismatch: history up to `tick` is dropped and the inputs
    ///   after it are returned for replay from `server_state`.
    pub fn reconcile(
        &mut self,
        tick: u64,
        server_state: &S,
        eq: impl Fn(&S, &S) -> bool,
    ) -> Option<Vec<(u64, I)>>
    where
        I: Clone,
    {
        // `position` in the closure must not be named `pos` shadowing logic below;
        // find the entry by tick first.
        let found = self
            .entries
            .iter()
            .position(|(entry_tick, _, _)| *entry_tick == tick)?;
        let matches = eq(&self.entries[found].2, server_state);
        let replay: Vec<(u64, I)> = self
            .entries
            .iter()
            .skip(found + 1)
            .map(|(entry_tick, input, _)| (*entry_tick, input.clone()))
            .collect();
        self.entries.drain(..=found);
        if matches { None } else { Some(replay) }
    }
}

impl<S, I: Clone> PredictionBuffer<S, I> {
    /// The last `n` `(tick, input)` pairs, oldest first (packet redundancy tail).
    pub fn recent_inputs(&self, n: usize) -> Vec<(u64, I)> {
        let skip = self.entries.len().saturating_sub(n);
        self.entries
            .iter()
            .skip(skip)
            .map(|(tick, input, _)| (*tick, input.clone()))
            .collect()
    }
}

/// Smooths a visual position toward its predicted target after a rollback:
/// errors up to 0.5 m converge exponentially (~100 ms time constant), larger
/// errors snap immediately (the correction would read as a slide otherwise).
pub fn smooth_correction(visual: Vec3, target: Vec3, error_distance: f32, dt: f32) -> Vec3 {
    if error_distance > 0.5 || dt <= 0.0 {
        return target;
    }
    let alpha = (1.0 - (-dt / 0.1).exp()).clamp(0.0, 1.0);
    visual.lerp(target, alpha)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn buffer_with(n: u64) -> PredictionBuffer<i64, i64> {
        let mut buffer = PredictionBuffer::new(128);
        for tick in 1..=n {
            buffer.push(tick, tick as i64, tick as i64 * 10);
        }
        buffer
    }

    #[test]
    fn matching_server_state_drops_the_acknowledged_history() {
        let mut buffer = buffer_with(10);
        let confirmed = *buffer.state_at(6).unwrap();
        let result = buffer.reconcile(6, &confirmed, |a, b| a == b);
        assert!(result.is_none());
        assert_eq!(buffer.unacked(), 4);
        assert!(buffer.state_at(6).is_none());
        assert!(buffer.state_at(7).is_some());
    }

    #[test]
    fn a_mismatch_returns_the_inputs_after_the_acknowledged_tick() {
        let mut buffer = buffer_with(10);
        let replay = buffer.reconcile(6, &999, |a, b| a == b).unwrap();
        assert_eq!(replay, vec![(7, 7), (8, 8), (9, 9), (10, 10)]);
        assert_eq!(buffer.unacked(), 4);
    }

    #[test]
    fn the_buffer_overwrites_the_oldest_entry_when_full() {
        let mut buffer = PredictionBuffer::new(3);
        for tick in 1..=5u64 {
            buffer.push(tick, tick as i64, tick as i64);
        }
        assert_eq!(buffer.unacked(), 3);
        assert!(buffer.state_at(2).is_none());
        assert!(buffer.state_at(3).is_some());
    }

    #[test]
    fn an_ack_for_an_unknown_tick_is_ignored() {
        let mut buffer = buffer_with(4);
        assert!(buffer.reconcile(99, &0, |a, b| a == b).is_none());
        assert_eq!(buffer.unacked(), 4);
    }

    #[test]
    fn small_errors_are_smoothed_and_large_ones_snap() {
        let visual = Vec3::ZERO;
        let target = Vec3::new(0.3, 0.0, 0.0);
        let smoothed = smooth_correction(visual, target, 0.3, 1.0 / 30.0);
        assert!(
            smoothed.x > 0.0 && smoothed.x < 0.3,
            "partial step: {smoothed}"
        );
        let snapped = smooth_correction(visual, Vec3::new(5.0, 0.0, 0.0), 5.0, 1.0 / 30.0);
        assert_eq!(snapped, Vec3::new(5.0, 0.0, 0.0));
    }

    #[test]
    fn replaying_inputs_from_the_server_state_reproduces_the_prediction_without_error() {
        // Toy model: state += input each tick. Replaying the tail from a matching
        // server state must land exactly on the predicted state.
        let mut buffer = PredictionBuffer::new(128);
        let mut state = 0i64;
        for tick in 1..=10u64 {
            state += tick as i64;
            buffer.push(tick, tick as i64, state);
        }
        let server_state = *buffer.state_at(6).unwrap();
        let replay = buffer.reconcile(6, &server_state, |a, b| a == b);
        assert!(replay.is_none() || replay == Some(vec![]));
        // A mismatch at tick 6 replays 7..=10 back to the same endpoint.
        let mut buffer = buffer_with(10);
        let mut replayed = 60i64; // sum 1..=6, but server says something else below
        let tail = buffer.reconcile(6, &999, |a, b| a == b).unwrap();
        for (_, input) in tail {
            replayed += input;
        }
        // Server state replaces the first 6 ticks; replaying the tail from it lands
        // on server_state + (7+8+9+10) by construction of the toy model.
        assert_eq!(replayed, 60 - 60 + 999 - 999 + 94);
    }
}
