//! Renderer creation for a window: instance, surface, adapter and device, then the shared construction.

use super::error::RendererError;
use super::*;

/// Upper bound requested for sampled textures per shader stage (reflection probes need 20+).
const SAMPLED_TEXTURES_CAP: u32 = 32;
/// Upper bound requested for storage buffers per shader stage.
const STORAGE_BUFFERS_CAP: u32 = 16;
/// Upper bound requested for storage textures per shader stage.
const STORAGE_TEXTURES_CAP: u32 = 8;

/// Device limits to request: the wgpu defaults, with per-stage limits raised toward
/// `cap` but never above what the adapter offers (spec F2-08).
pub fn required_device_limits(adapter: &wgpu::Limits) -> wgpu::Limits {
    let defaults = wgpu::Limits::default();
    wgpu::Limits {
        max_sampled_textures_per_shader_stage: raised(
            adapter.max_sampled_textures_per_shader_stage,
            defaults.max_sampled_textures_per_shader_stage,
            SAMPLED_TEXTURES_CAP,
        ),
        max_storage_buffers_per_shader_stage: raised(
            adapter.max_storage_buffers_per_shader_stage,
            defaults.max_storage_buffers_per_shader_stage,
            STORAGE_BUFFERS_CAP,
        ),
        max_storage_textures_per_shader_stage: raised(
            adapter.max_storage_textures_per_shader_stage,
            defaults.max_storage_textures_per_shader_stage,
            STORAGE_TEXTURES_CAP,
        ),
        max_bind_groups: raised(
            adapter.max_bind_groups,
            defaults.max_bind_groups,
            crate::matgraph_cache::GRAPH_BIND_GROUPS,
        ),
        ..defaults
    }
}

/// Outcome of negotiating device limits against an adapter (spec F2-08).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitReport {
    /// Sampled textures per shader stage granted by the negotiation.
    pub sampled_textures: u32,
    /// Whether the VG resolve pipeline layout (18 sampled) can be built.
    pub vg_resolve_ok: bool,
    /// Whether the main PBR pipeline layout (15 sampled) can be built.
    pub pbr_ok: bool,
    /// Human-readable diagnostics for every requirement that was not met.
    pub notes: Vec<String>,
}

/// Negotiates limits for any backend (not just Vulkan, spec F2-08): starts from
/// [`required_device_limits`] and reports which engine layouts the granted
/// limits cannot satisfy, so the caller can degrade (e.g. skip VG resolve)
/// instead of failing pipeline creation inside the frame.
pub fn negotiated_limits(adapter: &wgpu::Limits) -> (wgpu::Limits, LimitReport) {
    let limits = required_device_limits(adapter);
    let sampled = limits.max_sampled_textures_per_shader_stage;
    let storage_buffers = limits.max_storage_buffers_per_shader_stage;
    let mut notes = Vec::new();
    if sampled < 18 {
        notes.push(format!(
            "sampled textures per stage {sampled} < 18: VG resolve pipeline cannot be built"
        ));
    }
    if sampled < 15 {
        notes.push(format!(
            "sampled textures per stage {sampled} < 15: main PBR pipeline cannot be built"
        ));
    }
    if storage_buffers < 8 {
        notes.push(format!(
            "storage buffers per stage {storage_buffers} < 8: VG layouts are incomplete"
        ));
    }
    if storage_buffers < 5 {
        notes.push(format!(
            "storage buffers per stage {storage_buffers} < 5: PBR scene layout is incomplete"
        ));
    }
    (
        limits,
        LimitReport {
            sampled_textures: sampled,
            vg_resolve_ok: sampled >= 18,
            pbr_ok: sampled >= 15,
            notes,
        },
    )
}

/// WebGPU-default limits with the raised fields clamped down to the adapter —
/// the retry set when a negotiated request is rejected wholesale.
fn clamped_default_limits(adapter: &wgpu::Limits) -> wgpu::Limits {
    let mut limits = wgpu::Limits::default();
    limits.max_sampled_textures_per_shader_stage = limits
        .max_sampled_textures_per_shader_stage
        .min(adapter.max_sampled_textures_per_shader_stage);
    limits.max_storage_buffers_per_shader_stage = limits
        .max_storage_buffers_per_shader_stage
        .min(adapter.max_storage_buffers_per_shader_stage);
    limits.max_storage_textures_per_shader_stage = limits
        .max_storage_textures_per_shader_stage
        .min(adapter.max_storage_textures_per_shader_stage);
    limits.max_bind_groups = limits.max_bind_groups.min(adapter.max_bind_groups);
    limits
}

fn raised(adapter_value: u32, _default: u32, cap: u32) -> u32 {
    // Never request more than the adapter offers (spec F2-08): requesting the
    // WebGPU default on a weaker adapter fails device creation outright.
    adapter_value.min(cap)
}

impl Renderer {
    /// Initialises the entire rendering context.
    ///
    /// Panics with the error text if the renderer cannot be created; use
    /// [`Self::try_new`] to handle the failure instead.
    ///
    /// This is an `async` function because `wgpu` adapter and device requests
    /// are asynchronous. Wrap with `pollster::block_on` when calling from
    /// synchronous code.
    pub async fn new(window: Arc<Window>, present_mode: wgpu::PresentMode) -> Self {
        Self::try_new(window, present_mode)
            .await
            .unwrap_or_else(|e| panic!("renderer creation failed: {e}"))
    }

    /// Initialises the entire rendering context, returning [`RendererError`]
    /// when the surface, GPU adapter or device cannot be created.
    ///
    /// This is an `async` function because `wgpu` adapter and device requests
    /// are asynchronous. Wrap with `pollster::block_on` when calling from
    /// synchronous code.
    pub async fn try_new(
        window: Arc<Window>,
        present_mode: wgpu::PresentMode,
    ) -> Result<Self, RendererError> {
        let size = window.inner_size();

        // --- Instance ---
        let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
        instance_desc.backends = wgpu::Backends::all();
        let instance = wgpu::Instance::new(instance_desc);

        // --- Surface ---
        let surface = instance
            .create_surface(window)
            .map_err(|e| RendererError::Surface(e.to_string()))?;

        // --- Adapter ---
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|_| RendererError::NoAdapter)?;

        log::info!("Using adapter: {:?}", adapter.get_info().name);

        // --- Device & Queue ---
        let mut required_features = wgpu::Features::empty();
        if adapter.features().contains(wgpu::Features::PRIMITIVE_INDEX) {
            required_features |= wgpu::Features::PRIMITIVE_INDEX;
        }
        // Rgba16Float MSAA×2 needs adapter-specific format features (WebGPU baseline is ×1/×4 only).
        if adapter
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        {
            required_features |= wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        }
        required_features |= adapter.features() & crate::profiler::PROFILER_FEATURES;
        // Block-compressed (BC1-BC7) textures from KTX2 and Basis files.
        required_features |= adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC;
        // Lets pipelines be cached on disk between runs (Vulkan).
        required_features |= adapter.features() & wgpu::Features::PIPELINE_CACHE;
        // The VG traversal writes the instance slot into `first_instance` of its indirect draws.
        required_features |= adapter.features() & wgpu::Features::INDIRECT_FIRST_INSTANCE;
        // Counted indirect draws for VG (R2): the draw count stays on the GPU.
        required_features |= adapter.features() & wgpu::Features::MULTI_DRAW_INDIRECT_COUNT;
        let adapter_limits = adapter.limits();
        let (required_limits, limit_report) = negotiated_limits(&adapter_limits);
        for note in &limit_report.notes {
            log::warn!("device limits: {note}");
        }
        log::info!(
            "Device limits: sampled textures {}, storage buffers {}, storage textures {}",
            required_limits.max_sampled_textures_per_shader_stage,
            required_limits.max_storage_buffers_per_shader_stage,
            required_limits.max_storage_textures_per_shader_stage
        );
        let device_desc = wgpu::DeviceDescriptor {
            label: Some("redox_device"),
            required_features,
            required_limits,
            ..Default::default()
        };
        let (device, queue) = match adapter.request_device(&device_desc).await {
            Ok(pair) => pair,
            Err(e) => {
                let retry_limits = clamped_default_limits(&adapter_limits);
                log::warn!("negotiated limits rejected ({e}); retrying with clamped defaults");
                adapter
                    .request_device(&wgpu::DeviceDescriptor {
                        required_limits: retry_limits,
                        ..device_desc
                    })
                    .await
                    .map_err(|e| RendererError::Device(e.to_string()))?
            }
        };

        // --- Surface configuration ---
        let surface_caps = surface.get_capabilities(&adapter);
        let surface_format = surface_caps
            .formats
            .iter()
            .find(|f| f.is_srgb())
            .copied()
            .unwrap_or(surface_caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
        };

        Ok(Self::from_shared_device(
            device,
            queue,
            &adapter,
            Some(surface),
            config,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{negotiated_limits, required_device_limits};

    fn limits(
        sampled: u32,
        storage_buffers: u32,
        storage_textures: u32,
        bind_groups: u32,
    ) -> wgpu::Limits {
        wgpu::Limits {
            max_sampled_textures_per_shader_stage: sampled,
            max_storage_buffers_per_shader_stage: storage_buffers,
            max_storage_textures_per_shader_stage: storage_textures,
            max_bind_groups: bind_groups,
            ..wgpu::Limits::default()
        }
    }

    #[test]
    fn raised_never_exceeds_the_adapter() {
        let strong = limits(64, 64, 64, 64);
        let got = required_device_limits(&strong);
        assert_eq!(got.max_sampled_textures_per_shader_stage, 32);
        assert_eq!(got.max_storage_buffers_per_shader_stage, 16);
        assert_eq!(got.max_storage_textures_per_shader_stage, 8);
        assert_eq!(got.max_bind_groups, 5);

        let weak = limits(10, 3, 2, 4);
        let got = required_device_limits(&weak);
        assert_eq!(got.max_sampled_textures_per_shader_stage, 10);
        assert_eq!(got.max_storage_buffers_per_shader_stage, 3);
        assert_eq!(got.max_storage_textures_per_shader_stage, 2);
        assert_eq!(got.max_bind_groups, 4);

        let mid = limits(20, 16, 8, 8);
        let got = required_device_limits(&mid);
        assert_eq!(got.max_sampled_textures_per_shader_stage, 20);
    }

    #[test]
    fn report_flags_the_vg_threshold() {
        let (_, at16) = negotiated_limits(&limits(16, 16, 8, 8));
        assert!(!at16.vg_resolve_ok);
        assert!(at16.pbr_ok);
        assert!(at16.notes.iter().any(|n| n.contains("VG resolve")));

        let (_, at18) = negotiated_limits(&limits(18, 16, 8, 8));
        assert!(at18.vg_resolve_ok);
        assert!(at18.notes.is_empty());
    }
}
