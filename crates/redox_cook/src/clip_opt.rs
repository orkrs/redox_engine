//! `bake-clips`: offline animation clip optimization (F7-07).
//!
//! Greedy key decimation under a world-space error tolerance (bone origins
//! compared through the whole hierarchy, so parent error propagates to
//! descendants), followed by `.rclip` quantization via
//! `redox_anim::clip_format`. Per-joint tolerances scale with the subtree
//! radius (ozz-style heuristic) and can be overridden per joint name.
//! A verification pass measures the real error; if it exceeds the
//! tolerance, decimation retries at halved tolerance (up to 3 attempts).

use std::collections::HashMap;
use std::path::Path;

use redox_anim::clip_format::{ClipEncodeOptions, culled_subtrack_count, encode_clip};
use redox_anim::gltf_import::load_glb;
use redox_anim::{AnimationClip, Pose, Skeleton};
use redox_math::{Quat, Vec3};
use serde::Serialize;

/// Error tolerance and encoding choices for `bake-clips`.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipOptions {
    /// World-space tolerance in millimetres (default 1.0).
    pub tol_mm: f32,
    /// Bits per stored quaternion component (default 12, range 4..=16).
    pub quat_bits: u32,
    /// Per-joint tolerance overrides in millimetres (`--tol bone=mm`).
    pub per_joint_tol_mm: HashMap<String, f32>,
    /// Print the JSON report instead of human lines.
    pub json: bool,
}

impl Default for ClipOptions {
    fn default() -> Self {
        Self {
            tol_mm: 1.0,
            quat_bits: 12,
            per_joint_tol_mm: HashMap::new(),
            json: false,
        }
    }
}

/// Parses the options after `bake-clips <in.glb> <out-dir>`.
pub fn parse_options(flags: &[&str]) -> Result<ClipOptions, String> {
    let mut options = ClipOptions::default();
    let mut rest = flags;
    while let Some(flag) = rest.first() {
        match *flag {
            "--json" => {
                options.json = true;
                rest = &rest[1..];
            }
            "--tol-mm" => {
                let value = take_value(flag, rest)?;
                options.tol_mm = value
                    .parse::<f32>()
                    .ok()
                    .filter(|v| *v > 0.0)
                    .ok_or_else(|| format!("bad --tol-mm value: {value}"))?;
                rest = &rest[2..];
            }
            "--quat-bits" => {
                let value = take_value(flag, rest)?;
                options.quat_bits = value
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| (4..=16).contains(&v))
                    .ok_or_else(|| format!("bad --quat-bits value: {value} (range 4..=16)"))?;
                rest = &rest[2..];
            }
            "--tol" => {
                let value = take_value(flag, rest)?;
                let (bone, mm) = value
                    .split_once('=')
                    .ok_or_else(|| format!("bad --tol value: {value} (expected bone=mm)"))?;
                let mm: f32 = mm
                    .parse()
                    .map_err(|_| format!("bad --tol millimetres in {value}"))?;
                options.per_joint_tol_mm.insert(bone.to_string(), mm);
                rest = &rest[2..];
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(options)
}

fn take_value<'a>(flag: &str, rest: &[&'a str]) -> Result<&'a str, String> {
    rest.get(1)
        .copied()
        .ok_or_else(|| format!("option {flag} requires a value"))
}

/// Per-clip optimization + encoding report (also the `--json` payload).
#[derive(Clone, Debug, Serialize)]
pub struct ClipOptReport {
    /// Clip name.
    pub clip: String,
    /// Keyframes in the source clip (all tracks).
    pub input_keys: usize,
    /// Keyframes after decimation.
    pub output_keys: usize,
    /// Estimated source size at 44 bytes/key (f32 time+T/R/S+scale).
    pub input_bytes_est: usize,
    /// Actual `.rclip` file size in bytes.
    pub output_bytes: usize,
    /// Subtracks culled as constant-at-bind by the encoder.
    pub tracks_culled: usize,
    /// Max bone-origin error (m) over the verification sweep.
    pub max_world_error_m: f32,
    /// RMS bone-origin error (m) over the verification sweep.
    pub rms_world_error_m: f32,
    /// Max bone rotation error (degrees) over the verification sweep.
    pub max_angle_error_deg: f32,
    /// `max_world_error_m` projected to pixels at 2 m, 1080p, 60° vfov.
    pub px_error_at_2m_1080p60: f32,
    /// World tolerance actually enforced (m) after any halving retries.
    pub tolerance_m: f32,
}

/// Loads every skinned model in `input`, decimates + encodes each clip and
/// writes `<stem>.<clip>.rclip` files into `out_dir`.
pub fn bake_clips(
    input: &Path,
    out_dir: &Path,
    options: &ClipOptions,
) -> Result<Vec<ClipOptReport>, String> {
    let bytes =
        std::fs::read(input).map_err(|e| format!("cannot read {}: {e}", input.display()))?;
    let models = load_glb(&bytes)?;
    if models.is_empty() {
        return Err(format!("no skinned models in {}", input.display()));
    }
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model")
        .to_string();
    bake_models(&models, out_dir, &stem, options)
}

/// Decimates and writes every clip of `models` as `<stem>.<clip>.rclip` under `out_dir`
/// (shared by `bake-clips` for glTF and `bake-fbx` for FBX).
pub fn bake_models(
    models: &[redox_anim::SkinnedModel],
    out_dir: &Path,
    stem: &str,
    options: &ClipOptions,
) -> Result<Vec<ClipOptReport>, String> {
    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let stem = stem.to_string();

    let mut reports = Vec::new();
    for model in models {
        for clip in &model.clips {
            let outcome = decimate_clip(&model.skeleton, clip, options);
            let (encoded, _stats) = encode_clip(
                &model.skeleton,
                &outcome.clip,
                &ClipEncodeOptions {
                    quat_bits: options.quat_bits,
                },
            )?;
            let file_name = format!("{}.{}.rclip", stem, sanitize(&clip.name));
            std::fs::write(out_dir.join(&file_name), &encoded)
                .map_err(|e| format!("cannot write {}: {e}", file_name))?;
            reports.push(ClipOptReport {
                clip: clip.name.clone(),
                input_keys: outcome.input_keys,
                output_keys: outcome.output_keys,
                input_bytes_est: outcome.input_keys * 44,
                output_bytes: encoded.len(),
                tracks_culled: culled_subtrack_count(&model.skeleton, &outcome.clip),
                max_world_error_m: outcome.max_world_error_m,
                rms_world_error_m: outcome.rms_world_error_m,
                max_angle_error_deg: outcome.max_angle_error_deg,
                px_error_at_2m_1080p60: px_error(outcome.max_world_error_m),
                tolerance_m: outcome.tolerance_m,
            });
        }
    }
    Ok(reports)
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// px size of a world error at 2 m distance, 1080p, 60° vertical FOV:
/// `err * (1080/2) / (2 * 2 * tan(30°))`.
fn px_error(max_world_error_m: f32) -> f32 {
    max_world_error_m * 540.0 / (4.0 * 30f32.to_radians().tan())
}

struct DecimateOutcome {
    clip: AnimationClip,
    input_keys: usize,
    output_keys: usize,
    max_world_error_m: f32,
    rms_world_error_m: f32,
    max_angle_error_deg: f32,
    tolerance_m: f32,
}

/// Max distance from a bone's bind origin to any descendant's bind origin.
fn subtree_radii(skeleton: &Skeleton) -> Vec<f32> {
    let bind = Pose::from_local(skeleton, &skeleton.bind_local_pose());
    let origins: Vec<Vec3> = bind
        .bone_transforms
        .iter()
        .map(|m| m.w_axis.truncate())
        .collect();
    let mut radii = vec![0.0f32; skeleton.len()];
    for i in 0..skeleton.len() {
        for j in 0..skeleton.len() {
            // Is j a descendant of i? Walk parents from j.
            let mut cursor = Some(j);
            let mut is_descendant = false;
            while let Some(c) = cursor {
                if c == i {
                    is_descendant = true;
                    break;
                }
                cursor = skeleton.bones[c].parent;
            }
            if is_descendant {
                radii[i] = radii[i].max((origins[j] - origins[i]).length());
            }
        }
    }
    radii
}

fn sign_continuity(clip: &mut AnimationClip) {
    for keys in clip.tracks.values_mut() {
        let mut prev: Option<Quat> = None;
        for key in keys.iter_mut() {
            if let Some(p) = prev
                && p.dot(key.rotation) < 0.0
            {
                key.rotation = -key.rotation;
            }
            prev = Some(key.rotation);
        }
    }
}

/// Greedy decimation: repeatedly remove the key whose removal adds the
/// least world error, while that error stays within tolerance.
fn decimate_clip(
    skeleton: &Skeleton,
    clip: &AnimationClip,
    options: &ClipOptions,
) -> DecimateOutcome {
    let radii = subtree_radii(skeleton);
    let tol_for = |bone_idx: usize| -> f32 {
        if let Some(mm) = options.per_joint_tol_mm.get(&skeleton.bones[bone_idx].name) {
            return mm / 1000.0;
        }
        let world_tol = options.tol_mm / 1000.0;
        world_tol * 0.05 / (0.05 + radii[bone_idx])
    };
    // Subtree bone lists (self + descendants) per bone.
    let subtrees: Vec<Vec<usize>> = (0..skeleton.len())
        .map(|i| {
            (0..skeleton.len())
                .filter(|&j| {
                    let mut cursor = Some(j);
                    while let Some(c) = cursor {
                        if c == i {
                            return true;
                        }
                        cursor = skeleton.bones[c].parent;
                    }
                    false
                })
                .collect()
        })
        .collect();

    let input_keys: usize = clip.tracks.values().map(Vec::len).sum();
    let mut tolerance = options.tol_mm / 1000.0;
    let mut outcome: Option<DecimateOutcome> = None;
    for _attempt in 0..3 {
        let mut working = clip.clone();
        sign_continuity(&mut working);
        decimate_greedy(skeleton, clip, &mut working, &tol_for, &subtrees);
        let (max_err, rms_err, max_angle) = verify(skeleton, clip, &working);
        outcome = Some(DecimateOutcome {
            output_keys: working.tracks.values().map(Vec::len).sum(),
            clip: working,
            input_keys,
            max_world_error_m: max_err,
            rms_world_error_m: rms_err,
            max_angle_error_deg: max_angle,
            tolerance_m: tolerance,
        });
        if max_err <= tolerance {
            break;
        }
        tolerance *= 0.5;
    }
    outcome.expect("at least one decimation attempt")
}

fn decimate_greedy(
    skeleton: &Skeleton,
    original: &AnimationClip,
    working: &mut AnimationClip,
    tol_for: &dyn Fn(usize) -> f32,
    subtrees: &[Vec<usize>],
) {
    loop {
        // Snapshot candidates first: trial removal mutates the tracks.
        let candidates: Vec<(String, usize, f32)> = working
            .tracks
            .iter()
            .flat_map(|(name, keys)| {
                if keys.len() <= 2 {
                    Vec::new()
                } else {
                    (1..keys.len() - 1)
                        .map(|ki| (name.clone(), ki, keys[ki].time))
                        .collect()
                }
            })
            .collect();
        let mut best: Option<(f32, String, usize)> = None;
        for (name, ki, time) in candidates {
            let Some(bone_idx) = skeleton.bone_index(&name) else {
                continue;
            };
            // Trial-remove, measure, restore.
            let removed = working
                .tracks
                .get_mut(&name)
                .expect("track exists")
                .remove(ki);
            let cost = removal_cost(
                skeleton,
                original,
                working,
                time,
                &subtrees[bone_idx],
                tol_for,
            );
            working
                .tracks
                .get_mut(&name)
                .expect("track exists")
                .insert(ki, removed);
            let Some(cost) = cost else { continue };
            if best.as_ref().is_none_or(|(c, _, _)| cost < *c) {
                best = Some((cost, name, ki));
            }
        }
        let Some((_, name, ki)) = best else { break };
        working
            .tracks
            .get_mut(&name)
            .expect("track exists")
            .remove(ki);
    }
}

/// Max normalized world error over `scope` bones at `time` if within every
/// bone's tolerance; `None` when the removal would exceed any of them.
fn removal_cost(
    skeleton: &Skeleton,
    original: &AnimationClip,
    working: &AnimationClip,
    time: f32,
    scope: &[usize],
    tol_for: &dyn Fn(usize) -> f32,
) -> Option<f32> {
    let orig = Pose::from_local(skeleton, &original.sample(skeleton, time, false));
    let trial = Pose::from_local(skeleton, &working.sample(skeleton, time, false));
    let mut worst = 0.0f32;
    for &bone in scope {
        let err = (orig.bone_transforms[bone].w_axis.truncate()
            - trial.bone_transforms[bone].w_axis.truncate())
        .length();
        let tol = tol_for(bone);
        if err > tol {
            return None;
        }
        worst = worst.max(err / tol.max(f32::EPSILON));
    }
    Some(worst)
}

/// Verification sweep: max/RMS bone-origin error and max rotation angle
/// between the original and decimated clips over all original key times.
fn verify(
    skeleton: &Skeleton,
    original: &AnimationClip,
    decimated: &AnimationClip,
) -> (f32, f32, f32) {
    let mut times: Vec<f32> = original
        .tracks
        .values()
        .flat_map(|keys| keys.iter().map(|k| k.time))
        .collect();
    times.sort_by(f32::total_cmp);
    times.dedup();
    let mut max_err = 0.0f32;
    let mut sum_sq = 0.0f64;
    let mut samples = 0u64;
    let mut max_angle = 0.0f32;
    for t in times {
        let a = Pose::from_local(skeleton, &original.sample(skeleton, t, false));
        let b = Pose::from_local(skeleton, &decimated.sample(skeleton, t, false));
        for (ma, mb) in a.bone_transforms.iter().zip(&b.bone_transforms) {
            let err = (ma.w_axis.truncate() - mb.w_axis.truncate()).length();
            max_err = max_err.max(err);
            sum_sq += f64::from(err) * f64::from(err);
            samples += 1;
            let qa = ma.to_scale_rotation_translation().1;
            let qb = mb.to_scale_rotation_translation().1;
            let rel = qa.inverse() * qb;
            let angle_deg = 2.0 * rel.w.abs().clamp(-1.0, 1.0).acos().to_degrees();
            max_angle = max_angle.max(angle_deg);
        }
    }
    let rms = if samples > 0 {
        (sum_sq / samples as f64).sqrt() as f32
    } else {
        0.0
    };
    (max_err, rms, max_angle)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_out(test: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "redox_bake_clips_{test}_{}_{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp out dir");
        dir
    }

    #[test]
    fn fox_clips_decimate_within_tolerance_and_roundtrip() {
        let fox =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/foxrun/Fox.glb");
        if !fox.is_file() {
            eprintln!("fox asset missing, skipping: {}", fox.display());
            return;
        }
        let out = temp_out("fox");
        let options = ClipOptions::default();
        let reports = bake_clips(&fox, &out, &options).expect("bake fox clips");
        assert!(!reports.is_empty());
        for report in &reports {
            eprintln!(
                "{}: {} -> {} keys, {:.3} mm max err",
                report.clip,
                report.input_keys,
                report.output_keys,
                report.max_world_error_m * 1000.0
            );
            assert!(
                report.max_world_error_m <= report.tolerance_m * 1.5,
                "{}: error {} exceeds tolerance {}",
                report.clip,
                report.max_world_error_m,
                report.tolerance_m
            );
            assert!(report.output_bytes > 0);
        }
        // At least one clip must actually shrink.
        assert!(
            reports.iter().any(|r| r.output_keys < r.input_keys),
            "expected decimation to remove keys: {reports:?}"
        );
        // Every written file decodes and samples sanely.
        let models = load_glb(&std::fs::read(&fox).unwrap()).unwrap();
        for report in &reports {
            let path = out.join(format!("Fox.{}.rclip", sanitize(&report.clip)));
            let bytes = std::fs::read(&path).expect("rclip written");
            let (skel, clip) = redox_anim::clip_format::decode_clip(&bytes).expect("decode");
            assert_eq!(skel.len(), models[0].skeleton.len());
            let pose = clip.sample(&skel, 0.1, true);
            assert_eq!(pose.bones.len(), skel.len());
        }
        let _ = std::fs::remove_dir_all(&out);
    }
}
