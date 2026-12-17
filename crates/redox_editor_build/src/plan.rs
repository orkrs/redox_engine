//! Dependency closure for cook: which assets are included and why.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use redox_asset::{AssetGuid, AssetRegistry, gltf_dependency_path};
use redox_editor_assets::reference_index::scene_asset_refs;
use redox_editor_assets::{RefResolution, resolve_ref};
use redox_editor_core::project::BuildProfile;
use serde::{Deserialize, Serialize};

/// Why an asset is part of a cook plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InclusionReason {
    /// Referenced directly from the seed scene (transitive scene refs use the same reason).
    DirectFromScene,
    /// Pulled in because `parent` is in the plan (for example a texture inside a glTF).
    ImportedBy {
        /// Parent asset GUID (32 hex digits).
        guid: String,
    },
    /// Forced by the profile (`include_debug_assets` or explicit scene override).
    ProfileForced,
}

/// Assets selected for one cook, with explanations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookPlan {
    /// GUIDs included in the pack, in deterministic order.
    pub assets: Vec<AssetGuid>,
    /// Why each GUID is present.
    pub reasons: HashMap<AssetGuid, InclusionReason>,
}

impl CookPlan {
    /// Whether `guid` is part of the plan.
    pub fn contains(&self, guid: AssetGuid) -> bool {
        self.reasons.contains_key(&guid)
    }
}

/// Builds a cook plan from the profile and a scanned assets registry.
pub fn build_cook_plan(
    _project_root: &Path,
    registry: &AssetRegistry,
    profile: &BuildProfile,
    seed_scene: &Path,
) -> Result<CookPlan, String> {
    let mut reasons: HashMap<AssetGuid, InclusionReason> = HashMap::new();
    let mut queue: VecDeque<(AssetGuid, InclusionReason)> = VecDeque::new();

    let refs = scene_asset_refs(seed_scene).map_err(|e| e.to_string())?;
    // Enqueued-guid set (BUILD-02): a guid enters the queue once, at first
    // discovery, instead of once per referring parent.
    let mut queued: HashSet<AssetGuid> = HashSet::new();
    for sref in refs {
        if let Some(guid) = resolve_to_guid(registry, &sref)?
            && queued.insert(guid)
        {
            queue.push_back((guid, InclusionReason::DirectFromScene));
        }
    }

    let mut add_debug_tree = profile.include_debug_assets;
    loop {
        if queue.is_empty() && add_debug_tree {
            add_debug_tree = false;
            for (path, guid) in registry.iter() {
                if (path.starts_with("debug/") || path.contains("/debug/")) && queued.insert(guid) {
                    queue.push_back((guid, InclusionReason::ProfileForced));
                }
            }
        }
        let Some((guid, reason)) = queue.pop_front() else {
            break;
        };
        if reasons.contains_key(&guid) {
            continue;
        }
        reasons.insert(guid, reason.clone());
        let Some(path) = registry.path_of(guid) else {
            continue;
        };
        for child in gltf_dependencies(registry, path)? {
            if !reasons.contains_key(&child) && queued.insert(child) {
                queue.push_back((
                    child,
                    InclusionReason::ImportedBy {
                        guid: guid.to_string(),
                    },
                ));
            }
        }
    }

    let mut assets: Vec<AssetGuid> = reasons.keys().copied().collect();
    assets.sort_by_key(|guid| guid.0);

    Ok(CookPlan { assets, reasons })
}

fn resolve_to_guid(
    registry: &AssetRegistry,
    sref: &redox_editor_assets::SceneRef,
) -> Result<Option<AssetGuid>, String> {
    match resolve_ref(registry, sref.guid.as_deref(), sref.path.as_deref()) {
        RefResolution::Resolved { guid, .. } | RefResolution::Restored { guid, .. } => {
            Ok(Some(guid))
        }
        RefResolution::Unset => Ok(None),
        // BUILD-01: an explicit reference (guid and/or path present) that does
        // not resolve is a broken cook input, not something to silently skip —
        // the plan would otherwise ship a scene pointing at missing assets.
        // Truly unset slots (both absent) stay skipped via `Unset` above.
        RefResolution::Missing { guid, path } => {
            if guid.is_some() || path.is_some() {
                Err(format!(
                    "missing asset reference (guid {guid:?}, path {path:?})"
                ))
            } else {
                Ok(None)
            }
        }
    }
}

fn gltf_dependencies(registry: &AssetRegistry, path: &str) -> Result<Vec<AssetGuid>, String> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if !ext.eq_ignore_ascii_case("glb") && !ext.eq_ignore_ascii_case("gltf") {
        return Ok(Vec::new());
    }

    // Read the container and metadata, not imported buffer contents or decoded images:
    // dependency discovery must work independently of texture transcoding support.
    let model =
        gltf::Gltf::open(registry.root().join(path)).map_err(|e| format!("glTF {path}: {e}"))?;
    for buffer in model.document.buffers() {
        if matches!(buffer.source(), gltf::buffer::Source::Bin)
            && !model
                .blob
                .as_ref()
                .is_some_and(|blob| blob.len() >= buffer.length())
        {
            return Err(format!("glTF {path}: missing or truncated binary chunk"));
        }
    }

    let root = registry
        .root()
        .canonicalize()
        .map_err(|e| format!("glTF {path}: cannot resolve assets root: {e}"))?;
    let buffers = model
        .document
        .buffers()
        .filter_map(|buffer| match buffer.source() {
            gltf::buffer::Source::Uri(uri) => Some(("buffer", uri)),
            gltf::buffer::Source::Bin => None,
        });
    let images = model
        .document
        .images()
        .filter_map(|image| match image.source() {
            gltf::image::Source::Uri { uri, .. } => Some(("image", uri)),
            gltf::image::Source::View { .. } => None,
        });

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (kind, uri) in buffers.chain(images) {
        if uri.starts_with("data:") {
            continue;
        }
        let context = || format!("glTF {path}: {kind} URI {uri:?}");
        let rel = gltf_dependency_path(path, uri).map_err(|e| format!("{}: {e}", context()))?;
        let guid = registry
            .guid_of(&rel)
            .ok_or_else(|| format!("{}: missing registered asset {rel:?}", context()))?;
        if !seen.insert(guid) {
            continue;
        }
        let dependency = root
            .join(&rel)
            .canonicalize()
            .map_err(|e| format!("{}: cannot resolve {rel:?}: {e}", context()))?;
        if !dependency.starts_with(&root) || !dependency.is_file() {
            return Err(format!(
                "{}: {rel:?} is not a file inside the assets root",
                context()
            ));
        }
        out.push(guid);
    }
    Ok(out)
}

/// Resolves the scene file that seeds a profile closure.
pub fn seed_scene_path(
    project_root: &Path,
    manifest: &redox_editor_core::project::ProjectManifest,
    profile: &BuildProfile,
) -> Result<PathBuf, String> {
    let rel = profile
        .scene
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(manifest.start_scene.as_str());
    if rel.is_empty() {
        return Err("profile has no seed scene and project start_scene is empty".into());
    }
    let path = project_root.join(rel);
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("seed scene {} is missing", path.display()))
    }
}
