//! Asset loader trait and concrete loaders.
//!
//! Loaders turn raw bytes (from disk or network) into in-memory asset data.
//! The manager is responsible for reading the file and passing the bytes to
//! the appropriate loader based on file extension.

#[cfg(feature = "basis")]
pub(crate) mod basis;
mod gltf_loader;
mod image_loader;
mod ktx2_loader;

#[cfg(feature = "basis")]
pub use basis::{BasisTarget, basis_file_format, basis_file_to_ktx2, uastc_dfd};
#[cfg(feature = "encode")]
pub use basis::{EncodeMode, EncodeOptions, EncodeShape, encode_basis, encode_ktx2};
pub use gltf_loader::{
    GltfAlphaMode, GltfLoader, GltfMaterialData, GltfMeshData, GltfNodeData, GltfSceneData,
    GltfTextureData, GltfTextureRef, GltfUvTransform, gltf_dependency_path, load_scene_from_path, loose_gltf_dependencies, ImportedGltf, read_loose_gltf,
};
pub use image_loader::ImageLoader;
#[cfg(any(test, feature = "testing"))]
pub use ktx2_loader::ktx2_container;
pub(crate) use ktx2_loader::zstd_decode as zstd_decode_level;
pub use ktx2_loader::{Ktx2Loader, Ktx2Texture, LoadOptions, TextureFormat};

use crate::error::AssetError;

/// Trait for loading an asset of type `T` from raw bytes or a filesystem path.
pub trait AssetLoader: Send + Sync + 'static {
    /// The output asset type.
    type Asset: Send + Sync + 'static;

    /// Loads the asset from the given bytes.
    fn load(&self, bytes: &[u8]) -> Result<Self::Asset, AssetError>;

    /// Loads from a filesystem path (default: read bytes already provided).
    /// glTF uses this to resolve sibling `.bin` / `.png` URIs.
    fn load_from_path(
        &self,
        path: &std::path::Path,
        bytes: &[u8],
    ) -> Result<Self::Asset, AssetError> {
        let _ = path;
        self.load(bytes)
    }

    /// Loads bytes supplied by an asset source, with an optional mechanism to
    /// read related assets from that same source. The default uses only bytes
    /// and never consults the loose filesystem.
    fn load_from_source(
        &self,
        logical_path: &str,
        bytes: &[u8],
        source: &dyn crate::pak::AssetSource,
    ) -> Result<Self::Asset, AssetError> {
        let _ = (logical_path, source);
        self.load(bytes)
    }

    /// File extensions this loader supports (e.g. `["png", "jpg"]`).
    fn extensions(&self) -> Vec<&'static str>;
}
