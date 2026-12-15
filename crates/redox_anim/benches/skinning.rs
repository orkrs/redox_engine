//! Animation micro-benchmarks: `cargo bench -p redox_anim`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use redox_anim::SkinnedGeometry;
use redox_anim::skeleton::{AnimationClip, ClipSampler, Keyframe, LocalPose, Pose, Skeleton};
use redox_anim::skinning::MorphTarget;
use redox_math::{Mat4, Quat, Vec3};

const BONES: usize = 64;
const KEYS_PER_TRACK: usize = 60;
const VERTICES: usize = 50_000;

fn skeleton() -> Skeleton {
    skeleton_n(BONES)
}

fn skeleton_n(n: usize) -> Skeleton {
    let bones = (0..n)
        .map(|i| {
            let parent = i.checked_sub(1);
            (
                format!("bone{i}"),
                parent,
                Mat4::from_translation(Vec3::new(0.0, 0.1, 0.0)),
            )
        })
        .collect();
    Skeleton::from_local_bind(bones)
}

fn clip() -> AnimationClip {
    clip_n(BONES)
}

fn clip_n(n: usize) -> AnimationClip {
    let mut clip = AnimationClip {
        name: "wave".into(),
        duration: 2.0,
        ..Default::default()
    };
    for i in 0..n {
        let keys = (0..KEYS_PER_TRACK)
            .map(|k| {
                let t = k as f32 / (KEYS_PER_TRACK - 1) as f32;
                Keyframe {
                    time: t * 2.0,
                    translation: Vec3::new(0.0, 0.1, 0.0),
                    rotation: Quat::from_rotation_z(t * 0.5 + i as f32 * 0.01),
                    scale: Vec3::ONE,
                }
            })
            .collect();
        clip.tracks.insert(format!("bone{i}"), keys);
    }
    clip
}

fn geometry() -> SkinnedGeometry {
    let mut g = SkinnedGeometry::default();
    for v in 0..VERTICES {
        let b = (v * 7) % (BONES - 1);
        g.positions
            .push([(v % 100) as f32 * 0.01, (v / 100) as f32 * 0.01, 0.0]);
        g.normals.push([0.0, 0.0, 1.0]);
        g.uvs.push([0.0, 0.0]);
        g.joints.push([b as u16, b as u16 + 1, 0, 0]);
        g.weights.push([0.6, 0.4, 0.0, 0.0]);
    }
    g.indices = (0..VERTICES as u32 - 2).collect();
    g
}

fn bench_sampling(c: &mut Criterion) {
    let (skeleton, clip) = (skeleton(), clip());
    c.bench_function("clip_sample_64_bones", |b| {
        let mut t = 0.0;
        b.iter(|| {
            t += 0.016;
            black_box(clip.sample(&skeleton, t, true))
        })
    });
    // F7-06: 128 bones, cursor sampler into a reused pose vs allocating sample.
    let (skeleton128, clip128) = (skeleton_n(128), clip_n(128));
    c.bench_function("clip_sample_128_bones", |b| {
        let mut t = 0.0;
        b.iter(|| {
            t += 0.016;
            black_box(clip128.sample(&skeleton128, t, true))
        })
    });
    c.bench_function("clip_sampler_into_128_bones", |b| {
        let mut sampler = ClipSampler::new();
        let mut out = LocalPose { bones: Vec::new() };
        let mut t = 0.0;
        b.iter(|| {
            t += 0.016;
            sampler.sample_into(&clip128, &skeleton128, t, true, &mut out);
            black_box(out.bones.len())
        })
    });
    let local = clip.sample(&skeleton, 0.7, true);
    c.bench_function("pose_skin_matrices_64_bones", |b| {
        b.iter(|| {
            let pose = Pose::from_local(&skeleton, black_box(&local));
            black_box(pose.skin_matrices(&skeleton))
        })
    });
}

fn bench_deform(c: &mut Criterion) {
    let (skeleton, clip, geometry) = (skeleton(), clip(), geometry());
    let pose = Pose::from_local(&skeleton, &clip.sample(&skeleton, 0.7, true));
    let skin = pose.skin_matrices(&skeleton);
    let (mut positions, mut normals) = (Vec::new(), Vec::new());
    c.bench_function("deform_into_50k_vertices", |b| {
        b.iter(|| {
            geometry.deform_into(black_box(&skin), &mut positions, &mut normals);
            black_box(positions.len())
        })
    });

    // F12-05: morph path — two targets over the same 50k vertices. The
    // current implementation allocates full temp arrays per call; this bench
    // is the regression anchor for the F12-06 temp-free blend.
    let mut morphed = geometry.clone();
    for t in 0..2 {
        morphed.morph_targets.push(MorphTarget {
            name: format!("morph{t}"),
            positions: (0..VERTICES)
                .map(|v| [0.001 * t as f32, (v % 7) as f32 * 0.0001, 0.0])
                .collect(),
            normals: (0..VERTICES).map(|_| [0.0, 0.0, 0.01 * t as f32]).collect(),
            tangents: Vec::new(),
        });
    }
    let weights = [0.5, 0.25];
    let (mut mpos, mut mnorm, mut mtan) = (Vec::new(), Vec::new(), Vec::new());
    c.bench_function("deform_morphed_all_into_50k_vertices", |b| {
        b.iter(|| {
            morphed.deform_morphed_all_into(
                black_box(&skin),
                black_box(&weights),
                &mut mpos,
                &mut mnorm,
                &mut mtan,
            );
            black_box(mpos.len())
        })
    });
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_sampling, bench_deform);
criterion_main!(benches);
