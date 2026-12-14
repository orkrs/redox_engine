//! Headless project validate / sample load for CI (EDT-B8 step 3).

use std::path::Path;

use redox_ecs::World;
use redox_editor_build::validate_project;
use redox_editor_core::project::ProjectContext;
use redox_editor_scene::{SceneDocument, register_scene_components};
use redox_reflect::TypeRegistry;

/// Validates a project directory; returns a process exit code.
pub fn validate_project_root(root: &Path) -> u8 {
    match validate_project(root) {
        Ok(report) => report.exit_code(),
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}

/// Opens the start scene and, when `frames > 0`, renders that many real
/// offscreen GPU frames through the editor's render host (F5-08); with
/// `screenshot` set, the last frame is written as PNG. Without a GPU adapter
/// the load-only result stands (with a loud note), unless
/// `REDOX_REQUIRE_GPU` is set — then a missing adapter fails the run.
pub fn run_sample(root: &Path, frames: u32, screenshot: Option<&Path>) -> u8 {
    if validate_project_root(root) != 0 {
        return 1;
    }
    let project = match ProjectContext::open(root) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("{err}");
            return 1;
        }
    };
    let Some(scene_path) = project.start_scene_path() else {
        eprintln!("project has no start_scene");
        return 1;
    };
    let assets = root.join(project.manifest().assets_root.as_str());
    let mut registry = TypeRegistry::new();
    register_scene_components(&mut registry);
    let mut world = World::new();
    match SceneDocument::open_with_assets(&scene_path, &registry, &mut world, Some(&assets)) {
        Ok((_doc, report)) => {
            if report
                .warnings
                .iter()
                .any(|w| matches!(w, redox_editor_scene::LoadWarning::MissingAsset { .. }))
            {
                return 1;
            }
        }
        Err(err) => {
            eprintln!("scene load failed: {err}");
            return 1;
        }
    }
    if frames > 0 {
        match render_sample_frames(&world, &assets, root, frames, screenshot) {
            Ok(()) => {}
            Err(err) => {
                if std::env::var_os("REDOX_REQUIRE_GPU").is_some() {
                    eprintln!("--run-sample GPU frames failed (REDOX_REQUIRE_GPU): {err}");
                    return 1;
                }
                eprintln!("note: --run-sample frames skipped: {err}");
            }
        }
    }
    0
}

/// Renders `frames` offscreen frames of the loaded scene (640x360) through
/// the editor render host; optionally writes the last frame as PNG.
fn render_sample_frames(
    world: &World,
    assets_root: &Path,
    project_root: &Path,
    frames: u32,
    screenshot: Option<&Path>,
) -> Result<(), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| format!("no GPU adapter: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features()
            & (wgpu::Features::PRIMITIVE_INDEX
                | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
                | wgpu::Features::TEXTURE_COMPRESSION_BC),
        required_limits: if adapter.get_info().backend == wgpu::Backend::Vulkan {
            redox_render::renderer::required_device_limits(&adapter.limits())
        } else {
            wgpu::Limits::default()
        },
        ..Default::default()
    }))
    .map_err(|e| format!("device request failed: {e}"))?;
    let mut host = crate::render_host::RenderHost::new(device, queue, &adapter, 640, 360);
    let camera = crate::cli::play_camera(world);
    for _ in 0..frames {
        let draws = crate::render_entities::collect_viewport_draws(world);
        host.render(
            &camera,
            &draws,
            None,
            redox_editor_viewport::ViewportShading::Lit,
            Some(assets_root),
            Some(project_root),
            Some(world),
        );
    }
    let _ = host.device().poll(wgpu::PollType::wait_indefinitely());
    if let Some(path) = screenshot {
        host.screenshot_to_png(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn sample_project_cli_path_exits_zero() {
        let root = std::env::temp_dir().join(format!("editor_sample_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = redox_editor_core::project::ProjectContext::create(
            &root,
            "Sample",
            redox_editor_core::project_template::ProjectTemplate::ThreeDStarter,
        );
        assert_eq!(run_sample(&root, 0, None), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
