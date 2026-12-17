//! Resolve every glTF byte stream from the caller-provided asset source.

use std::borrow::Cow;

use crate::error::AssetError;
use crate::pak::{AssetSource, is_valid_entry_name};

use super::{ImportedGltf, normalize};

/// Resolves a local glTF buffer/image URI to a portable asset-source name.
///
/// The model name is already relative to the assets root and uses slash
/// separators. Embedded data URLs are handled separately by the importer.
/// This function is also used by the cooker to include exactly these names.
pub fn gltf_dependency_path(model: &str, uri: &str) -> Result<String, &'static str> {
    if !is_valid_entry_name(model) || model.contains('\0') {
        return Err("invalid logical model path");
    }
    if uri.is_empty() || uri.contains([':', '?', '#']) {
        return Err("only local relative file URIs can be resolved");
    }
    // Same path decoding as glTF's filesystem importer, not form encoding.
    let decoded = urlencoding::decode(uri).map_err(|_| "invalid UTF-8 in percent-encoded URI")?;
    if decoded.starts_with('/') || decoded.ends_with('/') || decoded.contains(['\\', ':', '\0']) {
        return Err("URI is not a portable assets path");
    }
    let base = model.rsplit_once('/').map_or("", |(base, _)| base);
    let mut segments: Vec<_> = base
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    for segment in decoded.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments
                    .pop()
                    .ok_or("URI does not point inside the assets root")?;
            }
            name => segments.push(name),
        }
    }
    let path = segments.join("/");
    if !is_valid_entry_name(&path) {
        return Err("URI does not name a portable asset file");
    }
    Ok(path)
}

pub(super) fn import(
    model: &str,
    bytes: &[u8],
    source: &dyn AssetSource,
) -> Result<ImportedGltf, AssetError> {
    let parse_error = |e| AssetError::Gltf(format!("glTF {model:?}: {e}"));
    let gltf::Gltf { document, mut blob } = match gltf::Gltf::from_slice(bytes) {
        Ok(gltf) => gltf,
        Err(error) => {
            let fixed =
                normalize::fix_tex_coord_minus_one(bytes).ok_or_else(|| parse_error(error))?;
            gltf::Gltf::from_slice(&fixed).map_err(parse_error)?
        }
    };
    let mut buffers = Vec::new();
    for buffer in document.buffers() {
        let mut bytes = match buffer.source() {
            gltf::buffer::Source::Bin => blob
                .take()
                .ok_or_else(|| AssetError::Gltf(format!("glTF {model:?}: missing binary chunk")))?,
            gltf::buffer::Source::Uri(uri) => read_uri(model, uri, source)?.0,
        };
        if bytes.len() < buffer.length() {
            return Err(AssetError::Gltf(format!(
                "glTF {model:?}: buffer {} requires {} bytes, found {}",
                buffer.index(),
                buffer.length(),
                bytes.len()
            )));
        }
        // Match gltf::import_buffers' 4-byte alignment for accessor data.
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        buffers.push(gltf::buffer::Data(bytes));
    }

    let mut images = Vec::new();
    for image in document.images() {
        let (encoded, mime) = match image.source() {
            gltf::image::Source::Uri { uri, mime_type } => {
                let (data, uri_mime) = read_uri(model, uri, source)?;
                (Cow::Owned(data), mime_type.or(uri_mime))
            }
            gltf::image::Source::View { view, mime_type } => {
                let data = view
                    .offset()
                    .checked_add(view.length())
                    .and_then(|end| {
                        buffers
                            .get(view.buffer().index())?
                            .0
                            .get(view.offset()..end)
                    })
                    .ok_or_else(|| {
                        AssetError::Gltf(format!(
                            "glTF {model:?}: image {} is outside its buffer",
                            image.index()
                        ))
                    })?;
                (Cow::Borrowed(data), Some(mime_type))
            }
        };
        let decoded = match mime {
            Some("image/png") => {
                image::load_from_memory_with_format(&encoded, image::ImageFormat::Png)
            }
            Some("image/jpeg") => {
                image::load_from_memory_with_format(&encoded, image::ImageFormat::Jpeg)
            }
            _ => image::load_from_memory(&encoded),
        }
        .map_err(|e| AssetError::Gltf(format!("glTF {model:?}: image {}: {e}", image.index())))?
        .into_rgba8();
        let (width, height) = decoded.dimensions();
        images.push(gltf::image::Data {
            pixels: decoded.into_raw(),
            format: gltf::image::Format::R8G8B8A8,
            width,
            height,
        });
    }
    Ok((document, buffers, images))
}

fn read_uri<'a>(
    model: &str,
    uri: &'a str,
    source: &dyn AssetSource,
) -> Result<(Vec<u8>, Option<&'a str>), AssetError> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (mime, payload) = data
            .split_once(";base64,")
            .ok_or_else(|| AssetError::Gltf(format!("glTF {model:?}: expected base64 data URI")))?;
        let bytes = base64::decode(payload).map_err(|e| {
            AssetError::Gltf(format!(
                "glTF {model:?}: could not decode base64 data URI: {e}"
            ))
        })?;
        let mime = mime.split(';').next().filter(|mime| !mime.is_empty());
        return Ok((bytes, mime));
    }
    let path = gltf_dependency_path(model, uri)
        .map_err(|e| AssetError::Gltf(format!("glTF {model:?}: URI {uri:?}: {e}")))?;
    let bytes = source
        .read(&path)
        .map_err(|e| AssetError::Gltf(format!("glTF {model:?}: cannot read {path:?}: {e}")))?;
    Ok((bytes, None))
}
