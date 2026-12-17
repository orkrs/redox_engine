//! Viewport instances of the shared renderer skinning binding. Authored rig data
//! is shared by file; mutable GPU buffers and pose history are per ECS entity.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use redox_anim::{Pose, SkinnedMesh, SkinnedModel};
use redox_ecs::{Entity, World};
use redox_math::{Aabb, Mat4, Vec3};
use redox_render::{Renderer, SkinnedMeshBinding};

#[derive(Default)]
pub(super) struct ViewportSkinning {
    sources: HashMap<PathBuf, Source>,
    instances: HashMap<Entity, Instance>,
    controls: HashMap<u32, (Entity, SkinnedMesh)>,
    visible_entities: HashSet<Entity>,
    visible_sources: HashSet<PathBuf>,
}

struct Source {
    last_good: Option<Arc<SkinnedModel>>,
    files: Vec<(PathBuf, Option<(u64, SystemTime)>)>,
    next_check: Instant,
    error: Option<String>,
}

struct Instance {
    path: PathBuf,
    rig: Arc<SkinnedModel>,
    sampled: (usize, u32),
    binding: SkinnedMeshBinding,
    local_bounds: Aabb,
    version: u32,
}

pub(super) struct SkinDraw {
    pub slot: usize,
    pub local_bounds: Aabb,
    pub version: u32,
}

impl ViewportSkinning {
    pub fn begin(&mut self, world: Option<&World>) {
        self.visible_entities.clear();
        self.visible_sources.clear();
        self.controls.clear();
        if let Some(world) = world {
            self.controls.extend(world.all_entities().filter_map(|entity| {
                let control = world.get_component::<redox_editor_core::markers::SceneAnimationPreview>(entity)
                    .map(|saved| SkinnedMesh {
                        skeleton: 0,
                        clip: saved.clip.clone(),
                        time: world.get_component::<redox_editor_core::preview_transport::SkinPreviewTransport>(entity)
                            .map_or(saved.time, |transport| transport.sampled_time(saved)),
                    })
                    .or_else(|| world.get_component::<SkinnedMesh>(entity).cloned())?;
                Some((entity.id(), (entity, control)))
            }));
        }
    }

    pub fn finish(&mut self, renderer: &mut Renderer) {
        self.instances.retain(|entity, instance| {
            if self.visible_entities.contains(entity) {
                true
            } else {
                renderer.registry.retire_unmapped_mesh_slot(instance.binding.mesh_slot);
                false
            }
        });
        self.sources.retain(|path, _| self.visible_sources.contains(path));
    }

    pub fn draw(
        &mut self,
        renderer: &mut Renderer,
        id: u32,
        path: &Path,
    ) -> (Option<SkinDraw>, Option<String>) {
        let Some((entity, _)) = self.controls.get(&id) else {
            return (None, None);
        };
        let entity = *entity;
        self.visible_entities.insert(entity);
        self.visible_sources.insert(path.to_path_buf());
        let now = Instant::now();
        let source = self.sources.entry(path.into()).or_insert_with(|| Source {
            last_good: None,
            files: Vec::new(),
            next_check: now,
            error: None,
        });
        let repaired = source.error.is_some()
            && source.files.iter().any(|(file, before)| stamp(file) != *before);
        if now >= source.next_check || repaired {
            source.next_check = now + Duration::from_millis(250);
            if source.files.is_empty() || source.files.iter().any(|(file, old)| stamp(file) != *old) {
                let mut files = redox_asset::loose_gltf_dependencies(path);
                if stamp(path).is_none() {
                    files.extend(source.files.iter().map(|(file, _)| file.clone()));
                }
                files.push(path.to_path_buf());
                files.sort();
                files.dedup();
                source.files = files.into_iter().map(|file| {
                    let before = stamp(&file);
                    (file, before)
                }).collect();
                match load_rig(path) {
                    Ok(rig) => {
                        source.last_good = rig.map(Arc::new);
                        source.error = None;
                    }
                    Err(reason) => source.error = Some(reason),
                }
            }
        }
        let source_error = source.error.clone();
        let rig = source.last_good.clone();
        if rig.is_none() && source_error.is_none() {
            // A valid active scene without a skin is not a failed reimport.
            // Retire any former instance at finish and render the static part.
            self.visible_entities.remove(&entity);
            return (None, None);
        }
        let result = rig.map(|rig| self.update(renderer, entity, path, rig)).transpose();
        match result {
            Ok(draw) => (draw, source_error),
            Err(error) => {
                let last = self.instances.get(&entity).filter(|instance| instance.path == path);
                (last.map(Instance::draw), Some(error))
            }
        }
    }

    fn update(
        &mut self,
        renderer: &mut Renderer,
        entity: Entity,
        path: &Path,
        rig: Arc<SkinnedModel>,
    ) -> Result<SkinDraw, String> {
        let control = &self.controls[&entity.id()].1;
        if !control.time.is_finite() {
            return Err("Skin preview time must be finite".to_string());
        }
        let clip = rig.clips.iter().enumerate().find(|(_, clip)| clip.name == control.clip);
        // Missing after a valid import: use the new rig's bind pose rather
        // than freezing its former animation indefinitely. The scene keeps
        // the authored name so choosing a replacement remains explicit.
        let key = clip.map_or((usize::MAX, 0), |(index, _)| (index, control.time.to_bits()));
        let previous = self.instances.get_mut(&entity);
        let same_rig = previous.as_ref().is_some_and(|instance| {
            instance.path == path && Arc::ptr_eq(&instance.rig, &rig)
        });
        if same_rig && previous.as_ref().is_some_and(|instance| instance.sampled == key) {
            return Ok(previous.unwrap().draw());
        }
        let local = clip.map_or_else(|| rig.skeleton.bind_local_pose(),
            |(_, clip)| clip.sample(&rig.skeleton, control.time, false));
        let matrices = Pose::from_local(&rig.skeleton, &local).skin_matrices(&rig.skeleton);
        let target = deformed_bounds(&rig, &matrices)?;

        if let Some(instance) = previous.as_ref()
            && same_rig
            && instance.binding.bounds.contains_point(target.min)
            && instance.binding.bounds.contains_point(target.max)
        {
            let instance = previous.unwrap();
            if !instance.binding.update(renderer, &matrices) {
                return Err("Skin preview vertex update was rejected".to_string());
            }
            instance.sampled = key;
            instance.local_bounds = target;
            instance.version = instance.version.wrapping_add(1);
            return Ok(instance.draw());
        }

        // If a valid pose leaves the quantisation volume, prepare a replacement
        // before publication. Keep the existing pose/slot if the budget rejects it.
        let bind = rig.geometry.positions.iter().fold(Aabb::empty(), |bounds, point| {
            bounds.expand(Vec3::from(*point))
        });
        let center = bind.center();
        let outside = (center - target.min)
            .max(target.max - center) - bind.half_extents();
        let padding = (0.25 * bind.half_extents().max_element()).max(0.01);
        let margin = outside.max_element().max(0.0) + padding;
        let mut binding = SkinnedMeshBinding::new(renderer, &rig.geometry, margin);
        if binding.mesh_slot == usize::MAX {
            return Err("Skin preview exceeds the mesh GPU budget".to_string());
        }
        if !binding.update(renderer, &matrices) {
            renderer.registry.retire_unmapped_mesh_slot(binding.mesh_slot);
            return Err("Skin preview vertex upload was rejected".to_string());
        }
        let version = previous.map_or(1, |instance| instance.version.wrapping_add(1));
        let instance = Instance {
            path: path.into(), rig, sampled: key, binding, local_bounds: target, version,
        };
        let draw = instance.draw();
        if let Some(old) = self.instances.insert(entity, instance) {
            renderer.registry.retire_unmapped_mesh_slot(old.binding.mesh_slot);
        }
        Ok(draw)
    }
}

impl Instance {
    fn draw(&self) -> SkinDraw {
        SkinDraw {
            slot: self.binding.mesh_slot,
            local_bounds: self.local_bounds,
            version: self.version,
        }
    }
}

fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

pub(crate) fn load_rig(path: &Path) -> Result<Option<SkinnedModel>, String> {
    let (document, buffers, images) = redox_asset::read_loose_gltf(path)
        .map_err(|error| error.to_string())?;
    let mut rigs = redox_anim::gltf_import::from_imported_gltf_editor_preview(&document, &buffers, &images)?;
    if rigs.len() > 1 {
        return Err("Viewport skin preview currently needs one supported skinned mesh".into());
    }
    Ok(rigs.pop())
}

fn deformed_bounds(rig: &SkinnedModel, matrices: &[Mat4]) -> Result<Aabb, String> {
    let (mut positions, mut normals) = (Vec::new(), Vec::new());
    rig.geometry.deform_into(matrices, &mut positions, &mut normals);
    let mut bounds = Aabb::empty();
    for position in positions {
        let point = Vec3::from(position);
        if !point.is_finite() {
            return Err("Skin preview produced non-finite vertices".to_string());
        }
        bounds = bounds.expand(point);
    }
    if bounds.is_empty() {
        return Err("Skin preview has no vertices".to_string());
    }
    Ok(bounds)
}
