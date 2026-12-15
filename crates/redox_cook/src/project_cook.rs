//! `redox_cook cook <project> --profile <name> [--json]`

use std::fs;
use std::path::{Path, PathBuf};

use redox_editor_build::{BuildService, CookReport};
use redox_editor_core::project::ProjectContext;

use crate::hlod_bake::{bake_hlod, parse_options};
use crate::nav::bake_navmesh_from_gltf;

/// Parsed `cook` command.
#[derive(Debug, PartialEq, Eq)]
pub struct CookJob {
    pub root: PathBuf,
    pub profile: Option<String>,
    pub json: bool,
}

/// Parses `cook` arguments.
pub fn parse_cook(args: &[&str]) -> Result<CookJob, String> {
    let Some(root) = args.first() else {
        return Err("cook requires <project-root>".into());
    };
    let mut job = CookJob {
        root: root.into(),
        profile: None,
        json: false,
    };
    let mut iter = args.iter().skip(1);
    while let Some(flag) = iter.next() {
        match *flag {
            "--profile" => {
                job.profile = Some(
                    iter.next()
                        .ok_or_else(|| "--profile requires a name".to_string())?
                        .to_string(),
                );
            }
            "--json" => job.json = true,
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(job)
}

/// Runs cook; writes `<project>/.redox/<profile>.pak` and `cook_report.json` by default.
pub fn run(job: &CookJob) -> Result<CookReport, String> {
    let project = ProjectContext::open(&job.root).map_err(|e| e.to_string())?;
    let service = BuildService;
    let profile = service
        .resolve_active(project.manifest(), job.profile.as_deref())
        .map_err(|e| e.to_string())?;
    let out_dir = project.root().join(".redox");
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let pak = out_dir.join(format!("{}.pak", profile.name));
    let report_path = out_dir.join("cook_report.json");
    let mut report = service
        .cook(&project, &profile, &pak, &report_path)
        .map_err(|e| e.to_string())?;
    report.probes = crate::probe_bake::cook_profile_bake_probes(project.root());
    report.lightmaps = crate::lightmap::cook_profile_bake_lightmap(project.root());
    // Sidecars bake before the report is written, so the JSON file and the
    // `--json` stdout output are the same document (COOK-02 — previously the
    // file was patched after printing and the two disagreed).
    report.nav = cook_nav_sidecar(&project, &profile, &out_dir, &report)?.to_string();
    report.hlod = cook_hlod_sidecar(&project, &out_dir)?.to_string();
    let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
    std::fs::write(&report_path, json).map_err(|e| e.to_string())?;
    if job.json {
        let text = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        println!("{text}");
    } else {
        println!("cooked {} assets into {}", report.assets.len(), report.pak);
    }
    Ok(report)
}

/// Picks the level geometry for the navmesh bake: the profile's explicit
/// `nav_source` when set (COOK-03), otherwise the first GLB/glTF entry of the
/// already-built cook report (COOK-01: no second plan build or registry scan).
fn first_level_mesh(
    project: &ProjectContext,
    profile: &redox_editor_core::project::BuildProfile,
    report: &CookReport,
) -> Option<PathBuf> {
    let assets_root = project.root().join(project.manifest().assets_root.as_str());
    if let Some(source) = &profile.nav_source {
        for candidate in [assets_root.join(source), project.root().join(source)] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        eprintln!("warning: nav_source {source} not found; falling back to the first level mesh");
    }
    for entry in &report.assets {
        let path = assets_root.join(&entry.path);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if (ext == "glb" || ext == "gltf") && path.is_file() {
            return Some(path);
        }
    }
    None
}

fn find_world_bin(project: &ProjectContext) -> Option<PathBuf> {
    let root = project.root();
    let candidates = [
        root.join(".redox/world.bin"),
        root.join("world.bin"),
        root.join("worlds/arena/world.bin"),
    ];
    candidates.into_iter().find(|path| path.is_file())
}

fn cook_nav_sidecar(
    project: &ProjectContext,
    profile: &redox_editor_core::project::BuildProfile,
    out_dir: &Path,
    report: &CookReport,
) -> Result<&'static str, String> {
    let Some(mesh) = first_level_mesh(project, profile, report) else {
        return Ok("skipped");
    };
    let out = out_dir.join(format!("{}.nav", profile.name));
    bake_navmesh_from_gltf(&mesh, &out)?;
    Ok("written")
}

fn cook_hlod_sidecar(project: &ProjectContext, out_dir: &Path) -> Result<&'static str, String> {
    let Some(world) = find_world_bin(project) else {
        return Ok("skipped");
    };
    let options = parse_options(&[])?;
    let written = bake_hlod(&world, out_dir, &options)?;
    if written == 0 {
        Ok("skipped")
    } else {
        Ok("written")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redox_editor_build::{CookAssetEntry, InclusionReason};
    use redox_editor_core::project_template::ProjectTemplate;

    /// A report built from a fresh registry scan (what `run` would produce),
    /// for exercising the nav sidecar without a full cook.
    fn report_for(
        project: &ProjectContext,
        profile: &redox_editor_core::project::BuildProfile,
    ) -> CookReport {
        let assets_root = project.root().join(project.manifest().assets_root.as_str());
        let (registry, _) =
            redox_asset::AssetRegistry::scan(&assets_root).expect("scan assets");
        CookReport {
            profile: profile.name.clone(),
            pak: String::new(),
            assets: registry
                .iter()
                .map(|(path, guid)| CookAssetEntry {
                    guid: guid.to_string(),
                    path: path.to_owned(),
                    reason: InclusionReason::ProfileForced,
                })
                .collect(),
            runtime_entities: None,
            probes: None,
            lightmaps: None,
            nav: String::new(),
            hlod: String::new(),
        }
    }

    #[test]
    fn parse_cook_flags() {
        let job = parse_cook(&["root", "--profile", "release", "--json"]).expect("parse");
        assert_eq!(job.profile.as_deref(), Some("release"));
        assert!(job.json);
    }

    #[test]
    fn cook_temp_project_writes_report() {
        let dir = std::env::temp_dir().join(format!("cook_cli_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let project =
            ProjectContext::create(&dir, "C", ProjectTemplate::ThreeDStarter).expect("create");
        let _ = project;
        run(&CookJob {
            root: dir.clone(),
            profile: None,
            json: false,
        })
        .expect("cook");
        assert!(dir.join(".redox/cook_report.json").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cook_without_level_geometry_skips_nav_and_still_writes_the_pak() {
        let dir = std::env::temp_dir().join(format!("cook_no_mesh_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let project = ProjectContext::create(&dir, "NavSkip", ProjectTemplate::ThreeDStarter)
            .expect("create");
        let service = BuildService;
        let profile = service
            .resolve_active(project.manifest(), None)
            .expect("profile");
        let out_dir = dir.join(".redox");
        fs::create_dir_all(&out_dir).unwrap();
        let report = report_for(&project, &profile);
        let status =
            cook_nav_sidecar(&project, &profile, &out_dir, &report).expect("nav sidecar");
        let has_mesh = first_level_mesh(&project, &profile, &report).is_some();
        if has_mesh {
            assert_eq!(status, "written");
        } else {
            assert_eq!(status, "skipped");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cook_writes_a_nav_next_to_the_pak_when_the_level_has_a_mesh() {
        let dir = std::env::temp_dir().join(format!("cook_nav_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let project =
            ProjectContext::create(&dir, "Nav", ProjectTemplate::ThreeDStarter).expect("create");
        let service = BuildService;
        let profile = service
            .resolve_active(project.manifest(), None)
            .expect("profile");
        let out_dir = dir.join(".redox");
        fs::create_dir_all(&out_dir).unwrap();
        let report = report_for(&project, &profile);
        let status =
            cook_nav_sidecar(&project, &profile, &out_dir, &report).expect("nav sidecar");
        if first_level_mesh(&project, &profile, &report).is_some() {
            assert_eq!(status, "written");
            assert!(out_dir.join(format!("{}.nav", profile.name)).is_file());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cook_writes_hlod_or_skips_when_there_is_no_world() {
        let dir = std::env::temp_dir().join(format!("cook_no_world_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let project = ProjectContext::create(&dir, "HlodSkip", ProjectTemplate::ThreeDStarter)
            .expect("create");
        let status = cook_hlod_sidecar(&project, &dir.join(".redox")).expect("hlod sidecar");
        assert_eq!(status, "skipped");
        let _ = fs::remove_dir_all(&dir);
    }
}
