//! The frame as a [`RenderGraph`]: which pass reads and writes which texture.
//!
//! This declaration drives the renderer: [`frame_pass_order`] is the compiled order, and
//! `renderer/frame.rs` runs one method per pass in exactly that order (a test checks that every
//! declared pass has an implementation). Changing the order or adding a pass starts here.
//! Use [`frame_graph`] + [`RenderGraph::compile`] + `to_dot` to print the frame.
//!
//! Dependencies are declared by hand at texture granularity; buffers (cluster lists, light
//! grids) are folded into the textures of the passes that consume them.

use wgpu::{TextureFormat as F, TextureUsages as U};

use crate::render_graph::{BufferDesc, RenderGraph, TextureDesc};

fn target(width: u32, height: u32, format: F) -> TextureDesc {
    TextureDesc {
        width,
        height,
        format,
        usage: U::RENDER_ATTACHMENT | U::TEXTURE_BINDING | U::COPY_SRC,
        sample_count: 1,
        mip_level_count: 1,
    }
}

/// Which optional passes and transients are part of the frame (RND-12 step 2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameFeatures {
    /// Height / froxel fog in the post chain.
    pub fog: bool,
}

/// Declares the frame for a render target of `width` x `height` (default features).
pub fn frame_graph(width: u32, height: u32) -> RenderGraph {
    frame_graph_with_features(width, height, FrameFeatures::default())
}

/// Declares the frame for `width` x `height` with the given enabled effects.
pub fn frame_graph_with_features(width: u32, height: u32, _features: FrameFeatures) -> RenderGraph {
    let (w, h) = (width.max(1), height.max(1));
    let mut g = RenderGraph::new();

    // Persistent resources that live outside the frame (owned by the renderer, created at init and
    // resize). Imported so that a read before the first write is not a graph error.
    let shadow_maps = g.import_texture("vsm_pool", target(8192, 8192, F::Depth32Float));
    let gi = g.import_texture("gi_irradiance", target(1024, 1024, F::Rgba16Float));
    let gi_reflect = g.import_texture("gi_reflect", target(w, h, F::Rgba16Float));
    let taa_history = g.import_texture("taa_history", target(w, h, F::Rgba16Float));
    let backbuffer = g.import_texture("backbuffer", target(w, h, F::Bgra8UnormSrgb));
    // VSM screen shadow (filtered output of the temporal pass, `vsm_shadow_filtered_view`).
    let vsm_shadow = g.import_texture("vsm_shadow_filtered", target(w, h, F::R8Unorm));
    // Material surface target written by the normal prepass (`material_surface_view`).
    let material_surface = g.import_texture("material_surface", target(w, h, F::Rgba8Unorm));
    // Visibility targets of the virtual geometry (id, normal/depth and uv views, one group here).
    let vg_vis = g.import_texture("vg_vis_targets", target(w, h, F::Rgba16Float));
    // Post-chain intermediates: TAA velocity, LDR after tonemap, SMAA output.
    let taa_velocity = g.import_texture("taa_velocity", target(w, h, F::Rg16Float));
    // Diffuse-only radiance + reactive mask targets of the forward MRT (spec F3-04):
    // persistent renderer textures, hence imports like `taa_velocity`.
    let diffuse = g.import_texture("diffuse", target(w, h, F::Rgba16Float));
    let reactive = g.import_texture("reactive", target(w, h, F::R8Unorm));
    let ldr = g.import_texture("ldr", target(w, h, F::Rgba8Unorm));
    let smaa_out = g.import_texture("smaa_out", target(w, h, F::Rgba8Unorm));
    // Last frame's Hi-Z pyramid (read by the cull before this frame builds its own) and last
    // frame's depth (TAA disocclusion test). Both persist across frames, hence imports.
    let hiz_prev = g.import_texture("hiz_prev", target(w, h, F::R32Float));
    // The current-frame Hi-Z pyramid is a persistent renderer texture (multi-mip storage),
    // declared import so the pool does not allocate a dead slot for it (F2-01).
    let hiz = g.import_texture("hiz", target(w, h, F::R32Float));
    let prev_depth = g.import_texture("prev_depth", target(w, h, F::Depth32Float));

    // Per-frame transients.
    // Cluster lists live in persistent renderer buffers, not a pool texture (F2-01):
    // declared as an imported buffer so no deadpool slot is allocated for them.
    let clusters = g.import_buffer(
        "vg_clusters",
        BufferDesc {
            size: ((w as u64) * (h as u64) * 4).max(4096),
            usage: wgpu::BufferUsages::STORAGE,
        },
    );
    let depth = g.create_texture("depth", target(w, h, F::Depth32Float));
    let normals = g.create_texture("normals", target(w, h, F::Rgba16Float));
    // (`hiz` is imported above, not a transient.)
    let ao = g.create_texture("ao", target(w, h, F::Rgba16Float));
    let mut hdr_desc = target(w, h, F::Rgba16Float);
    // Scene-copy for refraction (MAT-09) copies the opaque HDR via `copy_texture_to_texture`.
    hdr_desc.usage |= U::COPY_SRC;
    let hdr = g.create_texture("hdr_color", hdr_desc);

    g.add_pass("shadow_passes", |p| {
        p.write(shadow_maps);
    });
    g.add_pass("gi_update", |p| {
        p.write(gi);
    });
    // The cull reads last frame's Hi-Z (the current one is built later in normal_prepass_hiz).
    g.add_pass("cluster_vg_cull", |p| {
        p.read(hiz_prev).write_buf(clusters);
    });
    g.add_pass("normal_prepass_hiz", |p| {
        p.write(depth)
            .write(normals)
            .write(hiz)
            .write(material_surface);
    });
    // GTAO reads the normals only (raw, blur and upsample share the normal target).
    g.add_pass("gtao", |p| {
        p.read(normals).write(ao);
    });
    g.add_pass("vsm_screen_shadow", |p| {
        p.read(normals).read(shadow_maps).write(vsm_shadow);
    });
    // The lit passes read the scene bind group: clusters, AO, GI, VSM pages and VSM shadow.
    g.add_pass("forward", |p| {
        p.read_buf(clusters)
            .read(ao)
            .read(vsm_shadow)
            .read(gi)
            .read(shadow_maps)
            .read(depth)
            .write(hdr)
            // Forward MRT writes motion vectors every frame (spec F2-05).
            .write(taa_velocity)
            // Diffuse-only radiance and the reactive mask (spec F3-04).
            .write(diffuse)
            .write(reactive);
    });
    // Writes the visibility targets, then resolves them into HDR in the same pass.
    g.add_pass("vg_visibility_resolve", |p| {
        p.read_buf(clusters)
            .read(depth)
            .read(ao)
            .read(gi)
            .read(shadow_maps)
            .read(vsm_shadow)
            .read_write(vg_vis)
            .write(hdr);
    });
    // Transparent and additive draws use the scene bind group too.
    g.add_pass("transparent", |p| {
        p.read_buf(clusters)
            .read(depth)
            .read(ao)
            .read(gi)
            .read(shadow_maps)
            .read(vsm_shadow)
            .write(hdr)
            .write(taa_velocity)
            .write(diffuse)
            .write(reactive);
    });
    // The MSAA resolve and the particles draw into the HDR target (`hdr_view`).
    g.add_pass("msaa_resolve_particles", |p| {
        p.read(depth).write(hdr).write(reactive);
    });
    // Additive light scatter into HDR (LoadOp::Load on `hdr_view`).
    g.add_pass("scatter_light", |p| {
        p.read(depth).read_buf(clusters).read_write(hdr);
    });
    // Fog has no separate graph pass: it executes inside the post chain of the
    // `taa_tonemap_bloom_smaa` pass (its reads are declared there). The phantom
    // `fog` pass + `fog_scratch` transient were removed in F2-01.
    // TAA, bloom and tonemap read HDR; the velocity pass reads the depth and TAA reads last
    // frame's depth (`prev_depth`). The velocity, LDR and SMAA steps are intermediates of this
    // pass (written and read inside it, hence read_write).
    g.add_pass("taa_tonemap_bloom_smaa", |p| {
        p.read(hdr)
            .read(depth)
            .read(prev_depth)
            // The post chain inside this pass (SSR/SSS) samples the normal prepass
            // targets. Declaring the reads keeps the `normals` transient alive across
            // the forward pass, so the pool cannot alias its slot onto `hdr_color` —
            // without this, SSR/SSS read HDR colour where normals/depth were expected.
            .read(normals)
            .read(material_surface)
            // Post-chain lanes also sample GI irradiance (gi_reflect record), the VSM
            // pages (froxel fog inject) and read/write the reflection buffer — declare
            // them so lifetimes and the usage audit cover the whole post chain (F2-01).
            .read(gi)
            .read(shadow_maps)
            // SSS reads the diffuse-only target; TAA reads the reactive mask (F3-04).
            .read(diffuse)
            .read(reactive)
            .read_write(gi_reflect)
            .read_write(taa_velocity)
            .read_write(ldr)
            .read_write(smaa_out)
            .read_write(taa_history)
            .write(backbuffer);
    });
    // Copies this frame's depth to `prev_depth` for the next frame's TAA test. The copy target
    // is an import, so the pass is kept by its write.
    g.add_pass("frame_tail", |p| {
        p.read(depth).write(prev_depth).side_effects();
    });
    g
}

/// Human-readable report of the compiled frame for the given target size (passes, resources,
/// slots, culled passes and access changes). See [`crate::render_graph::CompiledGraph::report`].
pub fn frame_graph_report(width: u32, height: u32) -> String {
    frame_graph_report_with_features(width, height, FrameFeatures::default())
}

/// Like [`frame_graph_report`] with explicit features and aliasing savings.
pub fn frame_graph_report_with_features(
    width: u32,
    height: u32,
    features: FrameFeatures,
) -> String {
    let compiled = frame_graph_with_features(width, height, features)
        .compile()
        .expect("the frame graph is valid (checked by tests)");
    let logical = compiled.logical_transient_bytes();
    let mut out = compiled.report();
    let physical = compiled
        .slot_plan()
        .iter()
        .map(|e| {
            let bpp = e.desc.format.block_copy_size(None).unwrap_or(4);
            crate::memory_budget::texture_size_bytes(
                e.desc.width,
                e.desc.height,
                bpp,
                e.desc.mip_level_count.max(1),
            )
        })
        .sum::<u64>();
    let saved = logical.saturating_sub(physical);
    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\naliased_saved_bytes: {saved}\n"));
    out
}

/// Names of the frame's passes in execution order, taken from the compiled [`frame_graph`].
///
/// The renderer runs exactly these passes in exactly this order, so editing the graph changes
/// the frame. The order does not depend on the render size.
pub fn frame_pass_order() -> &'static [&'static str] {
    static ORDER: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ORDER.get_or_init(|| {
        let compiled = frame_graph(1, 1)
            .compile()
            .expect("the frame graph is valid (checked by tests)");
        compiled
            .order
            .iter()
            .map(|&pass| compiled.pass_name(pass))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The renderer's frame code: the dispatcher in `frame.rs` plus every `frame/*.rs` pass module.
    const FRAME_SOURCE: &str = concat!(
        include_str!("renderer/frame.rs"),
        include_str!("renderer/frame/post.rs"),
        include_str!("renderer/frame/shadows.rs"),
        include_str!("renderer/frame/vg.rs"),
    );

    #[test]
    fn every_declared_pass_has_an_implementation_in_the_renderer() {
        for name in frame_pass_order() {
            assert!(
                FRAME_SOURCE.contains(&format!("\"{name}\" =>")),
                "pass `{name}` is declared in frame_graph.rs but renderer/frame.rs does not run it"
            );
        }
    }

    #[test]
    fn execution_order_is_the_compiled_graph_order() {
        let compiled = frame_graph(1920, 1080).compile().unwrap();
        let declared: Vec<_> = compiled
            .order
            .iter()
            .map(|&p| compiled.pass_name(p))
            .collect();
        assert_eq!(declared, frame_pass_order());
        assert_eq!(declared.first(), Some(&"shadow_passes"));
        assert_eq!(declared.last(), Some(&"frame_tail"));
    }

    #[test]
    fn nothing_is_culled_and_slot_plan_is_valid() {
        let compiled = frame_graph(1920, 1080).compile().unwrap();
        assert!(
            compiled.culled.is_empty(),
            "culled passes: {:?}",
            compiled.culled
        );
        // Transients: vg_clusters, depth, normals, hiz, ao, hdr_color (the other frame targets are
        // imports). They overlap in time or differ in format, so today the plan needs one slot
        // each. A future format merge would lower this number.
        let transients = 6;
        assert!(compiled.slot_count <= transients);
        assert_eq!(
            compiled.physical.iter().flatten().count(),
            transients,
            "every transient gets a slot"
        );
    }

    #[test]
    fn the_frame_graph_declares_valid_usage_and_no_self_dependency() {
        // compile() checks usage flags, read-before-write and self-dependencies; this also
        // covers the in-place history update of the TAA pass.
        assert!(frame_graph(1280, 720).compile().is_ok());
        assert!(frame_graph_report(1280, 720).contains("taa_tonemap_bloom_smaa"));
    }

    #[test]
    fn dot_export_names_every_pass() {
        let graph = frame_graph(640, 360);
        let dot = graph.compile().unwrap().to_dot();
        for name in frame_pass_order() {
            assert!(dot.contains(name), "{name} missing from the DOT output");
        }
    }
}
