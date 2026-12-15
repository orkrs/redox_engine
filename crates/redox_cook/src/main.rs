//! `redox_cook` - asset pipeline command line tool.
//!
//! ```text
//! redox_cook scan <assets-dir>             create/repair .meta sidecars (GUIDs)
//! redox_cook pack <assets-dir> <out.pak> [--compress] [--incremental] [--textures]
//!                                          pack a folder into a deterministic archive
//! redox_cook list <file.pak>               print the entries of an archive
//! redox_cook verify <file.pak>             read every entry and check its hash
//! redox_cook texture <out.ktx2> <images...> [--etc1s] [--linear] [--no-mips] [--array|--cube]
//!                                          encode images to KTX2 (UASTC or ETC1S, with mips)
//! redox_cook texture-info <file.ktx2>      print format, size, mips, layers, faces, compression
//! redox_cook bake-ibl <sky.hdr> <out-dir>  bake IBL maps to KTX2 (build with --features bake)
//! redox_cook bake-hlod <world.bin> <out-dir> [--triangles 2000] [--kinds actor_kinds.ron]
//!                                          per-cell HLOD proxies (`.hlod`, one file per cell)
//! redox_cook bake-sdf <world.bin> <out-dir> [--kinds actor_kinds.ron] [--max-world-size 8]
//!                                          per-cell SDF bricks (`.sdf`, one file per cell) for GI
//! redox_cook bake-rvg <in.glb|gltf> <out.rvg> [--material 0] [--page-bytes 262144]
//!                                          streamed VG DAG asset (`.rvg`, spec F3-01)
//! redox_cook bake-clips <in.glb> <out-dir> [--tol-mm 1.0] [--quat-bits 12] [--tol bone=mm] [--json]
//!                                          decimated + quantized `.rclip` clips (F7-07)
//! redox_cook bake-navmesh <in.glb|gltf> <out.nav> [--tile 16] [--radius 0.4] [--height 1.8]
//!                                          [--step 0.4] [--slope 45]
//!                                          bake walkable tiles for one agent to a .nav file
//! redox_cook audio-check <assets-dir> [--cues cues.ron] [--target-lufs -16] [--target-lufs-sfx -18]
//!                                          [--tolerance 3] [--json]
//!                                          measure sound files (peak, LUFS, loop seam), check a cue library
//! redox_cook validate <project-root> [--json <out>]
//! redox_cook import <project-root> [--path <file>]
//! redox_cook cook <project-root> [--profile <name>] [--json]
//! ```
//!
//! `.meta` sidecars are not packed (they are editor data); everything else is.
//! `--compress` stores entries LZ4-compressed where that helps. `--incremental` keeps a
//! `<out.pak>.stamp` file (path, size and modification time of every input plus the options)
//! and skips the work when nothing changed since the last run.

mod audio_check;
mod audit;
#[cfg(feature = "bake")]
mod bake;
mod external;
mod hlod_bake;
mod lightmap;
mod nav;
mod probe_bake;
mod project_cook;
mod project_import;
mod project_validate;
mod texture;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use redox_asset::{AssetRegistry, PakCompression, PakReader, PakWriter};
use redox_cook::clip_opt;

const USAGE: &str = "usage:\n  redox_cook scan <assets-dir>\n  redox_cook pack <assets-dir> <out.pak> [--compress|--codec stored|lz4|zstd] [--zstd-level N] [--incremental] [--textures]\n  redox_cook validate <project-root> [--json <out>]\n  redox_cook import <project-root> [--path <file>]\n  redox_cook cook <project-root> [--profile <name>] [--json]\n  redox_cook texture <out.ktx2> <images...> [--etc1s] [--linear] [--no-mips] [--no-zstd] [--array|--cube]\n  redox_cook list <file.pak>\n  redox_cook verify <file.pak>\n  redox_cook texture-info <file.ktx2>\n  redox_cook shader-check <files.spv...>\n  redox_cook bake-ibl <sky.hdr> <out-dir>\n  redox_cook bake-hlod <world.bin> <out-dir> [--triangles 2000] [--kinds actor_kinds.ron]
  redox_cook bake-navmesh <in.glb> <out.nav> [--tile 16] [--radius 0.4] [--height 1.8] [--step 0.4] [--slope 45]\n  redox_cook audio-check <assets-dir> [--cues cues.ron] [--target-lufs -16] [--target-lufs-sfx -18] [--tolerance 3] [--json]\n  redox_cook bake-clips <in.glb> <out-dir> [--tol-mm 1.0] [--quat-bits 12] [--tol bone=mm] [--json]\n  redox_cook bake-fbx <in.fbx> <out-dir> [--tol-mm 1.0] [--quat-bits 12] [--tol bone=mm] [--json] (feature fbx)";

/// A parsed command line.
#[derive(Debug, PartialEq)]
enum Command {
    BakeNavmesh(nav::NavJob),
    AudioCheck(audio_check::AudioCheckJob),
    Scan(PathBuf),
    Pack {
        dir: PathBuf,
        out: PathBuf,
        compression: PakCompression,
        incremental: bool,
        textures: bool,
    },
    Texture(texture::TextureJob),
    List(PathBuf),
    Verify(PathBuf),
    TextureInfo(PathBuf),
    ShaderCheck(redox_cook::shader_check::ShaderCheckJob),
    BakeIbl {
        input: PathBuf,
        out: PathBuf,
    },
    BakeProbes {
        world: PathBuf,
        out: PathBuf,
    },
    BakeLightmap {
        world: PathBuf,
        out: PathBuf,
    },
    BakeHlod {
        world: PathBuf,
        out: PathBuf,
        options: hlod_bake::HlodOptions,
    },
    BakeSdf {
        world: PathBuf,
        out: PathBuf,
        options: hlod_bake::SdfOptions,
    },
    BakeRvg {
        input: PathBuf,
        out: PathBuf,
        options: hlod_bake::RvgOptions,
    },
    BakeClips {
        input: PathBuf,
        out: PathBuf,
        options: clip_opt::ClipOptions,
    },
    BakeFbx {
        input: PathBuf,
        out: PathBuf,
        options: clip_opt::ClipOptions,
    },
    Audit(audit::AuditJob),
    Validate(project_validate::ValidateJob),
    Import(project_import::ImportJob),
    Cook(project_cook::CookJob),
}

fn parse(args: &[String]) -> Result<Command, String> {
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match rest.as_slice() {
        ["scan", dir] => Ok(Command::Scan(dir.into())),
        ["audit", dir, flags @ ..] => {
            let mut json = false;
            for flag in flags {
                if *flag == "--json" {
                    json = true;
                } else {
                    return Err(format!("unknown audit option: {flag}"));
                }
            }
            Ok(Command::Audit(audit::AuditJob {
                assets_dir: dir.into(),
                json,
            }))
        }
        ["pack", dir, out, flags @ ..] => {
            let mut compress = false;
            let mut codec: Option<&str> = None;
            let mut zstd_level: u32 = 3;
            let mut incremental = false;
            let mut textures = false;
            let mut i = 0;
            while i < flags.len() {
                let flag: &str = &flags[i];
                match flag {
                    "--compress" => compress = true,
                    "--codec" => {
                        i += 1;
                        let value: &str = flags
                            .get(i)
                            .ok_or_else(|| "--codec needs a value".to_string())?;
                        codec = Some(value);
                    }
                    "--zstd-level" => {
                        i += 1;
                        let value: &str = flags
                            .get(i)
                            .ok_or_else(|| "--zstd-level needs a value".to_string())?;
                        zstd_level = value
                            .parse()
                            .map_err(|_| format!("bad --zstd-level value: {value}"))?;
                    }
                    "--incremental" => incremental = true,
                    "--textures" => textures = true,
                    other => return Err(format!("unknown option: {other}")),
                }
                i += 1;
            }
            let compression = match codec {
                Some("stored" | "none") => PakCompression::Stored,
                Some("lz4") => PakCompression::Lz4,
                Some("zstd") => PakCompression::Zstd(zstd_level),
                Some(other) => return Err(format!("unknown codec: {other}")),
                None if compress => PakCompression::Lz4,
                None => PakCompression::Stored,
            };
            Ok(Command::Pack {
                dir: dir.into(),
                out: out.into(),
                compression,
                incremental,
                textures,
            })
        }
        ["list", pak] => Ok(Command::List(pak.into())),
        ["texture", args @ ..] => texture::parse_texture(args).map(Command::Texture),
        ["verify", pak] => Ok(Command::Verify(pak.into())),
        ["texture-info", file] => Ok(Command::TextureInfo(file.into())),
        ["shader-check", files @ ..] => {
            if files.is_empty() {
                return Err("shader-check needs at least one .spv file".into());
            }
            Ok(Command::ShaderCheck(
                redox_cook::shader_check::ShaderCheckJob {
                    inputs: files.iter().map(PathBuf::from).collect(),
                },
            ))
        }
        ["bake-ibl", input, out] => Ok(Command::BakeIbl {
            input: input.into(),
            out: out.into(),
        }),
        ["bake-probes", world, out] => Ok(Command::BakeProbes {
            world: world.into(),
            out: out.into(),
        }),
        ["bake-lightmap", world, out] => Ok(Command::BakeLightmap {
            world: world.into(),
            out: out.into(),
        }),
        ["bake-hlod", world, out, flags @ ..] => Ok(Command::BakeHlod {
            world: world.into(),
            out: out.into(),
            options: hlod_bake::parse_options(flags)?,
        }),
        ["bake-sdf", world, out, flags @ ..] => Ok(Command::BakeSdf {
            world: world.into(),
            out: out.into(),
            options: hlod_bake::parse_sdf_options(flags)?,
        }),
        ["bake-rvg", input, out, flags @ ..] => Ok(Command::BakeRvg {
            input: input.into(),
            out: out.into(),
            options: hlod_bake::parse_rvg_options(flags)?,
        }),
        ["bake-clips", input, out, flags @ ..] => Ok(Command::BakeClips {
            input: input.into(),
            out: out.into(),
            options: clip_opt::parse_options(flags)?,
        }),
        ["bake-fbx", input, out, flags @ ..] => Ok(Command::BakeFbx {
            input: input.into(),
            out: out.into(),
            options: clip_opt::parse_options(flags)?,
        }),
        ["bake-navmesh", args @ ..] => nav::parse_bake_navmesh(args).map(Command::BakeNavmesh),
        ["audio-check", args @ ..] => audio_check::parse_audio_check(args).map(Command::AudioCheck),
        ["validate", args @ ..] => project_validate::parse_validate(args).map(Command::Validate),
        ["import", args @ ..] => project_import::parse_import(args).map(Command::Import),
        ["cook", args @ ..] => project_cook::parse_cook(args).map(Command::Cook),
        [] => Err("missing command".into()),
        [cmd, ..]
            if ![
                "scan",
                "pack",
                "list",
                "verify",
                "texture",
                "texture-info",
                "bake-ibl",
                "bake-probes",
                "bake-lightmap",
                "bake-hlod",
                "bake-sdf",
                "bake-rvg",
                "bake-clips",
                "bake-fbx",
                "bake-navmesh",
                "audio-check",
                "audit",
                "validate",
                "import",
                "cook",
            ]
            .contains(cmd) =>
        {
            Err(format!("unknown command: {cmd}"))
        }
        _ => Err("wrong number of arguments".into()),
    }
}

fn run(command: Command) -> Result<u8, String> {
    match command {
        Command::Validate(job) => Ok(project_validate::run(&job)),
        Command::Import(job) => {
            let report = project_import::run(&job)?;
            Ok(project_import::exit_code(&report))
        }
        Command::Cook(job) => {
            project_cook::run(&job)?;
            Ok(0)
        }
        Command::Scan(dir) => {
            let (registry, report) = AssetRegistry::scan(&dir).map_err(|e| e.to_string())?;
            println!(
                "{} assets ({} new, {} duplicate guids fixed, {} damaged sidecars)",
                registry.len(),
                report.created.len(),
                report.regenerated.len(),
                report.damaged.len()
            );
            for path in &report.damaged {
                eprintln!("damaged .meta: {}", path.display());
            }
            if report.damaged.is_empty() {
                Ok(0)
            } else {
                Err("some sidecars are damaged".into())
            }
        }
        Command::Pack {
            dir,
            out,
            compression,
            incremental,
            textures,
        } => {
            let stamp_path = PathBuf::from(format!("{}.stamp", out.display()));
            let stamp = if incremental {
                Some(input_stamp(&dir, compression, textures)?)
            } else {
                None
            };
            if let Some(stamp) = &stamp
                && out.exists()
                && std::fs::read_to_string(&stamp_path).is_ok_and(|old| old == *stamp)
            {
                println!("{} is up to date", out.display());
                return Ok(0);
            }
            let mut writer = PakWriter::new();
            writer.set_compression_mode(compression);
            add_cooked(&mut writer, &dir, textures)?;
            writer.write_to(&out).map_err(|e| e.to_string())?;
            if let Some(stamp) = stamp {
                std::fs::write(&stamp_path, stamp).map_err(|e| e.to_string())?;
            }
            println!("packed {} files into {}", writer.len(), out.display());
            Ok(0)
        }
        Command::List(pak) => {
            let reader = PakReader::open(&pak).map_err(|e| e.to_string())?;
            for name in reader.names() {
                println!("{name}");
            }
            Ok(0)
        }
        Command::Texture(job) => {
            let size = texture::run_texture(&job)?;
            println!("wrote {} ({size} bytes)", job.out.display());
            Ok(0)
        }
        Command::TextureInfo(file) => {
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            println!("{}", texture_info(&bytes)?);
            Ok(0)
        }
        Command::ShaderCheck(job) => {
            let checked = redox_cook::shader_check::run_shader_check(&job)?;
            println!("shader-check ok: {checked} file(s) passed spirv-val + spirv-opt + naga");
            Ok(0)
        }
        Command::BakeIbl { input, out } => {
            run_bake_ibl(&input, &out)?;
            Ok(0)
        }
        Command::BakeProbes { world, out } => {
            let written = probe_bake::bake_probes(&world, &out)?;
            println!("wrote {} to {}", written.join(", "), out.display());
            Ok(0)
        }
        Command::BakeLightmap { world, out } => {
            let written = lightmap::bake_lightmap(&world, &out)?;
            println!("wrote {} to {}", written.join(", "), out.display());
            Ok(0)
        }
        Command::BakeHlod {
            world,
            out,
            options,
        } => {
            let written = hlod_bake::bake_hlod(&world, &out, &options)?;
            println!("wrote {written} HLOD proxies to {}", out.display());
            Ok(0)
        }
        Command::BakeSdf {
            world,
            out,
            options,
        } => {
            let written = hlod_bake::bake_sdf(&world, &out, &options)?;
            println!("wrote {written} SDF cell files to {}", out.display());
            Ok(0)
        }
        Command::BakeRvg {
            input,
            out,
            options,
        } => {
            let pages = hlod_bake::bake_rvg(&input, &out, &options)?;
            println!("wrote {pages} streamed pages to {}", out.display());
            Ok(0)
        }
        Command::BakeClips {
            input,
            out,
            options,
        } => {
            let reports = clip_opt::bake_clips(&input, &out, &options)?;
            if options.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&reports)
                        .map_err(|e| format!("report json: {e}"))?
                );
            } else {
                for report in &reports {
                    println!(
                        "{}: {} -> {} keys, {} -> {} bytes, max err {:.3} mm, px@2m {:.2}",
                        report.clip,
                        report.input_keys,
                        report.output_keys,
                        report.input_bytes_est,
                        report.output_bytes,
                        report.max_world_error_m * 1000.0,
                        report.px_error_at_2m_1080p60
                    );
                }
                println!(
                    "wrote {} .rclip file(s) to {}",
                    reports.len(),
                    out.display()
                );
            }
            Ok(0)
        }
        Command::BakeFbx {
            input,
            out,
            options,
        } => {
            #[cfg(not(feature = "fbx"))]
            {
                let _ = (&input, &out, &options);
                Err(
                    "redox_cook was built without the `fbx` feature (rebuild with --features fbx)"
                        .into(),
                )
            }
            #[cfg(feature = "fbx")]
            {
                run_bake_fbx(&input, &out, &options)
            }
        }
        Command::BakeNavmesh(job) => {
            nav::run(&job)?;
            Ok(0)
        }
        Command::AudioCheck(job) => {
            audio_check::run(&job)?;
            Ok(0)
        }
        Command::Audit(job) => {
            let text = audit::run(&job)?;
            print!("{text}");
            Ok(0)
        }
        Command::Verify(pak) => {
            let reader = PakReader::open(&pak).map_err(|e| e.to_string())?;
            let mut bad = 0usize;
            let mut total = 0usize;
            for name in reader.names() {
                total += 1;
                if let Err(e) = reader.read(name) {
                    eprintln!("{name}: {e}");
                    bad += 1;
                }
            }
            if bad == 0 {
                println!("{total} entries ok");
                Ok(0)
            } else {
                Err(format!("{bad} of {total} entries are damaged"))
            }
        }
    }
}

#[cfg(feature = "bake")]
fn run_bake_ibl(input: &Path, out: &Path) -> Result<(), String> {
    let written = bake::bake_ibl(input, out)?;
    println!("wrote {} to {}", written.join(", "), out.display());
    Ok(())
}

#[cfg(not(feature = "bake"))]
fn run_bake_ibl(_input: &Path, _out: &Path) -> Result<(), String> {
    Err(
        "bake-ibl needs the GPU renderer: cargo run -p redox_cook --features bake -- bake-ibl ..."
            .into(),
    )
}

/// Human-readable summary of a KTX2 file (what `texture-info` prints).
fn texture_info(bytes: &[u8]) -> Result<String, String> {
    use redox_asset::{AssetLoader, Ktx2Loader};

    let reader = ktx2::Reader::new(bytes).map_err(|e| format!("not a KTX2 file: {e:?}"))?;
    let header = reader.header();
    let scheme = header
        .supercompression_scheme
        .map_or_else(|| "none".to_string(), |s| format!("{s:?}"));
    let stored: usize = reader.levels().map(|l| l.data.len()).sum();
    let mut text = format!(
        "{}x{}, {} mips, {} layers, {} faces, vkFormat {}, supercompression {scheme}, {stored} bytes stored",
        header.pixel_width,
        header.pixel_height,
        header.level_count.max(1),
        header.layer_count.max(1),
        header.face_count,
        header.format.map_or(0, |f| f.value()),
    );
    match Ktx2Loader::default().load(bytes) {
        Ok(tex) => {
            let decoded: usize = tex.levels.iter().map(Vec::len).sum();
            text.push_str(&format!(
                "\nloads as {:?}, {decoded} bytes decoded",
                tex.format
            ));
        }
        Err(e) => text.push_str(&format!("\ncannot be loaded by the engine: {e}")),
    }
    Ok(text)
}

/// Every packable file below `dir` (`.meta` sidecars excluded), sorted.
fn cooked_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path.extension().is_none_or(|e| e != "meta") {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, &mut files).map_err(|e| format!("{}: {e}", dir.display()))?;
    files.sort();
    Ok(files)
}

/// Fingerprint of the inputs: path, size and modification time of each file plus the options.
fn input_stamp(dir: &Path, compression: PakCompression, textures: bool) -> Result<String, String> {
    let mut stamp = format!("codec={compression:?} textures={textures}\n");
    for file in cooked_files(dir)? {
        let meta = std::fs::metadata(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let modified = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        stamp.push_str(&format!("{}\t{}\t{modified}\n", file.display(), meta.len()));
    }
    Ok(stamp)
}

/// Adds every file below `dir` except `.meta` sidecars.
fn add_cooked(writer: &mut PakWriter, dir: &Path, textures: bool) -> Result<(), String> {
    for file in cooked_files(dir)? {
        let rel = file
            .strip_prefix(dir)
            .unwrap_or(&file)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let (rel, bytes) = if textures && texture::is_convertible(&file) {
            let ktx2 = Path::new(&rel).with_extension("ktx2");
            (
                ktx2.to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/"),
                texture::encode_for_pack(&file)?,
            )
        } else {
            (
                rel,
                std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?,
            )
        };
        // Textures are already compressed and are read in pieces by the streamer: keep them raw.
        let keep_raw = rel.ends_with(".ktx2") || rel.ends_with(".basis");
        if keep_raw {
            writer.add_uncompressed(&rel, bytes)
        } else {
            writer.add(&rel, bytes)
        }
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(feature = "fbx")]
fn run_bake_fbx(input: &Path, out: &Path, options: &clip_opt::ClipOptions) -> Result<u8, String> {
    let models = redox_cook::fbx::load_fbx(input)?;
    let Some(model) = models.first() else {
        return Err(format!("no skinned models in {}", input.display()));
    };
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model")
        .to_string();
    let reports = clip_opt::bake_models(&models, out, &stem, options)?;
    // Static bind-pose geometry egress for inspection/preview as <stem>.rvg. There is no
    // whole-model serializer yet: skinning itself lives in the .rclip-bound skeleton.
    let vertices: Vec<redox_render::mesh::Vertex> = model
        .geometry
        .positions
        .iter()
        .zip(&model.geometry.normals)
        .zip(&model.geometry.uvs)
        .zip(&model.geometry.tangents)
        .map(
            |(((position, normal), uv), tangent)| redox_render::mesh::Vertex {
                position: *position,
                normal: *normal,
                uv: *uv,
                uv2: [0.0, 0.0],
                tangent: *tangent,
            },
        )
        .collect();
    let mesh = redox_render::mesh::Mesh::new(vertices, model.geometry.indices.clone());
    let bytes = redox_render::virtual_geometry::rvg::build_rvg_bytes(
        &mesh,
        &redox_render::virtual_geometry::DagParams::default(),
        0,
        256 * 1024,
    )
    .map_err(|e| format!("{}: {e}", input.display()))?;
    let rvg_path = out.join(format!("{stem}.rvg"));
    std::fs::write(&rvg_path, &bytes)
        .map_err(|e| format!("cannot write {}: {e}", rvg_path.display()))?;

    if options.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&reports).map_err(|e| format!("report json: {e}"))?
        );
    } else {
        for report in &reports {
            println!(
                "{}: {} -> {} keys, {} -> {} bytes, max err {:.3} mm, px@2m {:.2}",
                report.clip,
                report.input_keys,
                report.output_keys,
                report.input_bytes_est,
                report.output_bytes,
                report.max_world_error_m * 1000.0,
                report.px_error_at_2m_1080p60
            );
        }
        println!(
            "wrote {} .rclip file(s) and {} to {}",
            reports.len(),
            rvg_path.display(),
            out.display()
        );
    }
    Ok(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let command = match parse(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(command) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        std::iter::once("redox_cook")
            .chain(list.iter().copied())
            .map(String::from)
            .collect()
    }

    #[test]
    fn parses_every_command() {
        assert_eq!(parse(&args(&["scan", "a"])), Ok(Command::Scan("a".into())));
        assert_eq!(
            parse(&args(&["pack", "a", "o.pak"])),
            Ok(Command::Pack {
                dir: "a".into(),
                out: "o.pak".into(),
                compression: PakCompression::Stored,
                incremental: false,
                textures: false,
            })
        );
        assert_eq!(
            parse(&args(&[
                "pack",
                "a",
                "o.pak",
                "--compress",
                "--incremental"
            ])),
            Ok(Command::Pack {
                dir: "a".into(),
                out: "o.pak".into(),
                compression: PakCompression::Lz4,
                incremental: true,
                textures: false,
            })
        );
        assert_eq!(
            parse(&args(&["list", "o.pak"])),
            Ok(Command::List("o.pak".into()))
        );
        assert_eq!(
            parse(&args(&["verify", "o.pak"])),
            Ok(Command::Verify("o.pak".into()))
        );
    }

    #[test]
    fn rejects_bad_command_lines() {
        assert!(parse(&args(&[])).is_err());
        assert!(parse(&args(&["explode"])).unwrap_err().contains("unknown"));
        assert!(parse(&args(&["pack", "only-one"])).is_err());
        assert!(parse(&args(&["pack", "a", "o", "--bogus"])).is_err());
        assert!(parse(&args(&["scan", "a", "b"])).is_err());
    }

    #[test]
    fn texture_info_describes_supported_and_unsupported_files() {
        use redox_asset::TextureFormat;
        use redox_asset::testing::{Ktx2Builder, Supercompression};

        let file = Ktx2Builder::new(TextureFormat::Bc7Unorm, 8, 8)
            .cube()
            .supercompression(Supercompression::Zstd)
            .build();
        let info = texture_info(&file).unwrap();
        assert!(info.contains("8x8, 4 mips, 1 layers, 6 faces"), "{info}");
        assert!(
            info.contains("Zstandard") && info.contains("loads as Bc7Unorm"),
            "{info}"
        );
        let odd = Ktx2Builder::new(TextureFormat::Bc7Unorm, 4, 4)
            .vk_format(1000)
            .build();
        assert!(texture_info(&odd).unwrap().contains("cannot be loaded"));
        assert!(texture_info(b"junk").is_err());
        assert_eq!(
            parse(&args(&["bake-ibl", "s.hdr", "out"])),
            Ok(Command::BakeIbl {
                input: "s.hdr".into(),
                out: "out".into()
            })
        );
        assert_eq!(
            parse(&args(&["texture-info", "a.ktx2"])),
            Ok(Command::TextureInfo("a.ktx2".into()))
        );
        assert!(parse(&args(&["validate", "proj"])).is_ok());
        assert!(parse(&args(&["import", "proj"])).is_ok());
        assert!(parse(&args(&["cook", "proj", "--profile", "release"])).is_ok());
    }

    #[test]
    fn pack_skips_sidecars_and_verifies() {
        let dir = std::env::temp_dir().join(format!("redox_cook_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets/sub")).unwrap();
        std::fs::write(dir.join("assets/a.txt"), b"a").unwrap();
        std::fs::write(dir.join("assets/sub/b.txt"), b"b").unwrap();
        std::fs::write(dir.join("assets/a.txt.meta"), b"meta").unwrap();
        let pak = dir.join("out.pak");

        run(Command::Pack {
            dir: dir.join("assets"),
            out: pak.clone(),
            compression: PakCompression::Stored,
            incremental: false,
            textures: false,
        })
        .unwrap();
        let reader = PakReader::open(&pak).unwrap();
        assert_eq!(reader.names().collect::<Vec<_>>(), ["a.txt", "sub/b.txt"]);
        run(Command::Verify(pak)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_pack_skips_unchanged_inputs_and_repacks_on_change() {
        let dir = std::env::temp_dir().join(format!("redox_cook_inc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("assets/a.txt"), "a".repeat(1000)).unwrap();
        let pak = dir.join("out.pak");
        let pack = |compression| Command::Pack {
            dir: dir.join("assets"),
            out: pak.clone(),
            compression,
            incremental: true,
            textures: false,
        };

        run(pack(PakCompression::Lz4)).unwrap();
        let first = std::fs::metadata(&pak).unwrap().modified().unwrap();
        assert!(std::fs::metadata(&pak).unwrap().len() < 1000, "compressed");

        run(pack(PakCompression::Lz4)).unwrap();
        assert_eq!(
            std::fs::metadata(&pak).unwrap().modified().unwrap(),
            first,
            "unchanged inputs are not repacked"
        );

        std::fs::write(dir.join("assets/b.txt"), "b").unwrap();
        run(pack(PakCompression::Lz4)).unwrap();
        let reader = PakReader::open(&pak).unwrap();
        assert_eq!(reader.names().collect::<Vec<_>>(), ["a.txt", "b.txt"]);

        run(pack(PakCompression::Stored)).unwrap();
        assert!(
            std::fs::metadata(&pak).unwrap().len() > 1000,
            "option change repacks"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_textures_converts_images_and_keeps_them_uncompressed() {
        use redox_asset::{AssetLoader, Ktx2Loader};

        let dir = std::env::temp_dir().join(format!("redox_cook_pt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets/tex")).unwrap();
        image::RgbaImage::from_fn(16, 16, |x, y| {
            image::Rgba([x as u8 * 16, y as u8 * 16, 7, 255])
        })
        .save(dir.join("assets/tex/rock_albedo.png"))
        .unwrap();
        std::fs::write(dir.join("assets/readme.txt"), "x".repeat(2000)).unwrap();
        let pak = dir.join("out.pak");
        run(Command::Pack {
            dir: dir.join("assets"),
            out: pak.clone(),
            compression: PakCompression::Lz4,
            incremental: false,
            textures: true,
        })
        .unwrap();
        let reader = PakReader::open(&pak).unwrap();
        assert_eq!(
            reader.names().collect::<Vec<_>>(),
            ["readme.txt", "tex/rock_albedo.ktx2"]
        );
        let ktx2 = reader.read("tex/rock_albedo.ktx2").unwrap();
        let tex = Ktx2Loader::default().load(&ktx2).unwrap();
        assert_eq!((tex.width, tex.levels.len()), (16, 5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
