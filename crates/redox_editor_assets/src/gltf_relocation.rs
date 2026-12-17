//! Rebase a moved glTF document's relative file URIs without moving any dependency.

use std::path::Path;

pub(crate) fn rebased_contents(
    root: &Path,
    from: &str,
    to: &str,
) -> Result<Option<Vec<u8>>, String> {
    let source = Path::new(from);
    let destination = Path::new(to);
    if source.parent() == destination.parent() {
        return Ok(None);
    }
    let extension = source.extension().and_then(|ext| ext.to_str()).unwrap_or_default();
    if !matches!(extension.to_ascii_lowercase().as_str(), "gltf" | "glb") {
        return Ok(None);
    }
    if !redox_asset::pak::is_valid_entry_name(from)
        || !redox_asset::pak::is_valid_entry_name(to)
        || from.contains('\0')
        || to.contains('\0')
        || !destination.extension().and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err("give a project-relative destination with the original extension".into());
    }
    let full_source = root.join(source);
    if extension.eq_ignore_ascii_case("glb") {
        if !redox_asset::loose_gltf_dependencies(&full_source).is_empty() {
            return Err("GLB with external files cannot be moved between folders yet".into());
        }
        return Ok(None);
    }

    let bytes = std::fs::read(&full_source).map_err(|error| error.to_string())?;
    let mut document: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| error.to_string())?;
    let mut changed = false;
    let mut has_external = false;
    let canonical_root = root.canonicalize().map_err(|error| error.to_string())?;
    let base = to.rsplit_once('/').map_or("", |(base, _)| base);
    let base: Vec<_> = base.split('/').filter(|part| !part.is_empty()).collect();
    for collection in ["buffers", "images"] {
        let Some(items) = document.get_mut(collection).and_then(serde_json::Value::as_array_mut) else {
            continue;
        };
        for item in items {
            let Some(uri) = item.get_mut("uri") else { continue };
            let old = uri.as_str().ok_or("invalid glTF URI")?;
            if old.starts_with("data:") {
                continue;
            }
            has_external = true;
            let target = redox_asset::gltf_dependency_path(from, old)
                .map_err(|error| format!("{old:?}: {error}"))?;
            let actual = root.join(&target).canonicalize()
                .map_err(|error| format!("missing dependency {target:?}: {error}"))?;
            if !actual.starts_with(&canonical_root) || !actual.is_file() {
                return Err(format!("dependency {target:?} is not a project file"));
            }
            let parts: Vec<_> = target.split('/').collect();
            let common = base.iter().zip(&parts).take_while(|(a, b)| a == b).count();
            let rebased = std::iter::repeat_n("..".to_string(), base.len() - common)
                .chain(parts[common..].iter().map(|part| urlencoding::encode(part).into_owned()))
                .collect::<Vec<_>>().join("/");
            // Ensure the same logical asset, not a destination namesake, is selected.
            if redox_asset::gltf_dependency_path(to, &rebased) != Ok(target) {
                return Err("could not preserve dependency after rebasing".into());
            }
            changed |= rebased != old;
            *uri = serde_json::Value::String(rebased);
        }
    }
    if has_external {
        // Reject partial buffers and invalid images before any filesystem mutation.
        redox_asset::read_loose_gltf(&full_source).map_err(|error| error.to_string())?;
    }
    if !changed {
        return Ok(None);
    }
    serde_json::to_vec_pretty(&document).map(Some).map_err(|error| error.to_string())
}
