//! Asset management subsystem for the RedOx Engine.
//!
//! Provides:
//! - Type-safe [`Handle<T>`] and [`WeakHandle<T>`] for loaded assets
//! - Central [`AssetManager`] (ECS resource) with async loading and path cache
//! - [`AssetLoader`] trait and implementations (e.g. [`ImageLoader`], [`GltfLoader`])
//! - ECS events: [`AssetLoadedEvent`], [`AssetReloadedEvent`], [`AssetLoadFailedEvent`]
//! - Optional hot-reload via [`HotReloadWatcher`]

#![warn(missing_docs)]

pub mod error;
pub mod event;
pub mod guid;
pub mod handle;
pub mod hot_reload;
pub mod loader;
pub mod manager;
pub mod pak;
#[cfg(feature = "pak-fb-index")]
mod pak_index_generated;
pub mod queue;
pub mod storage;
pub mod stream;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod texture_format;
pub mod trace;

pub use error::AssetError;
pub use event::{AssetLoadFailedEvent, AssetLoadedEvent, AssetReloadedEvent};
pub use guid::{
    AssetGuid, AssetMeta, AssetRegistry, DependentRef, ReadOnlyScanReport, RegistryChange,
    RegistryError, ScanReport, content_hash, is_sidecar_or_temp,
};
pub use handle::{AssetId, AssetStatus, Handle, WeakHandle};
pub use hot_reload::{AssetEvent, HotReloadWatcher, ReloadRequest};
pub use loader::{
    AssetLoader, GltfAlphaMode, GltfLoader, GltfMaterialData, GltfMeshData, GltfNodeData,
    GltfSceneData, GltfTextureData, GltfTextureRef, GltfUvTransform, ImageLoader, Ktx2Loader,
    Ktx2Texture, LoadOptions, TextureFormat, gltf_dependency_path, load_scene_from_path, loose_gltf_dependencies, ImportedGltf, read_loose_gltf,
};
#[cfg(feature = "basis")]
pub use loader::{BasisTarget, basis_file_format, basis_file_to_ktx2, uastc_dfd};
#[cfg(feature = "encode")]
pub use loader::{EncodeMode, EncodeOptions, EncodeShape, encode_basis, encode_ktx2};
pub use manager::AssetManager;
pub use pak::{AssetSource, DirSource, PakCompression, PakError, PakReader, PakSource, PakWriter};
pub use queue::{Priority, TaskQueue};
pub use storage::AssetStorage;
pub use stream::{MipReady, StreamInfo, StreamedTexture};
pub use trace::{LoadDiagnostics, LoadSnapshot, LoadTrace};
