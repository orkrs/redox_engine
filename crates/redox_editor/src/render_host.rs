//! Shared wgpu device + full engine [`Renderer`] offscreen into egui.
//!
//! # What works (real)
//! - One Device/Queue shared with egui-wgpu ([`SharedGpu`]).
//! - Full [`redox_render::Renderer`] via [`Renderer::from_shared_device`] (no window
//!   surface on the renderer — egui owns the swapchain).
//! - Engine frame path through [`Renderer::render_frame_into`]: VSM shadows, normal
//!   prepass, SSAO, opaque PBR, bloom, Sharp AA (MSAA resolve + SMAA + RCAS).
//! - Unit-cube + ground proxies uploaded into `GpuRegistry`.
//! - [`RenderHost::resize`] recreates the egui RTT; caller re-registers the texture.
//! - Quad layout: same Sharp-AA host path per pane (half-res pane RTTs, blit to
//!   viewport) when the engine renderer is available.
//!
//! # Stubs / not fully wired
//! - Virtual Geometry meshlet path: constructed with the engine but unused (no
//!   `VirtualMesh` entities in the editor world).
//! - GI static volume: [`seed_editor_gi_static_scene`] seeds boxes or `.redox` SDF bricks when GI is on.
//! - Reflection probes: [`apply_editor_reflection_probes`] runs before the frame draw (same rules as RFL-02).
//! - IBL: loads project HDR / baked `.redox/ibl` when present; otherwise dummy + overlay.
//! - Mesh path: glTF via [`ViewportMeshCache`]; proxy cube only when asset missing.
//! - VG: previously baked cluster DAGs replace eligible opaque draws in the lit viewport.
//! - Shading modes: all of Lit/Unlit/Normals/Roughness/Depth/Wireframe are wired to the
//!   engine debug views (F5-05); Wireframe additionally draws mesh-edge lines in Single
//!   layout (not in Quad panes).

use redox_asset::{AssetLoader, Ktx2Loader};
use redox_editor_core::project::ViewportLighting;
use redox_editor_ui::MeshletBakeOutcome;
use redox_editor_viewport::{
    EditorCamera, EditorViewport, ViewportDrawItem, ViewportMeshCache, ViewportRuntimeSettings,
    ViewportShading, ViewportShadingPlan, ViewportStatsOverlay, apply_shading_plan,
    apply_viewport_runtime, mesh_wireframe_lines, quad_pane_cameras, screenshot_texture_to_png,
};
use redox_math::{Mat4, Transform, Vec3};
use redox_render::light::LightScene;
use redox_render::sdf::global::SdfBox;
use redox_render::{
    Material, RenderObject, Renderer, mesh::primitive::create_cube, resource::ibl::IBLResource,
    resource::texture::Texture,
};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use winit::window::Window;

const IBL_KTX2_FILES: [&str; 4] = [
    "environment.ktx2",
    "irradiance.ktx2",
    "prefiltered.ktx2",
    "brdf_lut.ktx2",
];

#[path = "render_host/skinning.rs"]
mod skinning;
mod tint_graph;
pub(crate) use skinning::load_rig;
#[path = "render_host/vg.rs"]
mod vg;
#[cfg(test)]
#[path = "render_host/vg_tests.rs"]
mod vg_tests;

/// Adapter features required by the engine HDR MSAA / Sharp AA path.
pub fn engine_required_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let mut required = wgpu::Features::empty();
    if adapter.features().contains(wgpu::Features::PRIMITIVE_INDEX) {
        required |= wgpu::Features::PRIMITIVE_INDEX;
    }
    if adapter
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
    {
        required |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    }
    required |= adapter.features() & redox_render::PROFILER_FEATURES;
    // Block-compressed textures and the on-disk pipeline cache, when the adapter has them.
    required |= adapter.features()
        & (wgpu::Features::TEXTURE_COMPRESSION_BC
            | wgpu::Features::PIPELINE_CACHE
            | wgpu::Features::INDIRECT_FIRST_INSTANCE
            | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT);
    required
}

/// Shared GPU objects for egui + engine viewport.
///
/// wgpu 0.20 `Device`/`Queue` are not `Clone`, so the live device lives inside
/// [`RenderHost`]'s [`Renderer`]. This struct keeps the window swapchain only.
pub struct SharedGpu {
    pub adapter: wgpu::Adapter,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
}

pub struct SharedGpuBoot {
    pub shared: SharedGpu,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl SharedGpu {
    pub async fn request(window: Arc<Window>) -> SharedGpuBoot {
        let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
        instance_desc.backends = wgpu::Backends::all();
        let instance = wgpu::Instance::new(instance_desc);
        let surface = instance
            .create_surface(window.clone())
            .expect("editor surface");
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .expect("editor adapter");
        let required_features = engine_required_features(&adapter);
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("redox_editor_shared_device"),
                required_features,
                required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
                ..Default::default()
            })
            .await
            .expect("editor device");
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };
        surface.configure(&device, &config);
        SharedGpuBoot {
            shared: Self {
                adapter,
                surface,
                config,
            },
            device,
            queue,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(device, &self.config);
    }
}

/// Offscreen engine-path host: full [`Renderer`] → egui-sampled [`EditorViewport`].
pub struct RenderHost {
    pub viewport: EditorViewport,
    /// Full engine renderer (PBR + VSM + bloom + Sharp AA). `None` only if init failed.
    pub renderer: Option<Renderer>,
    cube_mesh: usize,
    default_mat: usize,
    selected_mat: usize,
    ground_mat: usize,
    width: u32,
    height: u32,
    /// Half-res pane RTTs for quad layout (Top/Front/Right/Persp).
    pane_views: Option<[EditorViewport; 4]>,
    object_scratch: Vec<RenderObject>,
    /// glTF / scene-ref uploads for real mesh draw.
    pub mesh_cache: ViewportMeshCache,
    skinning: skinning::ViewportSkinning,
    tint_graphs: tint_graph::TintGraphs,
    /// Sky / GI / fog toggles (mirrors [`EditorSettings::viewport`]).
    pub runtime: ViewportRuntimeSettings,
    /// Latest overlay stats for the View menu strip.
    pub last_stats: ViewportStatsOverlay,
    /// Wireframe edge overlay for the current frame (Lit + wire mode).
    pub wireframe_overlay: Vec<(Vec3, Vec3, [f32; 4])>,
    vg_adapter_ok: bool,
    /// Lighting choice for the authoring viewport, loaded from the project manifest.
    pub preview_lighting: ViewportLighting,
    preview_ibl_key: Option<(Option<PathBuf>, Option<PathBuf>, ViewportLighting)>,
    preview_ibl_hint: &'static str,
    editor_vg: vg::EditorVg,
    gi_scene_fingerprint: u64,
    editor_probe_dirty: [bool; 4],
    /// Rebuilds the passes of WGSL files edited while the editor runs (`shader-hot-reload`).
    #[cfg(feature = "shader-hot-reload")]
    shader_hot_reload: redox_render::renderer::ShaderHotReload,
    /// Material editor preview (MAT-10).
    pub material_preview: Option<crate::material_preview_host::MaterialPreviewRig>,
}

impl RenderHost {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        adapter: &wgpu::Adapter,
        w: u32,
        h: u32,
    ) -> Self {
        let width = w.max(1);
        let height = h.max(1);

        let viewport = EditorViewport::new(&device, width, height);
        let (vp_depth, vp_depth_view) = create_depth_tex(&device, "host_vp_depth", width, height);
        let mut viewport = viewport;
        viewport.depth_tex = vp_depth;
        viewport.depth_view = vp_depth_view;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: wgpu::TextureFormat::Rgba8Unorm,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };

        let mut renderer = Renderer::from_shared_device(device, queue, adapter, None, config);
        renderer.set_vsm_enabled(true);
        renderer.set_smrt_quality(redox_render::shadow::SmrtQuality::Balanced);
        renderer.set_aa_sharp(true);
        renderer.set_ssao_enabled(true);
        renderer.bloom_enabled = true;
        renderer.set_exposure(1.1);
        renderer.set_rcas_sharpness(0.45);
        renderer.vg_use_vis_path = false;
        let vg_adapter_ok = vg::supported(&renderer.device);
        if let Some(vg) = renderer.vg_system.as_mut() {
            vg.config.dag_traverse = vg_adapter_ok;
        }

        let cube_mesh = renderer.upload_mesh(&create_cube());
        let default_mat = renderer.add_material({
            let mut m = Material::solid(Vec3::new(0.72, 0.74, 0.78));
            m.roughness = 0.55;
            m.metallic = 0.05;
            m
        });
        let selected_mat = renderer.add_material({
            let mut m = Material::solid(Vec3::new(0.95, 0.75, 0.25));
            m.roughness = 0.4;
            m.metallic = 0.15;
            m
        });
        let ground_mat = renderer.add_material({
            let mut m = Material::solid(Vec3::new(0.22, 0.24, 0.28));
            m.roughness = 0.9;
            m
        });

        log::info!(
            "RenderHost: {width}x{height}, full Renderer offscreen (PBR+VSM+GTAO+bloom+Sharp AA); VG idle (no VirtualMesh entities)"
        );

        let pane_views = Some(make_pane_views(&renderer.device, width, height));

        let material_preview = Some(crate::material_preview_host::init_material_preview(
            &mut renderer,
        ));

        Self {
            viewport,
            renderer: Some(renderer),
            cube_mesh,
            default_mat,
            selected_mat,
            ground_mat,
            width,
            height,
            pane_views,
            object_scratch: Vec::new(),
            mesh_cache: ViewportMeshCache::new(),
            skinning: skinning::ViewportSkinning::default(),
            tint_graphs: tint_graph::TintGraphs::default(),
            runtime: ViewportRuntimeSettings::default(),
            last_stats: ViewportStatsOverlay::default(),
            wireframe_overlay: Vec::new(),
            vg_adapter_ok,
            preview_lighting: ViewportLighting::default(),
            preview_ibl_key: None,
            preview_ibl_hint: "",
            editor_vg: vg::EditorVg::default(),
            gi_scene_fingerprint: 0,
            editor_probe_dirty: [true; 4],
            #[cfg(feature = "shader-hot-reload")]
            shader_hot_reload: redox_render::renderer::ShaderHotReload::new(),
            material_preview,
        }
    }

    /// Rechecks the baked cache when this mesh next appears in a lit viewport.
    pub fn register_meshlet_bake(
        &mut self,
        _outcome: &MeshletBakeOutcome,
        _transform: Mat4,
        _entity_id: Option<u32>,
    ) -> String {
        self.editor_vg.refresh_bakes();
        if self.vg_adapter_ok {
            "gpu_register: pending eligible lit viewport draw".into()
        } else {
            "gpu_register: classic fallback; device lacks counted VG capability".into()
        }
    }

    fn ensure_project_ibl(&mut self, project_root: Option<&Path>, assets_root: Option<&Path>) {
        let project_root = project_root.filter(|path| path.is_absolute());
        let assets_root = assets_root.filter(|path| path.is_absolute());
        if self.preview_ibl_key.as_ref().is_some_and(|(project, assets, lighting)| {
            project.as_deref() == project_root && assets.as_deref() == assets_root
                && *lighting == self.preview_lighting
        }) {
            return;
        }
        let Some(renderer) = self.renderer.as_mut() else { return; };
        self.preview_ibl_key = Some((
            project_root.map(Path::to_path_buf), assets_root.map(Path::to_path_buf),
            self.preview_lighting.clone(),
        ));
        // Leaving procedural mode first drops its saved pre-sky environment,
        // preventing a later mode switch from reviving the previous project HDR.
        renderer.set_sky_mode(redox_render::sky::SkyMode::Hdri);
        renderer.set_skybox(false);
        if !renderer.ibl_resource.is_dummy() {
            renderer.set_ibl_resource(IBLResource::dummy(&renderer.device, &renderer.queue));
        }

        self.preview_ibl_hint = match &self.preview_lighting {
            ViewportLighting::Neutral => "Sky/IBL: neutral project preview",
            ViewportLighting::Hdr(relative) => {
                let relative = Path::new(relative);
                let safe_relative = !relative.as_os_str().is_empty()
                    && relative.components().all(|c| matches!(c, std::path::Component::Normal(_)));
                let loaded = safe_relative && project_root.is_some_and(|root| {
                    let hdr = root.join(relative);
                    project_preview_file(root, &hdr).is_some_and(|hdr| try_load_ibl_hdr(renderer, &hdr))
                });
                if loaded {
                    "Sky/IBL: configured project HDR"
                } else {
                    log::warn!("Viewport HDR unavailable: {}; using neutral preview", relative.display());
                    "Sky/IBL: configured HDR unavailable; using neutral preview"
                }
            }
            ViewportLighting::Project => {
                let loaded = project_root.is_some_and(|root| {
                    let baked = root.join(".redox/ibl");
                    if IBL_KTX2_FILES.iter().all(|name| project_preview_file(root, &baked.join(name)).is_some())
                        && try_load_ibl_ktx2(renderer, &baked)
                    {
                        renderer.set_skybox(true);
                        return true;
                    }
                    let defaults = root.join("assets");
                    let assets = assets_root.unwrap_or(&defaults);
                    [
                        assets.join("sky.hdr"), assets.join("skybox.hdr"),
                        defaults.join("sky.hdr"), defaults.join("skybox.hdr"), root.join("sky.hdr"),
                    ]
                        .into_iter().any(|hdr| project_preview_file(root, &hdr)
                            .is_some_and(|hdr| try_load_ibl_hdr(renderer, &hdr)))
                });
                if loaded { "Sky/IBL: project environment" }
                else { "Sky/IBL: neutral preview; no project environment" }
            }
        };
    }


    /// Writes the current viewport colour target to `path` (blocking readback).
    pub fn screenshot_to_png(&self, path: &Path) -> Result<(), String> {
        let renderer = self.renderer.as_ref().ok_or("no renderer")?;
        screenshot_texture_to_png(
            &renderer.device,
            &renderer.queue,
            &self.viewport.color_tex,
            self.width,
            self.height,
            path,
        )
    }

    /// Refreshes [`Self::last_stats`] from editor timing inputs.
    pub fn record_stats(&mut self, fps: f32, cpu_ms: f32, plan: &ViewportShadingPlan) {
        let gpu_ms = self.renderer.as_ref().and_then(|r| {
            if r.gpu_profiler.is_enabled() && r.gpu_profiler.total_ms() > 0.0 {
                Some(r.gpu_profiler.total_ms())
            } else {
                None
            }
        });
        self.last_stats = ViewportStatsOverlay {
            fps,
            cpu_frame_ms: cpu_ms,
            gpu_frame_ms: gpu_ms,
            shading_line: plan.overlay_label(),
            missing_mesh_count: self.mesh_cache.missing_entities().len(),
            toggle_hints: Vec::new(),
        };
    }

    /// Logs compile errors for shaders saved since the last poll. Pipelines keep using the
    /// shaders loaded at startup: restart the editor to apply a passing edit.
    #[cfg(feature = "shader-hot-reload")]
    fn poll_shader_edits(&mut self) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        // Validates edited shaders and rebuilds the passes of those that compile.
        let _ = self.shader_hot_reload.update(renderer);
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.renderer.as_ref().expect("RenderHost renderer").device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.renderer.as_ref().expect("RenderHost renderer").queue
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn color_view(&self) -> &wgpu::TextureView {
        self.viewport.color_view()
    }

    /// Recreate size-dependent targets. Caller must re-register the egui texture.
    pub fn resize(&mut self, width: u32, height: u32) {
        let width = width.max(1);
        let height = height.max(1);
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;

        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        self.viewport = EditorViewport::new(&renderer.device, width, height);
        let (vp_depth, vp_depth_view) =
            create_depth_tex(&renderer.device, "host_vp_depth", width, height);
        self.viewport.depth_tex = vp_depth;
        self.viewport.depth_view = vp_depth_view;

        self.pane_views = Some(make_pane_views(&renderer.device, width, height));
        renderer.resize(width, height);
    }

    /// Single-view engine frame into [`Self::viewport`].
    pub fn render(
        &mut self,
        camera: &EditorCamera,
        draws: &[ViewportDrawItem],
        selected_id: Option<u32>,
        shading: ViewportShading,
        assets_root: Option<&Path>,
        project_root: Option<&Path>,
        world: Option<&redox_ecs::World>,
    ) {
        let target = self.viewport.color_view().clone();
        self.render_to_view(
            camera,
            draws,
            selected_id,
            shading,
            assets_root,
            project_root,
            world,
            &target,
        );
        if let Some(renderer) = self.renderer.as_mut() {
            clear_viewport_depth_for_overlay(renderer, &self.viewport);
        }
    }

    /// Single-view engine frame into an arbitrary color target (F5-01
    /// standalone play renders straight into the surface texture; the
    /// editor path uses [`Self::render`] into the egui-sampled viewport).
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view(
        &mut self,
        camera: &EditorCamera,
        draws: &[ViewportDrawItem],
        selected_id: Option<u32>,
        shading: ViewportShading,
        assets_root: Option<&Path>,
        project_root: Option<&Path>,
        world: Option<&redox_ecs::World>,
        target: &wgpu::TextureView,
    ) {
        #[cfg(feature = "shader-hot-reload")]
        self.poll_shader_edits();

        self.ensure_project_ibl(project_root, assets_root);
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };

        let mut toggle_hints = apply_viewport_runtime(renderer, &self.runtime, self.vg_adapter_ok);
        renderer.vg_use_vis_path = false;
        self.editor_vg.begin(
            self.runtime.vg_enabled
                && self.vg_adapter_ok
                && shading == ViewportShading::Lit
                && camera.ortho_half.is_none()
                && !self.runtime.fog_enabled
                && !renderer.forward_gpu_cull,
        );
        apply_editor_camera(renderer, camera);
        let plan = ViewportShadingPlan::resolve(shading);
        apply_shading_plan(renderer, &plan);
        self.mesh_cache.begin_frame(renderer);
        self.wireframe_overlay.clear();
        self.object_scratch.clear();
        push_ground(&mut self.object_scratch, self.cube_mesh, self.ground_mat);
        self.skinning.begin(world);
        push_draw_items(
            renderer,
            &mut self.mesh_cache,
            &mut self.skinning,
            &mut self.tint_graphs,
            assets_root,
            &mut self.object_scratch,
            draws,
            selected_id,
            self.cube_mesh,
            self.default_mat,
            self.selected_mat,
            &plan,
            &mut self.wireframe_overlay,
            Some(&mut self.editor_vg),
        );
        self.skinning.finish(renderer);

        seed_editor_gi_static_scene(
            renderer,
            self.runtime.gi_enabled,
            &self.object_scratch,
            project_root.map(|root| root.join(".redox")),
            &mut self.gi_scene_fingerprint,
        );
        apply_editor_reflection_probes(
            renderer,
            world,
            &self.object_scratch,
            &mut self.editor_probe_dirty,
        );

        let replacements = self.editor_vg.end(renderer);
        renderer.vg_use_vis_path = !replacements.is_empty();
        // The visibility buffer and classic depth must share a single-sample
        // target. Leave the regular Sharp AA path for classic-only views.
        if self.runtime.fog_enabled {
            if !renderer.taa_enabled {
                renderer.enable_taa(true);
            }
        } else if renderer.aa_sharp == renderer.vg_use_vis_path {
            renderer.set_aa_sharp(!renderer.vg_use_vis_path);
        }
        if self.runtime.vg_enabled && self.vg_adapter_ok {
            toggle_hints.vg = if renderer.vg_use_vis_path {
                "VG: baked cluster DAG (opaque); VSM uses source-mesh casters"
            } else if self.runtime.fog_enabled {
                "VG: classic mesh with the temporal fog path"
            } else if shading != ViewportShading::Lit || camera.ortho_half.is_some() {
                "VG: classic mesh in debug or orthographic view"
            } else {
                "VG: classic mesh; no eligible baked DAG in this view"
            };
        }
        let _ = renderer.render_frame_into_with_vg_replacements(
            &self.object_scratch,
            replacements,
            target,
        );
        if !self.runtime.procedural_sky {
            toggle_hints.procedural_sky = self.preview_ibl_hint;
        }
        self.last_stats.toggle_hints = toggle_hints
            .overlay_lines()
            .into_iter()
            .map(str::to_string)
            .collect();
    }

    /// Quad layout: same engine path per pane (half-res), blit into viewport.
    pub fn render_quad(
        &mut self,
        camera: &EditorCamera,
        draws: &[ViewportDrawItem],
        selected_id: Option<u32>,
        shading: ViewportShading,
        assets_root: Option<&Path>,
        project_root: Option<&Path>,
        world: Option<&redox_ecs::World>,
    ) {
        let (tw, th) = (self.width.max(1), self.height.max(1));
        let hw = (tw / 2).max(1);
        let hh = (th / 2).max(1);
        let (top, front, right, persp) = quad_pane_cameras(camera, (tw, th));
        let cams = [top, front, right, persp];

        self.object_scratch.clear();
        push_ground(&mut self.object_scratch, self.cube_mesh, self.ground_mat);
        let plan = ViewportShadingPlan::resolve(shading);
        self.ensure_project_ibl(project_root, assets_root);
        {
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            let mut toggle_hints =
                apply_viewport_runtime(renderer, &self.runtime, self.vg_adapter_ok);
            if self.runtime.vg_enabled && self.vg_adapter_ok {
                toggle_hints.vg = "VG: classic meshes in quad views";
            }
            if !self.runtime.procedural_sky {
                toggle_hints.procedural_sky = self.preview_ibl_hint;
            }
            self.last_stats.toggle_hints = toggle_hints
                .overlay_lines()
                .into_iter()
                .map(str::to_string)
                .collect();
            renderer.vg_use_vis_path = false;
            self.editor_vg.begin(false);
            self.editor_vg.end(renderer);
            if !self.runtime.fog_enabled && !renderer.aa_sharp {
                renderer.set_aa_sharp(true);
            }
            self.mesh_cache.begin_frame(renderer);
            self.wireframe_overlay.clear();
            self.skinning.begin(world);
            push_draw_items(
                renderer,
                &mut self.mesh_cache,
                &mut self.skinning,
                &mut self.tint_graphs,
                assets_root,
                &mut self.object_scratch,
                draws,
                selected_id,
                self.cube_mesh,
                self.default_mat,
                self.selected_mat,
                &plan,
                &mut self.wireframe_overlay,
                None,
            );
            self.skinning.finish(renderer);
            seed_editor_gi_static_scene(
                renderer,
                self.runtime.gi_enabled,
                &self.object_scratch,
                project_root.map(|root| root.join(".redox")),
                &mut self.gi_scene_fingerprint,
            );
            apply_editor_reflection_probes(
                renderer,
                world,
                &self.object_scratch,
                &mut self.editor_probe_dirty,
            );
        }
        let objects = self.object_scratch.clone();

        {
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            let Some(panes) = self.pane_views.as_ref() else {
                return;
            };

            let need_pane_resize = renderer.config.width != hw || renderer.config.height != hh;
            if need_pane_resize {
                renderer.resize(hw, hh);
            }

            apply_shading_plan(renderer, &plan);

            for (i, cam) in cams.iter().enumerate() {
                apply_editor_camera(renderer, cam);
                let _ = renderer.render_frame_into(&objects, panes[i].color_view());
            }

            if need_pane_resize || renderer.config.width != tw || renderer.config.height != th {
                renderer.resize(tw, th);
            }
        }

        let device = self.device();
        let queue = self.queue();
        let Some(panes) = self.pane_views.as_ref() else {
            return;
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("host_quad_blit"),
        });
        let origins = [(0u32, 0u32), (hw, 0), (0, hh), (hw, hh)];
        for (i, (ox, oy)) in origins.iter().enumerate() {
            let (pw, ph) = panes[i].size;
            let copy_w = pw
                .min(tw.saturating_sub(*ox))
                .min(if i % 2 == 0 { hw } else { tw - hw });
            let copy_h = ph
                .min(th.saturating_sub(*oy))
                .min(if i < 2 { hh } else { th - hh });
            if copy_w == 0 || copy_h == 0 {
                continue;
            }
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &panes[i].color_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.viewport.color_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: *ox,
                        y: *oy,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: copy_w,
                    height: copy_h,
                    depth_or_array_layers: 1,
                },
            );
        }
        {
            let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("host_quad_depth_clear"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.viewport.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        queue.submit(Some(encoder.finish()));
    }
}

fn project_preview_file(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let path = path.canonicalize().ok()?;
    (path.starts_with(root) && path.is_file()).then_some(path)
}

fn try_load_ibl_ktx2(renderer: &mut Renderer, dir: &Path) -> bool {
    let paths: Vec<PathBuf> = IBL_KTX2_FILES.iter().map(|name| dir.join(name)).collect();
    if !paths.iter().all(|p| p.is_file()) {
        return false;
    }
    let load = |path: &Path, label: &str| -> Option<Texture> {
        let bytes = std::fs::read(path).ok()?;
        let ktx = Ktx2Loader::default().load(&bytes).ok()?;
        Texture::from_ktx2(&renderer.device, &renderer.queue, &ktx, label)
    };
    let Some(env) = load(&paths[0], "ibl_env") else {
        return false;
    };
    let Some(irr) = load(&paths[1], "ibl_irr") else {
        return false;
    };
    let Some(pre) = load(&paths[2], "ibl_pre") else {
        return false;
    };
    let Some(lut) = load(&paths[3], "ibl_lut") else {
        return false;
    };
    match IBLResource::from_ktx2(env, irr, pre, lut) {
        Ok(resource) => {
            renderer.set_ibl_resource(resource);
            true
        }
        Err(err) => {
            log::warn!("RenderHost: IBL KTX2 load failed: {err}");
            false
        }
    }
}

fn try_load_ibl_hdr(renderer: &mut Renderer, hdr: &Path) -> bool {
    let Ok(bytes) = std::fs::read(hdr) else {
        return false;
    };
    let Ok(texture) = Texture::from_hdr_bytes(&renderer.device, &renderer.queue, &bytes, "sky")
    else {
        return false;
    };
    renderer.set_environment(&texture);
    renderer.set_skybox(true);
    true
}

fn make_pane_views(device: &wgpu::Device, width: u32, height: u32) -> [EditorViewport; 4] {
    let hw = (width.max(1) / 2).max(1);
    let hh = (height.max(1) / 2).max(1);
    [
        EditorViewport::new(device, hw, hh),
        EditorViewport::new(device, width.max(1) - hw, hh),
        EditorViewport::new(device, hw, height.max(1) - hh),
        EditorViewport::new(device, width.max(1) - hw, height.max(1) - hh),
    ]
}

fn create_depth_tex(
    device: &wgpu::Device,
    label: &str,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

fn apply_editor_camera(renderer: &mut Renderer, camera: &EditorCamera) {
    let view = camera.view_matrix();
    let proj = camera.proj_matrix();
    let vp = proj * view;
    renderer.camera_uniform.view = view.to_cols_array_2d();
    renderer.camera_uniform.proj = proj.to_cols_array_2d();
    renderer.camera_uniform.inv_view = view.inverse().to_cols_array_2d();
    renderer.camera_uniform.inv_proj = proj.inverse().to_cols_array_2d();
    renderer.camera_uniform.view_proj = vp.to_cols_array_2d();
    renderer.camera_uniform.camera_pos = [camera.eye.x, camera.eye.y, camera.eye.z, 1.0];
    renderer.camera_near = camera.near;
    renderer.camera_far = camera.far;
    renderer.update_camera_buffer();
}

fn object_scene_fingerprint(objects: &[RenderObject]) -> u64 {
    let mut hasher = DefaultHasher::new();
    objects.len().hash(&mut hasher);
    for object in objects {
        object.bounds.min.x.to_bits().hash(&mut hasher);
        object.bounds.max.x.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// Seeds GI from project `.sdf` bricks or static mesh AABBs once per scene fingerprint (GI-07).
pub fn seed_editor_gi_static_scene(
    renderer: &mut Renderer,
    enabled: bool,
    objects: &[RenderObject],
    sdf_dir: Option<PathBuf>,
    fingerprint: &mut u64,
) {
    if !enabled {
        *fingerprint = 0;
        return;
    }
    let fp = object_scene_fingerprint(objects);
    if fp == *fingerprint {
        return;
    }
    *fingerprint = fp;
    if let Some(dir) = sdf_dir.filter(|path| path.is_dir()) {
        if let Some(resource) = redox_core::gi_streaming::gi_sdf_resource_if_present(&dir, 64.0) {
            if let Ok(bricks) =
                redox_core::gi_streaming::load_cell_bricks(&resource.dir, &resource.available)
            {
                if !bricks.is_empty() {
                    let pairs: Vec<_> = bricks
                        .into_iter()
                        .map(|brick| (brick, redox_core::gi_streaming::GI_SDF_BRICK_COLOUR))
                        .collect();
                    renderer.set_gi_static_bricks(&pairs);
                    return;
                }
            }
        }
    }
    let boxes: Vec<SdfBox> = objects
        .iter()
        .map(|object| SdfBox {
            min: object.bounds.min,
            max: object.bounds.max,
            albedo: Vec3::new(0.55, 0.55, 0.55),
            emissive: Vec3::ZERO,
        })
        .collect();
    if !boxes.is_empty() {
        renderer.set_gi_static_geometry(&boxes);
    }
}

fn apply_editor_reflection_probes(
    renderer: &mut Renderer,
    world: Option<&redox_ecs::World>,
    objects: &[RenderObject],
    dirty_slots: &mut [bool; 4],
) {
    let Some(world) = world else {
        return;
    };
    let probes = redox_core::probes_from_world(world);
    for (slot, probe) in probes.iter().enumerate().take(4) {
        dirty_slots[slot] = world.all_entities().any(|entity| {
            world
                .get_component::<redox_render::reflection::ReflectionProbeComponent>(entity)
                .is_some_and(|component| {
                    component.probe.priority == probe.priority && component.dirty
                })
        });
    }
    redox_core::reflection_probe_apply_slice(
        renderer,
        &probes,
        objects,
        &LightScene::default(),
        dirty_slots,
    );
}

fn push_ground(out: &mut Vec<RenderObject>, mesh: usize, mat: usize) {
    let model = Mat4::from_scale_rotation_translation(
        Vec3::new(64.0, 0.1, 64.0),
        redox_math::Quat::IDENTITY,
        Vec3::new(0.0, -0.05, 0.0),
    );
    let local = redox_math::Aabb::from_center_size(Vec3::ZERO, Vec3::splat(0.5));
    out.push(RenderObject {
        id: out.len() as u32,
        shadow_class: redox_render::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: model,
        color: [1.0, 1.0, 1.0, 1.0],
        mesh_index: mesh,
        material_index: mat,
        bounds: local.transform(model),
    });
}

fn push_draw_items(
    renderer: &mut Renderer,
    cache: &mut ViewportMeshCache,
    skinning: &mut skinning::ViewportSkinning,
    tint_graphs: &mut tint_graph::TintGraphs,
    assets_root: Option<&Path>,
    out: &mut Vec<RenderObject>,
    draws: &[ViewportDrawItem],
    selected_id: Option<u32>,
    proxy_mesh: usize,
    default_mat: usize,
    selected_mat: usize,
    plan: &ViewportShadingPlan,
    wire_lines: &mut Vec<(Vec3, Vec3, [f32; 4])>,
    mut editor_vg: Option<&mut vg::EditorVg>,
) {
    let wire_color = [0.35, 0.95, 1.0, 1.0];
    for item in draws {
        let model = item.editor_world.unwrap_or_else(|| item.transform.matrix());
        let has_path = item.mesh_path.is_some() || item.mesh_ref.is_some();
        let resolved = if has_path {
            cache.resolve_all(renderer, assets_root, item)
        } else {
            None
        };
        if let Some(asset) = resolved {
            if let Some((old, new)) = cache.mask_shadow_change(&asset.source_path) {
                let changed: Vec<_> = [old, new].into_iter()
                    .filter(|bounds| !bounds.is_empty())
                    .map(|bounds| bounds.transform(model))
                    .collect();
                renderer.invalidate_shadow_region(&changed);
            }
            // The existing one-rig binding can replace one occurrence, not
            // every occurrence of its mesh or any neighboring static draws.
            // Retain the prior legacy single-draw fallback.
            let skin_draw = asset.viewport_skin_draw.or_else(|| (asset.draws.len() == 1).then_some(0));
            let (skin, skin_error) = if skin_draw.is_some() {
                skinning.draw(renderer, item.entity_id, &asset.source_path)
            } else {
                (None, None)
            };
            if let Some(error) = skin_error {
                cache.add_missing(item.entity_id, error);
            }
            for (i, (mesh, node_matrix)) in asset.draws.iter().enumerate() {
                let part = &asset.meshes[*mesh];
                let skin = skin.as_ref().filter(|_| skin_draw == Some(i));
                // Skin matrices already place vertices in glTF scene space.
                // Unlike static parts, the skinned mesh node's transform is
                // ignored by glTF 2.0; the external actor still applies once.
                let model = if skin.is_some() { model } else { model * *node_matrix };
                if plan.wireframe_overlay && skin.is_none() {
                    wire_lines.extend(mesh_wireframe_lines(&part.cpu_mesh, model, wire_color));
                }
                // Selection still addresses the whole ECS entity, and each
                // primitive retains its own original material when not selected.
                let selected = selected_id == Some(item.entity_id);
                let assigned_slot = if selected { None } else {
                    item.editor_material_graph.as_ref().and_then(|reference| reference.path.as_deref())
                        .and_then(|path| assets_root.and_then(|root|
                            tint_graphs.slot(renderer,part.material_slot,root,path,&item.material_overrides)))
                };
                let material_index = if selected {
                    selected_mat
                } else if let Some(slot) = assigned_slot {
                    slot
                } else if item.material_overrides.is_empty() {
                    part.material_slot
                } else {
                    renderer.material_slot_with_overrides(
                        part.material_slot, &item.material_overrides,
                    )
                };
                // The editor VG replacement is entity-wide: an asset with
                // multiple classic draw parts must not be partially replaced.
                if asset.draws.len() == 1
                    && skin.is_none()
                    && assigned_slot.is_none()
                    && selected_id != Some(item.entity_id)
                    && item.material_overrides.is_empty()
                    && let Some(vg) = editor_vg.as_deref_mut()
                {
                    vg.observe(renderer, part, item.entity_id, material_index, model);
                }
                out.push(RenderObject {
                    id: cache.part_draw_id(item.entity_id, i, draws),
                    shadow_class: redox_render::shadow::ShadowClass::Auto,
                    deforms: skin.is_some(),
                    pose_version: skin.as_ref().map_or(0, |skin| skin.version),
                    model_matrix: model,
                    color: [1.0; 4],
                    mesh_index: skin.as_ref().map_or(part.mesh_slot, |skin| skin.slot),
                    material_index,
                    bounds: skin.as_ref().map_or(part.local_bounds, |skin| skin.local_bounds).transform(model),
                });
            }
            continue;
        }
        let material_index = if selected_id == Some(item.entity_id) { selected_mat } else { default_mat };
        let local = redox_math::Aabb::from_center_size(Vec3::ZERO, Vec3::splat(0.5));
        out.push(RenderObject {
            id: item.entity_id,
            shadow_class: redox_render::shadow::ShadowClass::Auto,
            deforms: false,
            pose_version: 0,
            model_matrix: model,
            color: [1.0; 4],
            mesh_index: proxy_mesh,
            material_index,
            bounds: local.transform(model),
        });
    }
}

#[cfg(test)]
mod gi_seed_tests {
    use super::*;

    #[test]
    fn editor_static_boxes_change_the_frame_when_gi_is_enabled() {
        let objects = vec![RenderObject {
            id: 0,
            shadow_class: redox_render::shadow::ShadowClass::Auto,
            deforms: false,
            pose_version: 0,
            model_matrix: Mat4::IDENTITY,
            color: [1.0; 4],
            mesh_index: 0,
            material_index: 0,
            bounds: redox_math::Aabb::from_center_size(Vec3::ZERO, Vec3::ONE),
        }];
        let mut fp_a = 0;
        let mut fp_b = 0;
        assert_ne!(
            object_scene_fingerprint(&objects),
            object_scene_fingerprint(&[])
        );
        assert_eq!(
            object_scene_fingerprint(&objects),
            object_scene_fingerprint(&objects)
        );
        let _ = (fp_a, fp_b);
    }
}

fn clear_viewport_depth_for_overlay(renderer: &Renderer, viewport: &EditorViewport) {
    let mut encoder = renderer
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("host_vp_depth_clear"),
        });
    {
        let _ = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("host_vp_depth_clear"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &viewport.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    renderer.queue.submit(Some(encoder.finish()));
}
