//! RedOx Studio editor binary: CLI entry point; the window loop lives in [`app`].

mod app;
mod cli;
mod commands;
mod headless;
mod material_preview_host;
mod meshlet_bake;
mod render_entities;
mod render_host;

use cli::{HELP_TEXT, parse_cli, run_bake, run_bench, run_play_host};
use redox_core::window::RunClosure;
use std::process::ExitCode;
use std::sync::Arc;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let cli = match parse_cli(&args) {
        Ok(cli) => cli,
        Err(e) => {
            eprintln!("{e}\n{HELP_TEXT}");
            return ExitCode::from(2);
        }
    };
    if cli.help {
        println!("{HELP_TEXT}");
        return ExitCode::SUCCESS;
    }
    if let Some(root) = &cli.validate_project {
        return ExitCode::from(headless::validate_project_root(root.as_ref()));
    }
    if let Some(root) = &cli.run_sample {
        return ExitCode::from(headless::run_sample(
            root.as_ref(),
            cli.sample_frames,
            cli.screenshot.as_deref().map(std::path::Path::new),
        ));
    }
    if cli.bake {
        if let Err(e) = run_bake(&cli.world_root) {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }
    if let Some(project) = cli.play_project.as_deref() {
        if let Err(e) = run_play_host(project, cli.sample_frames, cli.play_seconds) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return ExitCode::SUCCESS;
    }
    if let Some(project) = cli.bench_project.as_deref() {
        let out = cli.bench_out.as_deref().unwrap_or("report.json");
        if let Err(e) = run_bench(project, cli.bench_frames, out) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return ExitCode::SUCCESS;
    }

    // Crash-tail logging (F12-03): the guard lives to the end of main; on any
    // init failure fall back to env_logger so startup never fails over logging.
    let _log_guard = match redox_log::init(redox_log::Config::new(
        "redox-editor",
        redox_log::default_dir(),
    )) {
        Ok(guard) => Some(guard),
        Err(e) => {
            eprintln!("redox_log unavailable ({e}); falling back to env_logger");
            env_logger::init();
            None
        }
    };
    log::info!("RedOx Studio Editor starting...");

    let event_loop =
        winit::event_loop::EventLoop::new().expect("failed to create the winit event loop");
    let window = Arc::new(
        #[allow(deprecated)]
        event_loop
            .create_window(
                winit::window::Window::default_attributes()
                    .with_title("RedOx Studio — Editor")
                    .with_inner_size(winit::dpi::LogicalSize::new(1600, 900)),
            )
            .expect("failed to create the editor window"),
    );

    let mut app = app::EditorApp::new(window, &cli);
    let _ = event_loop.run_closure(move |event, elwt| app.handle_event(event, elwt));
    ExitCode::SUCCESS
}
