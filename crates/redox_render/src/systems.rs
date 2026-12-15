//! ECS components and systems for render integration.
//!
//! Uses [`redox_asset::Handle`] for [`MeshHandle`] and [`MaterialHandle`];
//! sync assets to the render context (e.g. [`sync_assets_to_render`]) before
//! calling [`extract_render_objects`].

use std::collections::{HashMap, HashSet};

use redox_asset::{AssetId, Handle};
use redox_ecs::{Entity, World};
use redox_math::{GlobalTransform, Mat4, Vec3};
use redox_reflect::{Reflect, ReflectError, ReflectValue};

use crate::asset_types::{MaterialData, MeshData};
use crate::context::RenderContext;
use crate::renderer::Renderer;

pub use redox_math::Transform;

// ---------------------------------------------------------------------------
// Components (handle-based)
// ---------------------------------------------------------------------------

/// Handle to a mesh asset. Resolved to a GPU mesh index by [`RenderContext`].
///
/// The reflected form carries no asset path yet: a [`Handle`] knows only its id, and the path
/// lives in the asset manager. Until asset references by path or GUID exist, a saved handle
/// is written with an empty path and restored as an unchanged handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshHandle(pub Handle<MeshData>);

impl Default for MeshHandle {
    /// The unset handle: asset id 0 is never handed out by `AssetId::next`.
    fn default() -> Self {
        Self(Handle::new(AssetId(0)))
    }
}

impl Reflect for MeshHandle {
    fn type_name() -> &'static str {
        "MeshHandle"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::handle(Self::type_name(), None)
    }

    fn apply(&mut self, _value: &ReflectValue) -> Result<(), ReflectError> {
        Ok(())
    }
}

/// Stores the **previous frame's model matrix** for TAA velocity generation.
///
/// Add this component alongside [`Transform`] on any entity that should
/// contribute accurate per-object motion vectors.  Update it once per frame
/// (after rendering, before moving the object):
/// ```rust,ignore
/// // at the end of the Update stage
/// if let Some(prev) = world.get_component_mut::<PreviousTransform>(entity) {
///     prev.matrix = current_transform.matrix();
/// }
/// ```
/// Without this component the velocity pass assumes the object was stationary,
/// which is correct for static geometry but may produce slight ghosting on fast
/// moving objects.
#[derive(Clone, Copy, Debug)]
pub struct PreviousTransform {
    /// Model matrix from the previous frame.
    pub matrix: Mat4,
}

impl PreviousTransform {
    /// Creates an object with the given model matrix.
    pub fn new(matrix: Mat4) -> Self {
        Self { matrix }
    }
}

/// Handle to a material asset. Resolved to a GPU material index by [`RenderContext`].
///
/// Reflected like [`MeshHandle`]: no asset path is written yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MaterialHandle(pub Handle<MaterialData>);

impl Default for MaterialHandle {
    /// The unset handle: asset id 0 is never handed out by `AssetId::next`.
    fn default() -> Self {
        Self(Handle::new(AssetId(0)))
    }
}

impl Reflect for MaterialHandle {
    fn type_name() -> &'static str {
        "MaterialHandle"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::handle(Self::type_name(), None)
    }

    fn apply(&mut self, _value: &ReflectValue) -> Result<(), ReflectError> {
        Ok(())
    }
}

/// One named material-graph parameter override (F5-03): the entity-local
/// value for the graph `Param` node with this name.
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialParamOverride {
    /// Graph `Param` node name this value binds to.
    pub name: String,
    /// Parameter value (vec4 channels; graph types read what they need).
    pub value: [f32; 4],
}

impl Reflect for MaterialParamOverride {
    fn type_name() -> &'static str {
        "MaterialParamOverride"
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![
                ("name".into(), ReflectValue::String(self.name.clone())),
                (
                    "value".into(),
                    ReflectValue::List(
                        self.value
                            .iter()
                            .map(|v| ReflectValue::F64(f64::from(*v)))
                            .collect(),
                    ),
                ),
            ],
        }
    }

    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError> {
        if let Some(name) = value.field("name").and_then(ReflectValue::as_string) {
            self.name = name.to_string();
        }
        if let Some(ReflectValue::List(parts)) = value.field("value") {
            for (i, part) in parts.iter().enumerate().take(4) {
                if let Some(v) = part.as_f32() {
                    self.value[i] = v;
                }
            }
        }
        Ok(())
    }
}

/// Per-entity material parameter overrides (F5-03), layered over the
/// asset-level graph `Param` defaults of the entity's material.
///
/// Overrides are keyed by parameter *name*, so reordering graph nodes does
/// not rebind them; unknown names are ignored at resolve time. Entities
/// sharing one material handle but carrying different overrides render
/// through different managed material slots (see
/// `Renderer::material_slot_with_overrides`); entities without this
/// component (or with an empty one) use the shared base slot unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MaterialParamOverrides {
    /// Overrides in user order (later entries win on duplicate names).
    pub values: Vec<MaterialParamOverride>,
}

impl MaterialParamOverrides {
    /// Creates an override set from explicit entries.
    pub fn new(values: Vec<MaterialParamOverride>) -> Self {
        Self { values }
    }

    /// Whether no overrides are present.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Value bound to `name`, if any (last entry wins).
    pub fn get(&self, name: &str) -> Option<&[f32; 4]> {
        self.values
            .iter()
            .rev()
            .find(|o| o.name == name)
            .map(|o| &o.value)
    }

    /// Sets the override for `name`, replacing any existing entry.
    pub fn set(&mut self, name: impl Into<String>, value: [f32; 4]) {
        let name = name.into();
        if let Some(existing) = self.values.iter_mut().rev().find(|o| o.name == name) {
            existing.value = value;
        } else {
            self.values.push(MaterialParamOverride { name, value });
        }
    }
}

impl Reflect for MaterialParamOverrides {
    fn type_name() -> &'static str {
        "MaterialParamOverrides"
    }

    fn reflect_schema() -> redox_reflect::ReflectSchema {
        use redox_reflect::meta::{FieldMeta, TypeMeta};
        use redox_reflect::{ReflectField, ReflectSchema};
        ReflectSchema {
            type_name: Self::type_name(),
            fields: vec![ReflectField {
                name: "values",
                type_name: "Vec<MaterialParamOverride>",
                meta: FieldMeta {
                    label: Some("Overrides"),
                    tooltip: Some("Per-entity material graph parameter overrides, by name"),
                    ..Default::default()
                },
            }],
            meta: TypeMeta {
                category: Some("Material"),
                tooltip: Some("Overrides this entity's material graph parameters"),
                ..Default::default()
            },
        }
    }

    fn to_value(&self) -> ReflectValue {
        ReflectValue::Struct {
            type_name: Self::type_name().into(),
            fields: vec![(
                "values".into(),
                ReflectValue::List(self.values.iter().map(Reflect::to_value).collect()),
            )],
        }
    }

    fn apply(&mut self, value: &ReflectValue) -> Result<(), ReflectError> {
        if let Some(ReflectValue::List(items)) = value.field("values") {
            self.values.clear();
            for item in items {
                let mut entry = MaterialParamOverride {
                    name: String::new(),
                    value: [0.0; 4],
                };
                entry.apply(item)?;
                self.values.push(entry);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Per-frame render data
// ---------------------------------------------------------------------------

/// Temporary structure built each frame during the `RenderPrep` stage.
#[derive(Clone, Debug)]
pub struct RenderObject {
    /// Stable per-object key (the entity index when extracted from ECS). Used to match
    /// the same object across frames for shadow invalidation; must be unique among objects
    /// that cast dynamic shadows.
    pub id: u32,
    /// How the object's shadow is cached by the virtual shadow map.
    pub shadow_class: crate::shadow::ShadowClass,
    /// True when the geometry deforms (skinning, morph targets, WPO) without necessarily moving
    /// its model matrix. Its shadow pages are refreshed while the deformation changes.
    pub deforms: bool,
    /// Version of the deformation (see `SkinnedMeshBinding::pose_version`); bumped whenever the
    /// pose changes. Only read when `deforms` is set.
    pub pose_version: u32,
    /// Model matrix of the object.
    pub model_matrix: Mat4,
    /// Object color (rgba).
    pub color: [f32; 4],
    /// Index of the mesh slot to draw.
    pub mesh_index: usize,
    /// Index of the material slot to draw with.
    pub material_index: usize,
    /// World-space AABB (Arvo-transformed), used by frustum culling.
    pub bounds: redox_math::Aabb,
}

/// Reusable per-frame render object list (insert as a World resource).
///
/// Populate via [`extract_render_objects_into`] in `RenderPrep`, then
/// `mem::take` in `Render` — see `dino_runner` / `shadow_probe` patterns.
#[derive(Default)]
pub struct FrameRenderObjects(pub Vec<RenderObject>);

// ---------------------------------------------------------------------------
// Systems
// ---------------------------------------------------------------------------

/// Legacy base color of a material slot, or opaque white when unregistered.
fn legacy_color(renderer: &Renderer, material_index: usize) -> [f32; 4] {
    match renderer.registry.legacy_material(material_index) {
        Some(mat) => [mat.base_color.x, mat.base_color.y, mat.base_color.z, 1.0],
        None => [1.0, 1.0, 1.0, 1.0],
    }
}

/// Builds one [`RenderObject`] from the entity's current components.
fn build_render_object(
    world: &World,
    renderer: &Renderer,
    entity: Entity,
    transform: &Transform,
    mesh_index: usize,
    material_index: usize,
) -> RenderObject {
    let model_matrix = world
        .get_component::<GlobalTransform>(entity)
        .map(|g| g.matrix)
        .unwrap_or_else(|| transform.matrix());
    let bounds = renderer
        .get_mesh_bounds(mesh_index)
        .map(|b| b.transform(model_matrix))
        .unwrap_or_else(redox_math::Aabb::empty);

    RenderObject {
        id: entity.id(),
        shadow_class: crate::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix,
        mesh_index,
        material_index,
        color: legacy_color(renderer, material_index),
        bounds,
    }
}

/// Resolves the material slot for one entity: the shared base slot for its
/// material handle, or a cached override slot when the entity carries
/// non-empty [`MaterialParamOverrides`] (F5-03). `None` when the handle has
/// not been uploaded yet.
fn resolve_material_slot(
    world: &World,
    renderer: &mut Renderer,
    entity: Entity,
    material: &MaterialHandle,
) -> Option<usize> {
    let base = renderer.get_material_index(material.0)?;
    match world.get_component::<MaterialParamOverrides>(entity) {
        Some(overrides) if !overrides.is_empty() => {
            Some(renderer.material_slot_with_overrides(base, &overrides.values))
        }
        _ => Some(base),
    }
}

/// Extracts render data into `out`, clearing it first.
///
/// Uses an archetype query over `(Transform, MeshHandle, MaterialHandle)` so
/// work scales with renderables, not total entity count. Takes `&mut
/// Renderer` because per-entity material overrides may create/cache GPU
/// slots (F5-03); a `&RenderContext` deref-mut coerces to it.
pub fn extract_render_objects_into(
    world: &World,
    renderer: &mut Renderer,
    out: &mut Vec<RenderObject>,
) {
    out.clear();
    for (entity, transform, mesh, material) in world
        .query::<(Entity, &Transform, &MeshHandle, &MaterialHandle)>()
        .iter(world)
    {
        if world.get_component::<redox_ecs::Inactive>(entity).is_some() {
            continue;
        }
        let Some(mesh_index) = renderer.get_mesh_index(mesh.0) else {
            continue;
        };
        let Some(material_index) = resolve_material_slot(world, renderer, entity, material) else {
            continue;
        };
        out.push(build_render_object(
            world,
            renderer,
            entity,
            transform,
            mesh_index,
            material_index,
        ));
    }
}

/// Extracts render data from the ECS world. Entities with [`MeshHandle`] and
/// [`MaterialHandle`] are included only if the render context has already
/// uploaded those assets (e.g. after [`sync_assets_to_render`]).
pub fn extract_render_objects(world: &World, renderer: &mut Renderer) -> Vec<RenderObject> {
    let mut render_objects = Vec::new();
    extract_render_objects_into(world, renderer, &mut render_objects);
    render_objects
}

/// Cached entry of [`RenderExtractCache`]: the built object plus the inputs
/// that produced it, so a later frame can prove reuse is exact.
struct CachedEntry {
    object: RenderObject,
    mesh: MeshHandle,
    material: MaterialHandle,
    transform_tick: u32,
    global_tick: u32,
    overrides_tick: u32,
    mesh_index: usize,
    material_index: usize,
}

/// Incremental render-object extraction (F4-05).
///
/// [`extract_render_objects_into`] rebuilds every [`RenderObject`] each call
/// (bounds transform, material color lookup, matrix composition). For a
/// mostly-static scene that is pure waste, so per-frame callers keep one of
/// these and reuse entries whose inputs are provably unchanged: same entity,
/// same mesh/material handles, same resolved slots, same legacy color, and
/// same `Transform`/`GlobalTransform` change ticks
/// ([`World::component_tick`]). Any ECS mutation bumps the component tick, so
/// a stale reuse is impossible through public APIs; the counters
/// ([`Self::rebuilds`]/[`Self::reuses`]) make the saving observable in tests.
#[derive(Default)]
pub struct RenderExtractCache {
    entries: HashMap<Entity, CachedEntry>,
    /// Reused "yielded this extract" set (F12-06): cleared per call,
    /// capacity persists across frames.
    yielded_scratch: HashSet<Entity>,
    rebuilds: u64,
    reuses: u64,
}

impl RenderExtractCache {
    /// Creates an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Objects rebuilt from scratch since creation.
    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// Objects served from the cache since creation.
    pub fn reuses(&self) -> u64 {
        self.reuses
    }

    /// Entries currently retained.
    pub fn cached(&self) -> usize {
        self.entries.len()
    }

    /// Drops every entry and resets both counters.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.rebuilds = 0;
        self.reuses = 0;
    }

    /// Extracts into `out` (cleared first), reusing unchanged entries.
    /// Entries for entities no longer yielded (despawned, deactivated, or
    /// unresolvable) are pruned.
    pub fn extract(&mut self, world: &World, renderer: &mut Renderer, out: &mut Vec<RenderObject>) {
        out.clear();
        self.yielded_scratch.clear();
        let yielded = &mut self.yielded_scratch;

        for (entity, transform, mesh, material) in world
            .query::<(Entity, &Transform, &MeshHandle, &MaterialHandle)>()
            .iter(world)
        {
            if world.get_component::<redox_ecs::Inactive>(entity).is_some() {
                continue;
            }
            let Some(mesh_index) = renderer.get_mesh_index(mesh.0) else {
                continue;
            };
            let Some(material_index) = resolve_material_slot(world, renderer, entity, material)
            else {
                continue;
            };
            yielded.insert(entity);

            let transform_tick = world.component_tick::<Transform>(entity).unwrap_or(0);
            let global_tick = world.component_tick::<GlobalTransform>(entity).unwrap_or(0);
            let overrides_tick = world
                .component_tick::<MaterialParamOverrides>(entity)
                .unwrap_or(0);
            let color = legacy_color(renderer, material_index);

            let valid = self.entries.get(&entity).is_some_and(|c| {
                c.mesh == *mesh
                    && c.material == *material
                    && c.transform_tick == transform_tick
                    && c.global_tick == global_tick
                    && c.overrides_tick == overrides_tick
                    && c.mesh_index == mesh_index
                    && c.material_index == material_index
                    && c.object.color == color
            });
            if valid {
                let entry = self.entries.get(&entity).expect("validity checked above");
                out.push(entry.object.clone());
                self.reuses += 1;
                continue;
            }

            let object = build_render_object(
                world,
                renderer,
                entity,
                transform,
                mesh_index,
                material_index,
            );
            self.entries.insert(
                entity,
                CachedEntry {
                    object: object.clone(),
                    mesh: *mesh,
                    material: *material,
                    transform_tick,
                    global_tick,
                    overrides_tick,
                    mesh_index,
                    material_index,
                },
            );
            self.rebuilds += 1;
            out.push(object);
        }

        self.entries.retain(|entity, _| yielded.contains(entity));
    }
}

/// Syncs loaded assets from the asset manager into the render context.
///
/// Call each frame after `asset_manager.update(world)`. For each handle in the
/// given slices, if the asset is ready and not yet in the render context, uploads
/// it (mesh, texture, or material). Texture handles should be synced before
/// material handles that reference them.
pub fn sync_assets_to_render(
    render_ctx: &mut RenderContext,
    asset_manager: &redox_asset::AssetManager,
    mesh_handles: &[Handle<MeshData>],
    texture_handles: &[Handle<crate::asset_types::TextureData>],
    material_handles: &[Handle<MaterialData>],
) {
    for &handle in mesh_handles {
        if render_ctx.get_mesh_index(handle).is_some() {
            continue;
        }
        if let Some(mesh) = asset_manager.get(handle) {
            render_ctx.add_mesh_from_asset(handle, mesh);
        }
    }

    for &handle in texture_handles {
        if render_ctx.get_texture_index(handle).is_some() {
            continue;
        }
        if let Some(img) = asset_manager.get(handle) {
            let _ =
                render_ctx.add_texture_from_asset(handle, img, &format!("tex_{:?}", handle.id()));
        }
    }

    for &handle in material_handles {
        if render_ctx.get_material_index(handle).is_some() {
            continue;
        }
        if let Some(data) = asset_manager.get(handle) {
            render_ctx.add_material_from_asset(handle, data);
        }
    }
}

/// Uploads ready KTX2 textures that are not in the render context yet. Call it together with
/// [`sync_assets_to_render`], before the materials that use them.
pub fn sync_ktx2_textures_to_render(
    render_ctx: &mut crate::Renderer,
    asset_manager: &redox_asset::AssetManager,
    handles: &[Handle<redox_asset::Ktx2Texture>],
) {
    for &handle in handles {
        if render_ctx
            .get_texture_index(Handle::new(handle.id()))
            .is_some()
        {
            continue;
        }
        if let Some(ktx) = asset_manager.get(handle) {
            render_ctx.add_ktx2_texture_from_asset(handle, ktx, &format!("ktx2_{:?}", handle.id()));
        }
    }
}

/// Syncs `VirtualMesh` ECS entities and runs CPU/GPU culling for VG.
///
/// Register on `redox_core::Stage::RenderPrep` before extracting render objects.
pub fn prepare_vg_frame(world: &mut redox_ecs::World, render_ctx: &mut RenderContext) {
    render_ctx.prepare_vg_frame(world);
}

/// Registers a skinned model's material (F7-01) on the renderer and returns
/// its material slot, for use in [`RenderObject::material_index`].
///
/// Uploads the model's referenced images (base colour as sRGB, normal/MR
/// linear) and builds one material from the model's single v1 material
/// (factors + textures). Returns `None` when the model carries no material;
/// callers fall back to a solid material. Uploads are not cached: calling
/// this once per model at setup is the intended use.
pub fn register_skinned_material(
    renderer: &mut Renderer,
    model: &redox_anim::SkinnedModel,
) -> Option<usize> {
    let material = model.materials.first()?;
    let mut upload = |index: Option<usize>, srgb: bool, label: &str| -> Option<usize> {
        let image = index.and_then(|i| model.images.get(i))?;
        renderer
            .upload_texture_rgba(&image.rgba, image.width, image.height, label, srgb)
            .ok()
    };
    let base_color = Vec3::new(
        material.base_color[0],
        material.base_color[1],
        material.base_color[2],
    );
    let mut mat = match upload(material.base_color_image, true, "skin_albedo") {
        Some(tex) => crate::material::Material::textured(base_color, tex),
        None => crate::material::Material::solid(base_color),
    };
    mat.roughness = material.roughness;
    mat.metallic = material.metallic;
    if let Some(tex) = upload(material.normal_image, false, "skin_normal") {
        mat = mat.with_normal(tex);
    }
    if let Some(tex) = upload(material.metallic_roughness_image, false, "skin_mr") {
        mat = mat.with_mr(tex);
    }
    Some(renderer.add_material(mat))
}
