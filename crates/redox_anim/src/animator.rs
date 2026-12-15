//! Clip playback state (an ECS component) and model container.

use crate::{AnimationClip, LocalPose, Skeleton, SkinnedGeometry};

/// A decoded image from a glTF file, normalized to RGBA8 (F7-01).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecodedImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// RGBA8 pixels, row-major, exactly `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

/// Material parameters of a skinned mesh (F7-01), mirroring glTF
/// metallic-roughness. Texture slots index [`SkinnedModel::images`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkinnedMaterial {
    /// Material name (glTF material name, empty when anonymous).
    pub name: String,
    /// Base colour factor (linear RGBA multiplier).
    pub base_color: [f32; 4],
    /// Metallic factor (0..1).
    pub metallic: f32,
    /// Roughness factor (0..1).
    pub roughness: f32,
    /// Index into `SkinnedModel::images` of the base-colour texture, if any.
    pub base_color_image: Option<usize>,
    /// Index of the normal map image, if any.
    pub normal_image: Option<usize>,
    /// Index of the metallic-roughness map image, if any.
    pub metallic_roughness_image: Option<usize>,
}

/// Everything needed to animate and draw one rigged model.
#[derive(Clone, Debug, Default)]
pub struct SkinnedModel {
    /// Bone hierarchy and bind pose.
    pub skeleton: Skeleton,
    /// Clips that can be played on the skeleton.
    pub clips: Vec<AnimationClip>,
    /// Bind-pose mesh deformed by the skeleton.
    pub geometry: SkinnedGeometry,
    /// Material(s) of the mesh: at most one in v1 (the first primitive's
    /// material; importing a mesh whose primitives disagree is an error).
    pub materials: Vec<SkinnedMaterial>,
    /// Decoded images referenced by `materials` texture slots.
    pub images: Vec<DecodedImage>,
}

/// Plays one clip of a [`SkinnedModel`].
#[derive(Clone, Debug)]
pub struct Animator {
    /// Index of the playing clip in `SkinnedModel::clips`.
    pub clip: usize,
    /// Playback position in seconds.
    pub time: f32,
    /// Playback speed multiplier (1 = real time).
    pub speed: f32,
    /// Whether time wraps at the end of the clip.
    pub looping: bool,
    /// Whether time advances.
    pub playing: bool,
    /// Clip events crossed since the last [`Self::drain_events`] (F7-04).
    pub events: Vec<String>,
}

impl Default for Animator {
    fn default() -> Self {
        Self {
            clip: 0,
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: true,
            events: Vec::new(),
        }
    }
}

impl Animator {
    /// Advances time; a non-looping clip stops at its end. Clip events
    /// crossed by the move are queued for [`Self::drain_events`] (F7-04);
    /// negative speeds emit nothing (forward playback only in v1 — reversing
    /// across an event does not fire it, ANIM-02 documented contract).
    pub fn advance(&mut self, dt: f32, clips: &[AnimationClip]) {
        if !self.playing {
            return;
        }
        let Some(clip) = clips.get(self.clip) else {
            return;
        };
        let prev = self.time;
        let raw = prev + dt * self.speed;
        let duration = clip.duration;
        if self.looping && duration > f32::EPSILON {
            self.time = raw.rem_euclid(duration);
            if raw > prev {
                // Emit per crossed cycle (capped: one advance never loops
                // more than 4096 times into the queue). Absolute-time
                // semantics: an event fires for every instant in (prev, raw]
                // congruent to its time modulo the duration — events at
                // t=0 fire at each wrap (they were lost before: every segment
                // after the first excluded its start).
                let events_base = self.events.len();
                let mut remaining = raw;
                let mut cycles = 0u32;
                while remaining >= duration && cycles < 4096 {
                    if cycles == 0 {
                        crate::skeleton::crossed_clip_events(
                            clip,
                            prev,
                            duration,
                            false,
                            &mut self.events,
                        );
                    } else {
                        // Full intermediate cycle: every event fires once,
                        // including t=0 and t=duration (distinct authored
                        // instants at the wrap point, as in the GraphPlayer
                        // wrapped contract).
                        self.events
                            .extend(clip.events.iter().map(|e| e.name.clone()));
                    }
                    remaining -= duration;
                    cycles += 1;
                }
                if remaining > 0.0 && cycles < 4096 {
                    if cycles == 0 {
                        crate::skeleton::crossed_clip_events(
                            clip,
                            prev,
                            remaining,
                            false,
                            &mut self.events,
                        );
                    } else {
                        // Final partial cycle starting at a wrap: [0, remaining].
                        for event in &clip.events {
                            if event.time <= remaining {
                                self.events.push(event.name.clone());
                            }
                        }
                    }
                }
                if cycles > 0 && remaining == 0.0 {
                    // Landed exactly on the wrap boundary: the new cycle's
                    // t=0 events fire at this instant (ANIM-01) — the final
                    // partial segment above is skipped when remaining is 0.
                    for event in &clip.events {
                        if event.time == 0.0 {
                            self.events.push(event.name.clone());
                        }
                    }
                }
                // Bound the work one advance can queue (ANIM-03): cycles are
                // already capped at 4096, but a clip with many events could
                // still enqueue thousands of names (each a String clone) in
                // one call. Excess newest events are dropped.
                const MAX_EVENTS_PER_ADVANCE: usize = 1024;
                if self.events.len() > events_base + MAX_EVENTS_PER_ADVANCE {
                    self.events.truncate(events_base + MAX_EVENTS_PER_ADVANCE);
                }
            }
        } else if self.time >= clip.duration {
            self.time = clip.duration;
            self.playing = false;
        } else {
            self.time = raw;
            if self.time >= clip.duration {
                self.time = clip.duration;
                self.playing = false;
            }
        }
        if !self.looping && raw > prev {
            crate::skeleton::crossed_clip_events(clip, prev, self.time, false, &mut self.events);
        }
    }

    /// Takes the clip events queued by [`Self::advance`] since the last drain.
    pub fn drain_events(&mut self) -> Vec<String> {
        std::mem::take(&mut self.events)
    }

    /// Local pose at the current time (bind pose when the clip index is invalid).
    pub fn evaluate(&self, skeleton: &Skeleton, clips: &[AnimationClip]) -> LocalPose {
        match clips.get(self.clip) {
            Some(clip) => clip.sample(skeleton, self.time, self.looping),
            None => skeleton.bind_local_pose(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clips() -> Vec<AnimationClip> {
        vec![AnimationClip {
            name: "c".into(),
            duration: 2.0,
            ..Default::default()
        }]
    }

    #[test]
    fn looping_wraps() {
        let mut a = Animator::default();
        a.advance(2.5, &clips());
        assert!((a.time - 0.5).abs() < 1.0e-5);
        assert!(a.playing);
    }

    #[test]
    fn one_shot_stops_at_end() {
        let mut a = Animator {
            looping: false,
            ..Default::default()
        };
        a.advance(5.0, &clips());
        assert_eq!(a.time, 2.0);
        assert!(!a.playing);
    }

    #[test]
    fn speed_scales_time() {
        let mut a = Animator {
            speed: 2.0,
            ..Default::default()
        };
        a.advance(0.25, &clips());
        assert!((a.time - 0.5).abs() < 1.0e-5);
    }

    #[test]
    fn invalid_clip_index_is_bind_pose() {
        let a = Animator {
            clip: 7,
            ..Default::default()
        };
        let skeleton = Skeleton::default();
        assert!(a.evaluate(&skeleton, &clips()).bones.is_empty());
    }

    #[test]
    fn clip_events_are_queued_and_drained_once() {
        let mut clip = clips()[0].clone();
        clip.duration = 1.0;
        clip.events = vec![
            crate::ClipEvent {
                time: 0.25,
                name: "step_a".into(),
            },
            crate::ClipEvent {
                time: 0.75,
                name: "step_b".into(),
            },
        ];
        let clips = vec![clip];
        let mut a = Animator::default();
        a.advance(0.5, &clips);
        assert_eq!(a.drain_events(), ["step_a"]);
        assert!(a.drain_events().is_empty(), "drained events do not repeat");
        a.advance(0.5, &clips);
        assert_eq!(a.drain_events(), ["step_b"]);
        // Wrap: step_a fires again in the new loop.
        a.advance(0.5, &clips);
        assert_eq!(a.drain_events(), ["step_a"]);
    }

    #[test]
    fn event_at_zero_fires_on_wrap() {
        let mut clip = clips()[0].clone();
        clip.duration = 1.0;
        clip.events = vec![
            crate::ClipEvent {
                time: 0.0,
                name: "zero".into(),
            },
            crate::ClipEvent {
                time: 0.5,
                name: "mid".into(),
            },
        ];
        let clips = vec![clip];
        let mut a = Animator { time: 0.9, ..Default::default() };
        a.advance(0.3, &clips);
        assert_eq!(a.drain_events(), ["zero"], "t=0 event fires at the wrap");

        // From t=0.2, advancing 1.2 crosses mid, wraps (zero fires), and ends
        // at t=0.4 in the new loop.
        a.advance(1.2, &clips);
        assert_eq!(a.drain_events(), ["mid", "zero"]);
    }

    #[test]
    fn event_at_zero_fires_when_advance_lands_exactly_on_the_wrap() {
        let mut clip = clips()[0].clone();
        clip.duration = 1.0;
        clip.events = vec![
            crate::ClipEvent {
                time: 0.0,
                name: "zero".into(),
            },
            crate::ClipEvent {
                time: 1.0,
                name: "end".into(),
            },
        ];
        let clips = vec![clip];
        let mut a = Animator { time: 0.9, ..Default::default() };
        a.advance(0.1, &clips); // lands exactly on t=1.0 == the wrap
        assert_eq!(
            a.drain_events(),
            ["end", "zero"],
            "both boundary instants fire at the exact wrap"
        );
    }

    #[test]
    fn reverse_playback_emits_no_events_by_contract() {
        let mut clip = clips()[0].clone();
        clip.duration = 1.0;
        clip.events = vec![crate::ClipEvent {
            time: 0.5,
            name: "mid".into(),
        }];
        let clips = vec![clip];
        let mut a = Animator {
            time: 0.9,
            speed: -1.0,
            ..Default::default()
        };
        a.advance(0.5, &clips); // moves backwards across 0.5
        assert!(
            a.drain_events().is_empty(),
            "negative speed is documented to emit nothing (ANIM-02)"
        );
    }
}
