//! `texture`: encode images to KTX2 (UASTC or ETC1S with mips), and the `pack --textures` step.
//!
//! `--via-ktx` (F9-06) encodes through the external KTX-Software `ktx` tool instead of the
//! in-tree Basis encoder (pinned v4.4.2, resolved by `crate::external`); the output is
//! validated with our own KTX2 loader before it is kept. `pack --textures` stays in-tree.

use std::path::{Path, PathBuf};

use redox_asset::{EncodeMode, EncodeOptions, EncodeShape, encode_ktx2};

/// Options of the `texture` command.
#[derive(Debug, PartialEq, Eq)]
pub struct TextureJob {
    /// Output `.ktx2` file.
    pub out: PathBuf,
    /// Input images (one, or the layers / cube faces).
    pub inputs: Vec<PathBuf>,
    /// Basis format.
    pub etc1s: bool,
    /// Data textures (normals, masks) are linear instead of sRGB.
    pub linear: bool,
    /// Skip the mip chain.
    pub no_mips: bool,
    /// Skip Zstandard on UASTC.
    pub no_zstd: bool,
    /// Encode through the external `ktx` tool (v4.x) instead of the in-tree encoder.
    pub via_ktx: bool,
    /// Shape of several inputs.
    pub shape: Shape,
}

/// How several inputs combine.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Shape {
    /// One image (the default).
    Flat,
    /// Array layers.
    Array,
    /// Cube maps, 6 faces each.
    Cube,
}

/// Parses `texture <out.ktx2> <inputs...> [options]`.
pub fn parse_texture(args: &[&str]) -> Result<TextureJob, String> {
    let (out, rest) = args.split_first().ok_or("texture needs an output file")?;
    let mut job = TextureJob {
        out: (*out).into(),
        inputs: Vec::new(),
        etc1s: false,
        linear: false,
        no_mips: false,
        no_zstd: false,
        via_ktx: false,
        shape: Shape::Flat,
    };
    for arg in rest {
        match *arg {
            "--uastc" => job.etc1s = false,
            "--etc1s" => job.etc1s = true,
            "--linear" => job.linear = true,
            "--no-mips" => job.no_mips = true,
            "--no-zstd" => job.no_zstd = true,
            "--via-ktx" => job.via_ktx = true,
            "--array" => job.shape = Shape::Array,
            "--cube" => job.shape = Shape::Cube,
            flag if flag.starts_with("--") => return Err(format!("unknown option: {flag}")),
            input => job.inputs.push(input.into()),
        }
    }
    if job.inputs.is_empty() {
        return Err("texture needs at least one input image".into());
    }
    if job.shape == Shape::Flat && job.inputs.len() > 1 {
        return Err("several inputs need --array or --cube".into());
    }
    Ok(job)
}

fn options(job: &TextureJob) -> EncodeOptions {
    EncodeOptions {
        mode: if job.etc1s {
            EncodeMode::Etc1s
        } else {
            EncodeMode::Uastc
        },
        srgb: !job.linear,
        mipmaps: !job.no_mips,
        shape: match job.shape {
            Shape::Flat => EncodeShape::Flat,
            Shape::Array => EncodeShape::Array,
            Shape::Cube => EncodeShape::Cube,
        },
        zstd: !job.no_zstd,
    }
}

fn read_image(path: &Path) -> Result<image::DynamicImage, String> {
    image::open(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs a `texture` job; returns the size of the written file.
pub fn run_texture(job: &TextureJob) -> Result<usize, String> {
    if job.via_ktx {
        return run_texture_via_ktx(job);
    }
    let images = job
        .inputs
        .iter()
        .map(|p| read_image(p))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = encode_ktx2(&images, options(job)).map_err(|e| e.to_string())?;
    std::fs::write(&job.out, &bytes).map_err(|e| format!("{}: {e}", job.out.display()))?;
    Ok(bytes.len())
}

/// Zstandard level used on the external path (the in-tree encoder's UASTC default class).
const KTX_ZSTD_LEVEL: &str = "19";

/// Argument vector for `ktx create` implementing `job` (pure; verified against the pinned
/// KTX-Software v4.4.2 `--help`). Inputs come last-but-one, the output file is last.
pub fn ktx_create_args(job: &TextureJob) -> Vec<String> {
    let mut args = vec!["create".to_owned()];
    args.push("--format".into());
    args.push(
        if job.linear {
            "R8G8B8A8_UNORM"
        } else {
            "R8G8B8A8_SRGB"
        }
        .into(),
    );
    args.push("--encode".into());
    args.push(if job.etc1s { "basis-lz" } else { "uastc" }.into());
    if job.shape == Shape::Cube {
        args.push("--cubemap".into());
    } else if job.shape == Shape::Array {
        args.push("--layers".into());
        args.push(job.inputs.len().to_string());
    }
    if !job.no_mips {
        args.push("--generate-mipmap".into());
    }
    // ktx refuses --zstd with BasisLZ; ETC1S supercompression is internal to Basis.
    if !job.no_zstd && !job.etc1s {
        args.push("--zstd".into());
        args.push(KTX_ZSTD_LEVEL.into());
    }
    args.push("--testrun".into());
    args.extend(job.inputs.iter().map(|p| p.to_string_lossy().into_owned()));
    args.push(job.out.to_string_lossy().into_owned());
    args
}

/// Encodes through the pinned external `ktx` tool and validates the result with our own
/// KTX2 loader before keeping it; a failed validation deletes the output.
fn run_texture_via_ktx(job: &TextureJob) -> Result<usize, String> {
    use redox_asset::{AssetLoader, Ktx2Loader};

    for input in &job.inputs {
        read_image(input)?;
    }
    let tool = crate::external::check_tool(&crate::external::KTX)?;
    let args = ktx_create_args(job);
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = crate::external::run_tool(&tool, &refs)?;
    if !output.status.success() {
        return Err(format!(
            "ktx create failed ({}): {}",
            output.status,
            crate::external::output_text(&output).trim()
        ));
    }
    let bytes =
        std::fs::read(&job.out).map_err(|e| format!("cannot read {}: {e}", job.out.display()))?;
    if let Err(e) = Ktx2Loader::default().load(&bytes) {
        let _ = std::fs::remove_file(&job.out);
        return Err(format!(
            "ktx output {} does not load in redox: {e}",
            job.out.display()
        ));
    }
    Ok(bytes.len())
}

/// Whether `pack --textures` converts this file.
pub fn is_convertible(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
}

/// Data textures are stored linear: normal maps, metallic-roughness and similar masks.
pub fn looks_linear(path: &Path) -> bool {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "normal", "_nrm", "_n", "_mr", "rough", "metal", "_orm", "_ao", "mask",
    ]
    .iter()
    .any(|marker| name.contains(marker))
}

/// Encodes one image for `pack --textures`: UASTC with mips, sRGB unless the name says it is data.
pub fn encode_for_pack(path: &Path) -> Result<Vec<u8>, String> {
    let image = read_image(path)?;
    encode_ktx2(
        &[image],
        EncodeOptions {
            srgb: !looks_linear(path),
            ..EncodeOptions::default()
        },
    )
    .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flags_and_inputs() {
        let job = parse_texture(&["o.ktx2", "a.png", "--etc1s", "--linear", "--no-mips"]).unwrap();
        assert_eq!(job.out, PathBuf::from("o.ktx2"));
        assert_eq!(job.inputs, [PathBuf::from("a.png")]);
        assert!(job.etc1s && job.linear && job.no_mips && !job.no_zstd);
        let cube = parse_texture(&["o.ktx2", "1", "2", "3", "4", "5", "6", "--cube"]).unwrap();
        assert_eq!((cube.inputs.len(), cube.shape), (6, Shape::Cube));
    }

    #[test]
    fn rejects_bad_command_lines() {
        assert!(parse_texture(&[]).is_err());
        assert!(parse_texture(&["o.ktx2"]).is_err());
        assert!(parse_texture(&["o.ktx2", "a.png", "b.png"]).is_err());
        assert!(parse_texture(&["o.ktx2", "a.png", "--wat"]).is_err());
    }

    #[test]
    fn names_decide_linear_or_srgb() {
        assert!(looks_linear(Path::new("rock_normal.png")));
        assert!(looks_linear(Path::new("a/b/wall_MR.png")));
        assert!(!looks_linear(Path::new("rock_albedo.png")));
        assert!(is_convertible(Path::new("x.PNG")) && !is_convertible(Path::new("x.glb")));
    }

    #[test]
    fn ktx_create_args_map_the_job() {
        let flat = parse_texture(&["o.ktx2", "a.png", "--via-ktx"]).unwrap();
        assert!(flat.via_ktx);
        assert_eq!(
            ktx_create_args(&flat),
            [
                "create",
                "--format",
                "R8G8B8A8_SRGB",
                "--encode",
                "uastc",
                "--generate-mipmap",
                "--zstd",
                "19",
                "--testrun",
                "a.png",
                "o.ktx2"
            ]
        );

        let etc1s =
            parse_texture(&["o.ktx2", "a.png", "--etc1s", "--linear", "--no-mips"]).unwrap();
        let args = ktx_create_args(&etc1s);
        assert!(args.contains(&"basis-lz".to_owned()));
        assert!(args.contains(&"R8G8B8A8_UNORM".to_owned()));
        assert!(
            !args.iter().any(|a| a == "--zstd"),
            "no zstd with basis-lz: {args:?}"
        );
        assert!(!args.iter().any(|a| a == "--generate-mipmap"));
    }

    #[test]
    fn a_texture_job_writes_a_loadable_file() {
        use redox_asset::{AssetLoader, Ktx2Loader};

        let dir = std::env::temp_dir().join(format!("redox_cook_tex_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("in.png");
        image::RgbaImage::from_fn(32, 32, |x, y| {
            image::Rgba([x as u8 * 8, y as u8 * 8, 99, 255])
        })
        .save(&png)
        .unwrap();
        let job = TextureJob {
            out: dir.join("out.ktx2"),
            inputs: vec![png],
            etc1s: false,
            linear: false,
            no_mips: false,
            no_zstd: false,
            via_ktx: false,
            shape: Shape::Flat,
        };
        let size = run_texture(&job).unwrap();
        assert!(size > 100);
        let tex = Ktx2Loader::default()
            .load(&std::fs::read(&job.out).unwrap())
            .unwrap();
        assert_eq!((tex.width, tex.height, tex.levels.len()), (32, 32, 6));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
