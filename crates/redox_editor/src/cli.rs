//! Command line parsing and the headless `--bake` mode.

pub(crate) const DEFAULT_WORLD_ROOT: &str = "worlds/arena";

pub(crate) const HELP_TEXT: &str = "RedOx Studio Editor\n  --help                  Show this help\n  --bake                  Bake meshlets + SDF and write a report (headless, then exit)\n  --play <project> [--frames N] [--seconds S]  Standalone PIE play: windowed, or --frames N headless rendered frames (scene file is never written)\n  --bench <project> --frames N --out FILE   Write benchmark JSON (headless)\n  --world <path>          World root (default worlds/arena)\n  --validate-project <root>  Validate project.ron, assets and start scene; exit 0 on success\n  --run-sample <root> [--frames N] [--screenshot FILE]  Validate and load the start scene; --frames renders real offscreen GPU frames";

/// Parsed command line. `--world <path>` selects the world root.
#[derive(Debug)]
pub(crate) struct CliArgs {
    pub(crate) help: bool,
    pub(crate) bake: bool,
    /// Project directory for `--play` standalone host.
    pub(crate) play_project: Option<String>,
    /// Benchmark project path.
    pub(crate) bench_project: Option<String>,
    /// Frames to record for `--bench`.
    pub(crate) bench_frames: u32,
    /// Output path for `--bench`.
    pub(crate) bench_out: Option<String>,
    pub(crate) world_root: String,
    pub(crate) validate_project: Option<String>,
    pub(crate) run_sample: Option<String>,
    pub(crate) sample_frames: u32,
    /// Max wall-clock seconds for a windowed `--play` session (0 = until the
    /// window is closed).
    pub(crate) play_seconds: f64,
    /// PNG output for `--run-sample --screenshot`.
    pub(crate) screenshot: Option<String>,
}

pub(crate) fn parse_cli(args: &[String]) -> Result<CliArgs, String> {
    let mut cli = CliArgs {
        help: false,
        bake: false,
        play_project: None,
        bench_project: None,
        bench_frames: 120,
        bench_out: None,
        world_root: DEFAULT_WORLD_ROOT.to_string(),
        validate_project: None,
        run_sample: None,
        sample_frames: 0,
        play_seconds: 0.0,
        screenshot: None,
    };
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--help" | "-h" => cli.help = true,
            "--bake" => cli.bake = true,
            "--play" => {
                cli.play_project = Some(
                    iter.next()
                        .ok_or_else(|| "--play requires a project path".to_string())?
                        .clone(),
                );
            }
            "--bench" => {
                cli.bench_project = Some(
                    iter.next()
                        .ok_or_else(|| "--bench requires a project path".to_string())?
                        .clone(),
                );
            }
            "--frames" => {
                // One shared count: --bench, --run-sample and headless
                // --play all consume it (previously a second arm made
                // sample_frames unreachable).
                let text = iter
                    .next()
                    .ok_or_else(|| "--frames requires a number".to_string())?;
                let frames: u32 = text
                    .parse()
                    .map_err(|_| format!("invalid --frames value: {text}"))?;
                cli.bench_frames = frames;
                cli.sample_frames = frames;
            }
            "--seconds" => {
                let text = iter
                    .next()
                    .ok_or_else(|| "--seconds requires a number".to_string())?;
                cli.play_seconds = text
                    .parse()
                    .map_err(|_| format!("invalid --seconds value: {text}"))?;
            }
            "--screenshot" => {
                cli.screenshot = Some(
                    iter.next()
                        .ok_or_else(|| "--screenshot requires a path".to_string())?
                        .clone(),
                );
            }
            "--out" => {
                cli.bench_out = Some(
                    iter.next()
                        .ok_or_else(|| "--out requires a path".to_string())?
                        .clone(),
                );
            }
            "--world" => {
                cli.world_root = iter
                    .next()
                    .ok_or_else(|| "--world requires a path".to_string())?
                    .clone();
            }
            "--validate-project" => {
                cli.validate_project = Some(
                    iter.next()
                        .ok_or_else(|| "--validate-project requires a path".to_string())?
                        .clone(),
                );
            }
            "--run-sample" => {
                cli.run_sample = Some(
                    iter.next()
                        .ok_or_else(|| "--run-sample requires a path".to_string())?
                        .clone(),
                );
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(cli)
}

/// Headless bake: meshlet cache, SDF field and the OFPA scan report. No window or GPU.
pub(crate) fn run_bake(world_root: &str) -> Result<(), String> {
    let mut packager = redox_editor_ui::packager::PackagerPanel::new(world_root);
    let steps: [(&str, Result<String, anyhow::Error>); 3] = [
        ("meshlets", packager.bake_meshlets()),
        ("sdf", packager.bake_sdf()),
        ("report", packager.write_bake_report()),
    ];
    let mut failed = false;
    for (name, result) in steps {
        match result {
            Ok(msg) => println!("[bake:{name}] {msg}"),
            Err(e) => {
                eprintln!("[bake:{name}] FAILED: {e:#}");
                failed = true;
            }
        }
    }
    if failed {
        Err("one or more bake steps failed".to_string())
    } else {
        Ok(())
    }
}

/// Standalone PIE player (F5-01): loads the project's start scene into a
/// PIE sandbox, renders frames (windowed, or `--frames N` headless
/// offscreen), then stops PIE. The scene file on disk is never written —
/// PIE snapshot/restore keeps the in-memory world isolated (same machinery
/// as in-editor PIE).
///
/// Honest scope: the tick advances StateTree agents (the editor has no
/// general gameplay dispatcher); rendering is the full engine path.
pub(crate) fn run_play_host(project: &str, frames: u32, seconds: f64) -> Result<(), String> {
    use redox_editor_core::pie_settings::PieSettings;
    use redox_editor_core::project::ProjectContext;
    use redox_editor_debugger::{PieSceneLoad, PieSession, prepare_pie_world};
    use redox_reflect::TypeRegistry;
    use std::path::Path;

    let root = Path::new(project);
    if !root.is_dir() {
        return Err(format!("{} is not a project directory", root.display()));
    }
    let project_ctx =
        ProjectContext::open_read_only(root).map_err(|e| format!("project open failed: {e}"))?;
    let assets_root = root.join(project_ctx.manifest().assets_root.as_str());

    let mut registry = TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut world = redox_ecs::World::new();

    let mut settings = PieSettings::try_load_project_overrides(root)?;
    if settings.start_scene.is_none()
        && let Some(scene_path) = project_ctx.start_scene_path()
    {
        settings.start_scene = scene_path
            .strip_prefix(root)
            .ok()
            .map(|rel| rel.display().to_string());
    }
    let (_args, load) = prepare_pie_world(&settings, Some(root), &registry, &mut world);
    match load {
        PieSceneLoad::Loaded => {}
        PieSceneLoad::Skipped => {
            return Err("project has no start scene to play".to_string());
        }
        PieSceneLoad::Failed(message) => {
            return Err(format!("start scene load failed: {message}"));
        }
    }

    let mut pie = PieSession::new();
    pie.start(&world, &registry);
    let result = if frames > 0 {
        play_headless_frames(&mut pie, &mut world, &registry, &assets_root, root, frames)
    } else {
        let (returned_pie, returned_world, returned_registry, windowed) =
            play_windowed(pie, world, registry, &assets_root, root, seconds);
        pie = returned_pie;
        world = returned_world;
        registry = returned_registry;
        windowed
    };
    let played = pie.frame_count;
    pie.stop(&mut world, &registry);
    result?;
    println!(
        "[play] finished {} after {} PIE frames (scene file untouched)",
        root.display(),
        played
    );
    Ok(())
}

/// One PIE tick: advance every StateTree agent by a fixed 1/60 step.
fn tick_gameplay(world: &mut redox_ecs::World, _registry: &redox_reflect::TypeRegistry) {
    let agents: Vec<redox_ecs::Entity> = world
        .query::<(redox_ecs::Entity, &redox_gameplay::StateTreeComponent)>()
        .iter(world)
        .map(|(e, _)| e)
        .collect();
    for agent in agents {
        if let Some(component) =
            world.get_component_mut::<redox_gameplay::StateTreeComponent>(agent)
        {
            component.tick_with_distance(0.0, 1.0 / 60.0);
        }
    }
}

/// Camera framing the loaded scene's transforms for standalone play.
pub(crate) fn play_camera(world: &redox_ecs::World) -> redox_editor_viewport::EditorCamera {
    let mut camera = redox_editor_viewport::EditorCamera::default();
    let points: Vec<redox_math::Vec3> = world
        .query::<&redox_math::Transform>()
        .iter(world)
        .map(|t| t.translation)
        .collect();
    if !points.is_empty() {
        let mut min = points[0];
        let mut max = points[0];
        for p in &points {
            min = min.min(*p);
            max = max.max(*p);
        }
        let center = (min + max) * 0.5;
        let size = (max - min).length().max(2.0);
        camera.focus_on(redox_math::Aabb::from_center_size(
            center,
            redox_math::Vec3::splat(size),
        ));
    }
    camera
}

/// Headless `--play --frames N`: offscreen adapter (no display handle),
/// N PIE steps rendered through the editor's RenderHost.
fn play_headless_frames(
    pie: &mut redox_editor_debugger::PieSession,
    world: &mut redox_ecs::World,
    registry: &redox_reflect::TypeRegistry,
    assets_root: &std::path::Path,
    root: &std::path::Path,
    frames: u32,
) -> Result<(), String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .map_err(|e| format!("headless play: no GPU adapter: {e}"))?;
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
    .map_err(|e| format!("headless play: device request failed: {e}"))?;
    let mut host = crate::render_host::RenderHost::new(device, queue, &adapter, 640, 360);
    let camera = play_camera(world);
    for _ in 0..frames {
        pie.step(world, registry, &mut tick_gameplay);
        let draws = crate::render_entities::collect_viewport_draws(world);
        host.render(
            &camera,
            &draws,
            None,
            redox_editor_viewport::ViewportShading::Lit,
            Some(assets_root),
            Some(root),
            Some(world),
        );
    }
    let _ = host.device().poll(wgpu::PollType::wait_indefinitely());
    Ok(())
}

/// Windowed `--play`: real window + surface present until closed or
/// `seconds` elapse (0 = until close). Owns the PIE/world/registry for the
/// loop (the `'static` event closure cannot borrow the caller's) and
/// returns them untouched-in-kind for the caller's `pie.stop`.
fn play_windowed(
    pie: redox_editor_debugger::PieSession,
    world: redox_ecs::World,
    registry: redox_reflect::TypeRegistry,
    assets_root: &std::path::Path,
    root: &std::path::Path,
    seconds: f64,
) -> (
    redox_editor_debugger::PieSession,
    redox_ecs::World,
    redox_reflect::TypeRegistry,
    Result<(), String>,
) {
    use redox_core::window::RunClosure;
    use std::sync::{Arc, Mutex};
    use winit::event::{Event, WindowEvent};
    use winit::event_loop::EventLoop;

    struct PlayShared {
        pie: Option<redox_editor_debugger::PieSession>,
        world: Option<redox_ecs::World>,
        registry: Option<redox_reflect::TypeRegistry>,
    }
    let shared = Arc::new(Mutex::new(PlayShared {
        pie: Some(pie),
        world: Some(world),
        registry: Some(registry),
    }));
    let take_back = |shared: &Arc<Mutex<PlayShared>>| {
        let mut guard = shared.lock().expect("play state lock");
        (
            guard.pie.take().expect("pie present"),
            guard.world.take().expect("world present"),
            guard.registry.take().expect("registry present"),
        )
    };

    let event_loop = match EventLoop::new() {
        Ok(loop_) => loop_,
        Err(err) => {
            let (pie, world, registry) = take_back(&shared);
            return (pie, world, registry, Err(err.to_string()));
        }
    };
    #[allow(deprecated)]
    let window = match event_loop.create_window(
        winit::window::Window::default_attributes()
            .with_title("RedOx Play")
            .with_inner_size(winit::dpi::LogicalSize::new(1280, 720))
            .with_resizable(false),
    ) {
        Ok(window) => Arc::new(window),
        Err(err) => {
            let (pie, world, registry) = take_back(&shared);
            return (pie, world, registry, Err(err.to_string()));
        }
    };
    let mut boot = pollster::block_on(crate::render_host::SharedGpu::request(window.clone()));
    // The engine pipelines target Rgba8Unorm (the offscreen viewport format);
    // SharedGpu prefers sRGB for egui. Reconfigure the surface to match so
    // play can render straight into the swapchain texture.
    {
        let caps = boot.shared.surface.get_capabilities(&boot.shared.adapter);
        if caps.formats.contains(&wgpu::TextureFormat::Rgba8Unorm) {
            boot.shared.config.format = wgpu::TextureFormat::Rgba8Unorm;
            boot.shared
                .surface
                .configure(&boot.device, &boot.shared.config);
        } else {
            let (pie, world, registry) = take_back(&shared);
            return (
                pie,
                world,
                registry,
                Err(format!(
                    "play surface formats {:?} do not include Rgba8Unorm (renderer target format)",
                    caps.formats
                )),
            );
        }
    }
    let mut host = crate::render_host::RenderHost::new(
        boot.device.clone(),
        boot.queue.clone(),
        &boot.shared.adapter,
        1280,
        720,
    );
    let camera = {
        let guard = shared.lock().expect("play state lock");
        play_camera(guard.world.as_ref().expect("world present"))
    };
    let assets_root = assets_root.to_path_buf();
    let root = root.to_path_buf();
    let started = std::time::Instant::now();
    let window_for_tail = window.clone();
    let shared_for_loop = shared.clone();
    let _ = event_loop.run_closure(move |event, elwt| match event {
        Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } => elwt.exit(),
        Event::WindowEvent {
            event: WindowEvent::RedrawRequested,
            ..
        } => {
            {
                let mut guard = shared_for_loop.lock().expect("play state lock");
                let PlayShared {
                    pie,
                    world,
                    registry,
                } = &mut *guard;
                let world = world.as_mut().expect("world present");
                let registry = registry.as_ref().expect("registry present");
                let pie = pie.as_mut().expect("pie present");
                pie.step(world, registry, &mut tick_gameplay);
                let draws = crate::render_entities::collect_viewport_draws(world);
                match redox_render::acquire_surface_texture(&boot.shared.surface) {
                    Ok(frame) => {
                        let view = frame.texture.create_view(&Default::default());
                        host.render_to_view(
                            &camera,
                            &draws,
                            None,
                            redox_editor_viewport::ViewportShading::Lit,
                            Some(&assets_root),
                            Some(&root),
                            Some(world),
                            &view,
                        );
                        boot.queue.present(frame);
                    }
                    Err(err) => log::warn!("play surface: {err:?}"),
                }
            }
            if seconds <= 0.0 || started.elapsed().as_secs_f64() < seconds {
                window_for_tail.request_redraw();
            } else {
                elwt.exit();
            }
        }
        _ => {}
    });

    let (pie, world, registry) = take_back(&shared);
    (pie, world, registry, Ok(()))
}

/// Headless benchmark (F5-07): loads the start scene and measures real
/// frames — GPUoffscreen through the editor render host when an adapter
/// exists (wall time until completion per frame after a 10-frame warmup),
/// otherwise a CPU-only loop over draw extraction (labeled in metadata).
/// No synthetic timings are reported.
pub(crate) fn run_bench(project: &str, frames: u32, out: &str) -> Result<(), String> {
    use redox_editor_core::project::ProjectContext;
    use redox_editor_debugger::BenchReport;
    use redox_reflect::TypeRegistry;
    use std::path::Path;

    let root = Path::new(project);
    if !root.is_dir() {
        return Err(format!("{} is not a project directory", root.display()));
    }
    let project_ctx =
        ProjectContext::open(root).map_err(|e| format!("project open failed: {e}"))?;
    let scene_path = project_ctx
        .start_scene_path()
        .ok_or_else(|| "project has no start_scene".to_string())?;
    let assets_root = root.join(project_ctx.manifest().assets_root.as_str());
    let mut registry = TypeRegistry::new();
    redox_editor_scene::register_scene_components(&mut registry);
    let mut world = redox_ecs::World::new();
    redox_editor_scene::SceneDocument::open_with_assets(
        &scene_path,
        &registry,
        &mut world,
        Some(&assets_root),
    )
    .map_err(|e| format!("scene load failed: {e}"))?;

    let (samples, mut meta) = measure_bench_frames(&world, &assets_root, root, frames);
    meta.git_commit = read_git_commit(root);
    meta.timestamp = unix_timestamp_iso();
    meta.frames = frames;
    meta.project = project.to_string();
    let report = BenchReport::from_samples(meta, samples);

    let out_path = Path::new(out);
    let wants_html = out_path.extension().is_some_and(|e| e == "html");
    let json_path = if wants_html {
        out_path.with_extension("json")
    } else {
        out_path.to_path_buf()
    };
    report
        .write_json(&json_path)
        .map_err(|e| format!("write bench json: {e}"))?;
    let mut html_note = String::new();
    if wants_html {
        report
            .write_html_stub(out_path)
            .map_err(|e| format!("write bench html: {e}"))?;
        html_note = format!(" + {}", out_path.display());
    }
    println!(
        "[bench] wrote {} ({} frames, median {:.2} ms, avg {:.1} FPS){}",
        json_path.display(),
        frames,
        report.median_ms,
        report.avg_fps,
        html_note
    );
    Ok(())
}

/// Measures `frames` samples of the loaded scene. GPU path when an adapter
/// is available; CPU-only extract loop otherwise (metadata says so).
fn measure_bench_frames(
    world: &redox_ecs::World,
    assets_root: &std::path::Path,
    root: &std::path::Path,
    frames: u32,
) -> (
    Vec<redox_editor_debugger::BenchFrameSample>,
    redox_editor_debugger::BenchMetadata,
) {
    match measure_gpu_frames(world, assets_root, root, frames) {
        Ok(measured) => measured,
        Err(err) => {
            log::warn!("bench: GPU measurement unavailable ({err}); CPU-only loop");
            let mut samples = Vec::with_capacity(frames as usize);
            for i in 0..frames {
                let started = std::time::Instant::now();
                let _draws = crate::render_entities::collect_viewport_draws(world);
                let ms = started.elapsed().as_secs_f32() * 1000.0;
                samples.push(redox_editor_debugger::BenchFrameSample {
                    index: i,
                    frame_ms: ms,
                    cpu_total_ms: ms,
                    gpu_ms: None,
                });
            }
            let meta = redox_editor_debugger::BenchMetadata {
                gpu_name: "none (cpu-only)".into(),
                driver: "n/a".into(),
                git_commit: None,
                timestamp: String::new(),
                frames,
                project: String::new(),
            };
            (samples, meta)
        }
    }
}

/// GPU measurement: 10 warmup frames (shader/pipeline compile), then
/// per-frame wall time bracketed by a full device poll.
fn measure_gpu_frames(
    world: &redox_ecs::World,
    assets_root: &std::path::Path,
    root: &std::path::Path,
    frames: u32,
) -> Result<
    (
        Vec<redox_editor_debugger::BenchFrameSample>,
        redox_editor_debugger::BenchMetadata,
    ),
    String,
> {
    use redox_editor_debugger::{BenchFrameSample, BenchMetadata};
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
    let mut host = crate::render_host::RenderHost::new(device, queue, &adapter, 1280, 720);
    let camera = play_camera(world);
    let draws = crate::render_entities::collect_viewport_draws(world);
    // Warmup: first frames pay shader/pipeline compilation.
    for _ in 0..10 {
        host.render(
            &camera,
            &draws,
            None,
            redox_editor_viewport::ViewportShading::Lit,
            Some(assets_root),
            Some(root),
            Some(world),
        );
    }
    let _ = host.device().poll(wgpu::PollType::wait_indefinitely());

    let mut samples = Vec::with_capacity(frames as usize);
    for i in 0..frames {
        let started = std::time::Instant::now();
        host.render(
            &camera,
            &draws,
            None,
            redox_editor_viewport::ViewportShading::Lit,
            Some(assets_root),
            Some(root),
            Some(world),
        );
        let _ = host.device().poll(wgpu::PollType::wait_indefinitely());
        let wall_ms = started.elapsed().as_secs_f32() * 1000.0;
        let (cpu_ms, gpu_ms) = match host.renderer.as_ref() {
            Some(renderer) => {
                let cpu = renderer.last_frame_cpu_timings().total_ms();
                let gpu = if renderer.gpu_profiler.report() == "gpu timings unavailable" {
                    None
                } else {
                    Some(renderer.gpu_profiler.total_ms())
                };
                (cpu, gpu)
            }
            None => (wall_ms, None),
        };
        samples.push(BenchFrameSample {
            index: i,
            frame_ms: wall_ms,
            cpu_total_ms: cpu_ms,
            gpu_ms,
        });
    }
    let info = adapter.get_info();
    let meta = BenchMetadata {
        gpu_name: info.name.clone(),
        driver: format!("{:?}", info.backend),
        git_commit: None,
        timestamp: String::new(),
        frames,
        project: String::new(),
    };
    Ok((samples, meta))
}

/// Best-effort git commit for bench metadata: resolves a symbolic HEAD ref.
fn read_git_commit(root: &std::path::Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git/HEAD")).ok()?;
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let path = root.join(".git").join(reference.trim());
        let hash = std::fs::read_to_string(path).ok()?;
        Some(hash.trim().to_string())
    } else {
        Some(head.to_string())
    }
}

/// Current time as a UTC ISO-8601 string (civil conversion, no chrono dep).
fn unix_timestamp_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("redox_editor")
            .chain(list.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn defaults_without_arguments() {
        let cli = parse_cli(&args(&[])).unwrap();
        assert!(!cli.help && !cli.bake);
        assert_eq!(cli.world_root, DEFAULT_WORLD_ROOT);
    }

    #[test]
    fn parses_flags_and_world_path() {
        let cli = parse_cli(&args(&["--bake", "--world", "worlds/test"])).unwrap();
        assert!(cli.bake);
        assert_eq!(cli.world_root, "worlds/test");
        assert!(parse_cli(&args(&["-h"])).unwrap().help);
    }

    #[test]
    fn parses_bench_flags() {
        let cli = parse_cli(&args(&[
            "--bench",
            "projects/demo",
            "--frames",
            "240",
            "--out",
            "bench.json",
        ]))
        .unwrap();
        assert_eq!(cli.bench_project.as_deref(), Some("projects/demo"));
        assert_eq!(cli.bench_frames, 240);
        assert_eq!(cli.bench_out.as_deref(), Some("bench.json"));
    }

    #[test]
    fn rejects_unknown_arguments_and_missing_values() {
        assert!(
            parse_cli(&args(&["--nope"]))
                .unwrap_err()
                .contains("--nope")
        );
        assert!(parse_cli(&args(&["--world"])).is_err());
    }
}
