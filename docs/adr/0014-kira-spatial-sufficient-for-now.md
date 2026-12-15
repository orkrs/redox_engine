# ADR 0014: kira spatial tracks plus engine raycast occlusion are the spatial-audio level for now

Status: proposed (F8-09, 2026-12-15; owner acceptance pending together with the
F8-05 live listening rows in QA-01 items 23-27)

## Context

Gate D6 asks whether spatial audio should grow an in-house module modelled on
Steam Audio/OpenAL (HRTF crossfades, occlusion raycasts) or connect Steam
Audio over FFI, or whether the current level is sufficient. Measured current
state (2026-12-15):

- Per-emitter kira spatial tracks with listener pose and distance attenuation
  (`AudioContext::spatial_track`, `EmitterVoice`).
- Engine raycast occlusion: the physics raycast system counts up to three
  solid hits per emitter and maps them through `occlusion_from_hits`
  (0/0.8/0.92/0.97) into a per-emitter factor.
- F8-06 added the per-source transmission slice: every emitter voice carries
  its own kira low-pass filter whose cutoff follows the occlusion factor
  every frame (20 kHz clear to 400 Hz blocked), on top of the volume
  multiplier. The curve and the start/stop path are test-covered; the
  device-gated tests skip silently without an output device.
- Zone-driven main-track reverb exists (`apply_reverb`).

Not present: true HRTF/pinna cues, front/back disambiguation beyond kira's
spatialisation, diffraction around obstacles, and multi-band transmission EQ
(the one-band low-pass is the deliberate simplification named in F8-06).

## Decision

**Keep the current level; do not add Steam Audio FFI or an in-house HRTF
module at this time.** Steam Audio FFI requires a separate superseding ADR;
it must not be wired in under this one.

Rationale: the transmission model games actually hear (volume drop plus
HF muffling behind walls, smoothly restored) is now implemented per source
and measured at the unit level. HRTF front/back confusion is a real but
secondary quality issue that no in-tree scene currently profiles as a
problem, and neither an HRTF module nor an FFI dependency is justified
before the owner has listened to the F8-05 rows (QA-01 items 23-27) on real
hardware.

## Consequences

- `audio_lab` is the listening reference: spatial movement (item 25) and the
  wall muffling (item 26) are the acceptance evidence for this ADR.
- Accepted limitations until a revisit: no true HRTF, no diffraction,
  one-band instead of three-band transmission EQ, possible front/back
  ambiguity from generic stereo spatialisation.
- Revisit triggers: live QA shows front/back confusion or insufficient
  occlusion; a title needs convincing headphone localisation; per-emitter
  filter cost profiles badly; or a three-band EQ slice (kira ships an
  `EqFilterBuilder`, so it stays a per-emitter extension) becomes
  worthwhile. Any of these starts with measurements, then a superseding ADR.
