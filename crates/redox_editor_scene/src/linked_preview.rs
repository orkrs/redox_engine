//! Read-only editor hydration of standalone authored branches from live scene files.
use std::{collections::{HashMap, HashSet}, fs, path::{Path, Component}};
use redox_ecs::World;
use redox_math::Transform;
use redox_reflect::{Reflect, ReflectValue, TypeRegistry};
use redox_scene::{EntityGuid, ParentRef};
use serde::{Deserialize, Serialize};
use crate::{LoadReport, SceneError, format::{SceneFile, SCENE_FORMAT_VERSION}, document::{load_scene_preview, struct_type_name}};

/// Persistent instance input. Explicit identity mapping keeps actors stable across open.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkedPreviewInstance {
    /// File name relative to the preview document's directory.
    pub source: String,
    /// Source actor to instance actor IDs; all source entities must be mapped.
    pub actors: Vec<(EntityGuid, EntityGuid)>,
    /// Optional local translation on the one root; preserves rotation and scale.
    pub root_translation: Option<[f32; 3]>,
}

/// A linked preview document. It stores references and overrides, not source snapshots.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkedPreview {
    /// Independently hydrated instances.
    pub instances: Vec<LinkedPreviewInstance>,
}

fn invalid(reason: impl Into<String>) -> SceneError {
    SceneError::Invalid { reason: reason.into() }
}

/// Open a linked RON preview in a viewport world. This is not a writable SceneDocument.
/// On success replaces the entire dedicated preview world (including resources).
/// Do not pass an active editor or runtime world. A failure leaves it unchanged.
pub fn open_linked_preview(
    path: &Path,
    registry: &TypeRegistry,
    world: &mut World,
) -> Result<LoadReport, SceneError> {
    let (_, preview)=read_preview(path)?;
    let (staged,report)=hydrate(path,&preview,registry)?;
    *world=staged;
    Ok(report)
}

fn read_preview(path: &Path) -> Result<(Vec<u8>, LinkedPreview),SceneError> {
    let bytes=fs::read(path).map_err(|e| invalid(e.to_string()))?;
    let preview=ron::de::from_bytes(&bytes).map_err(|e| invalid(e.to_string()))?;
    Ok((bytes, preview))
}

fn checked_source(dir:&Path, name:&str) -> Result<std::path::PathBuf,SceneError> {
    let path=Path::new(name);
    if !matches!(path.components().collect::<Vec<_>>().as_slice(), [Component::Normal(_)])
        || !name.ends_with(".scene.ron") {
        return Err(invalid("linked source must be a sibling .scene.ron"));
    }
    let source=dir.join(path).canonicalize().map_err(|e| invalid(format!("{name}: {e}")))?;
    if source.parent()!=Some(dir) { return Err(invalid("linked source must remain in the preview directory")); }
    Ok(source)
}

fn read_source(source:&Path) -> Result<SceneFile,SceneError> {
    let text=fs::read_to_string(source).map_err(|e| invalid(e.to_string()))?;
    let scene:SceneFile=ron::from_str(&text).map_err(|e| invalid(e.to_string()))?;
    if scene.format_version != SCENE_FORMAT_VERSION {
        return Err(invalid("linked source must use the current scene format"));
    }
    Ok(scene)
}

fn hydrate(path:&Path, preview:&LinkedPreview, registry:&TypeRegistry) -> Result<(World,LoadReport),SceneError> {
    let dir = path.parent().ok_or_else(|| invalid("no linked preview directory"))?
        .canonicalize().map_err(|e| invalid(e.to_string()))?;
    let mut expanded = SceneFile {
        format_version: SCENE_FORMAT_VERSION, name: "Linked preview".into(), entities: vec![],
    };
    let mut ids = HashSet::new();
    let mut sources = HashMap::new();
    for instance in &preview.instances {
        let source=checked_source(&dir,&instance.source)?;
        if !sources.contains_key(&source) {
            sources.insert(source.clone(),read_source(&source)?);
        }
        let list = &sources[&source].entities;
        let mapping: HashMap<_,_> = instance.actors.iter().copied().collect();
        if mapping.len()!=instance.actors.len() || mapping.len()!=list.len() {
            return Err(invalid("linked source actor roster changed or has ambiguous mapping"));
        }
        let mut roots=0;
        let mut parents=HashMap::new();
        let mut seen_sources=HashSet::new();
        for mut entry in list.iter().cloned() {
            let prior=entry.guid.ok_or_else(|| invalid("linked actor has no stable GUID"))?;
            let target=*mapping.get(&prior).ok_or_else(|| invalid("linked actor is not mapped"))?;
            if !seen_sources.insert(prior) || !ids.insert(target) {
                return Err(invalid("duplicate linked actor GUID"));
            }
            entry.guid=Some(target);
            let mut parent_count=0;
            for field in &mut entry.components {
                if struct_type_name(field)? == ParentRef::type_name() {
                    let ParentRef(parent)=ParentRef::from_value(field).ok_or_else(|| invalid("invalid linked parent reference"))?;
                    let mapped=*mapping.get(&parent).ok_or_else(|| invalid("linked parent is outside source"))?;
                    *field=ParentRef(mapped).to_value();
                    parents.insert(target,mapped);
                    parent_count+=1;
                }
            }
            if parent_count>1 { return Err(invalid("duplicate linked parent")); }
            if parent_count==0 {
                roots+=1;
                if let Some(translation)=instance.root_translation {
                    if !translation.iter().all(|v| v.is_finite()) { return Err(invalid("non-finite root translation")); }
                    let mut overridden=false;
                    for field in &mut entry.components {
                        if struct_type_name(field)?==Transform::type_name() {
                            if overridden { return Err(invalid("duplicate root transform")); }
                            let ReflectValue::Struct { fields, .. } = field else { return Err(invalid("invalid root transform")); };
                            let mut translations=fields.iter_mut().filter(|(name,_)| name=="translation");
                            let (_, value)=translations.next().ok_or_else(|| invalid("missing root translation"))?;
                            if translations.next().is_some() || value.as_vec3().is_none() {
                                return Err(invalid("invalid root translation"));
                            }
                            *value=ReflectValue::vec3(translation[0],translation[1],translation[2]);
                            overridden=true;
                        }
                    }
                    if !overridden {
                        entry.components.push(Transform {translation:redox_math::Vec3::from_array(translation),..Default::default()}.to_value());
                    }
                }
            }
            expanded.entities.push(entry);
        }
        for &actor in parents.keys() {
            let mut cursor=actor;
            for step in 0..=parents.len() {
                let Some(&next)=parents.get(&cursor) else { break };
                if step==parents.len() { return Err(invalid("cyclic linked hierarchy")); }
                cursor=next;
            }
        }
        if roots!=1 { return Err(invalid("linked source must have exactly one root")); }
    }
    let mut staged=World::new();
    let report=load_scene_preview(&expanded, registry, &mut staged)?;
    Ok((staged,report))
}

/// Dedicated editor session; history only edits the authored link records.
pub struct LinkedAuthoring {
    path: std::path::PathBuf,
    disk_bytes: Vec<u8>,
    saved: LinkedPreview,
    current: LinkedPreview,
    preview: World,
    preview_revision: u64,
    undo: Vec<LinkedPreview>,
    redo: Vec<LinkedPreview>,
}

impl LinkedAuthoring {
    /// Open an existing link document without modifying files.
    pub fn open(path: &Path, registry: &TypeRegistry) -> Result<Self, SceneError> {
        let path=path.canonicalize().map_err(|e| invalid(e.to_string()))?;
        if !path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".linked.ron")) {
            return Err(invalid("expected a dedicated .linked.ron document"));
        }
        let (disk_bytes,current)=read_preview(&path)?;
        let (preview,_)=hydrate(&path,&current,registry)?;
        Ok(Self {path, disk_bytes, saved:current.clone(),current,preview,preview_revision:0,undo:vec![],redo:vec![]})
    }
    /// Current link records; edits go through commands.
    pub fn instances(&self) -> &[LinkedPreviewInstance] { &self.current.instances }
    /// Last successfully hydrated world.
    pub fn preview(&self) -> &World { &self.preview }
    /// Ephemeral counter advanced only when a validated preview replaces the world.
    pub fn preview_revision(&self) -> u64 { self.preview_revision }
    fn replace_preview(&mut self, preview:World) {
        self.preview=preview;
        self.preview_revision=self.preview_revision.wrapping_add(1);
    }
    /// Whether the current link records differ from the last successful save.
    pub fn dirty(&self) -> bool { self.current!=self.saved }
    /// Set or clear one instance root translation as one undoable command.
    pub fn set_root_translation(&mut self, index:usize, translation:Option<[f32;3]>, registry:&TypeRegistry) -> Result<bool,SceneError> {
        let mut candidate=self.current.clone();
        let entry=candidate.instances.get_mut(index).ok_or_else(|| invalid("linked instance does not exist"))?;
        if entry.root_translation==translation { return Ok(false); }
        entry.root_translation=translation;
        let (preview,_)=hydrate(&self.path,&candidate,registry)?;
        self.undo.push(std::mem::replace(&mut self.current,candidate));
        self.redo.clear();
        self.replace_preview(preview);
        Ok(true)
    }
    /// Append a sibling scene as one linked instance, retaining assigned GUIDs across history.
    pub fn add_instance(&mut self,source:&str,registry:&TypeRegistry) -> Result<usize,SceneError> {
        let dir=self.path.parent().ok_or_else(|| invalid("no linked preview directory"))?;
        let source_file=read_source(&checked_source(dir,source)?)?;
        let actors= source_file.entities.into_iter().map(|entity| {
            let guid=entity.guid.ok_or_else(|| invalid("linked actor has no stable GUID"))?;
            Ok((guid,EntityGuid::new_random()))
        }).collect::<Result<Vec<_>,SceneError>>()?;
        let mut candidate=self.current.clone();
        let index=candidate.instances.len();
        candidate.instances.push(LinkedPreviewInstance {source:source.into(),actors,root_translation:None});
        self.commit(candidate,registry)?;
        Ok(index)
    }
    /// Remove one instance without modifying its source; reversible using link history.
    pub fn remove_instance(&mut self,index:usize,registry:&TypeRegistry) -> Result<(),SceneError> {
        let mut candidate=self.current.clone();
        if candidate.instances.get(index).is_none() { return Err(invalid("linked instance does not exist")); }
        candidate.instances.remove(index);
        self.commit(candidate,registry)
    }
    fn commit(&mut self,candidate:LinkedPreview,registry:&TypeRegistry) -> Result<(),SceneError> {
        let (preview,_)=hydrate(&self.path,&candidate,registry)?;
        self.undo.push(std::mem::replace(&mut self.current,candidate));
        self.redo.clear();
        self.replace_preview(preview);
        Ok(())
    }
    /// Edit X while preserving the currently inherited Y and Z values.
    pub fn set_root_x(&mut self, index:usize, x:f32, registry:&TypeRegistry) -> Result<bool, SceneError> {
        let ids=self.current.instances.get(index).ok_or_else(|| invalid("linked instance does not exist"))?;
        let root=self.preview.all_entities().find(|&e| {
            self.preview.get_component::<redox_ecs::Parent>(e).is_none()
                && self.preview.get_component::<EntityGuid>(e).is_some_and(|id| ids.actors.iter().any(|pair| &pair.1==id))
        }).ok_or_else(|| invalid("linked instance root is missing"))?;
        let value=self.preview.get_component::<Transform>(root).map_or([0.;3],|t|t.translation.to_array());
        self.set_root_translation(index,Some([x,value[1],value[2]]),registry)
    }
    /// Restore the previous authored records, rehydrating current sources atomically.
    pub fn undo(&mut self,registry:&TypeRegistry) -> Result<bool,SceneError> {
        let Some(candidate)=self.undo.last() else { return Ok(false); };
        let (preview,_)=hydrate(&self.path,candidate,registry)?;
        self.redo.push(std::mem::replace(&mut self.current,self.undo.pop().unwrap()));
        self.replace_preview(preview);
        Ok(true)
    }
    /// Reapply the next authored records, rehydrating current sources atomically.
    pub fn redo(&mut self,registry:&TypeRegistry) -> Result<bool,SceneError> {
        let Some(candidate)=self.redo.last() else { return Ok(false); };
        let (preview,_)=hydrate(&self.path,candidate,registry)?;
        self.undo.push(std::mem::replace(&mut self.current,self.redo.pop().unwrap()));
        self.replace_preview(preview);
        Ok(true)
    }
    /// Re-read all linked sources without discarding overrides or modifying history.
    pub fn refresh_sources(&mut self,registry:&TypeRegistry) -> Result<(),SceneError> {
        let (preview,_)=hydrate(&self.path,&self.current,registry)?;
        self.replace_preview(preview);
        Ok(())
    }
    /// Write only the link document; refuse a detected external edit before writing.
    ///
    /// The external change check is not a filesystem-wide transaction or lock.
    pub fn save(&mut self,registry:&TypeRegistry) -> Result<(),SceneError> {
        let (preview,_)=hydrate(&self.path,&self.current,registry)?;
        let disk=fs::read(&self.path).map_err(|e| invalid(e.to_string()))?;
        if disk!=self.disk_bytes { return Err(invalid("linked document changed on disk; reopen it before saving")); }
        if self.dirty() {
            let text=ron::ser::to_string_pretty(&self.current,ron::ser::PrettyConfig::default())
                .map_err(|e| SceneError::Serialize(e.to_string()))?;
            redox_scene::write_atomic(&self.path,text.as_bytes()).map_err(|e| invalid(e.to_string()))?;
            self.disk_bytes=text.into_bytes();
            self.saved=self.current.clone();
        }
        self.replace_preview(preview);
        Ok(())
    }
}
