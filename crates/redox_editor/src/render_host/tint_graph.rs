//! Narrow Classic preview for a Param(vec3) -> SurfaceOutput albedo graph.

use std::{collections::HashMap,path::{Path,PathBuf},time::SystemTime};
use redox_matgraph::{MaterialGraph,NodeKind,Ty};
use redox_math::Vec3;
use redox_render::{Renderer,systems::MaterialParamOverride};

type Stamp = (u64,SystemTime);
type Parameter = (String,[f32;4]);

#[derive(Default)]
pub(super) struct TintGraphs {
    parsed: HashMap<PathBuf,(Stamp,Option<Parameter>)>,
    slots: HashMap<(usize,[u32;3]),usize>,
}

impl TintGraphs {
    pub fn slot(&mut self,renderer:&mut Renderer,base:usize,root:&Path,path:&str,overrides:&[MaterialParamOverride]) -> Option<usize> {
        if !redox_asset::pak::is_valid_entry_name(path) || !path.ends_with(".matgraph") { return None; }
        let file = root.join(path);
        let meta = std::fs::metadata(&file).ok()?;
        let stamp = (meta.len(),meta.modified().ok()?);
        if self.parsed.get(&file).is_none_or(|(old,_)| *old != stamp) {
            if self.parsed.len() >= 128 { self.parsed.clear(); }
            let parsed = (|| {
                if !file.canonicalize().ok()?.starts_with(root.canonicalize().ok()?) { return None; }
                let doc = redox_editor_assets::MaterialDocument::open(&file,None).ok()?;
                albedo_param(&doc.graph)
            })();
            self.parsed.insert(file.clone(),(stamp,parsed));
        }
        let (name,default) = self.parsed.get(&file)?.1.as_ref()?;
        let value = overrides.iter().rev().find(|entry| &entry.name==name).map_or(*default,|entry| entry.value);
        let color = Vec3::new(value[0],value[1],value[2]);
        if !color.is_finite() || color.min_element()<0.0 || color.max_element()>1.0 { return None; }
        let source = renderer.registry.legacy_material(base)?;
        // Only explicit cutout masks share this Classic path. Do not opt
        // legacy dither or blended materials into the preview.
        let explicit_mask = source.alpha_test && source.texture_index.is_some()
            && source.alpha_cutoff.is_some_and(|cutoff| (0.0..=1.0).contains(&cutoff));
        if ((source.alpha_test || source.alpha_cutoff.is_some()) && !explicit_mask)
            || source.straight_alpha || source.refraction.is_some() || source.layers.is_some() { return None; }
        let key = (base,color.to_array().map(f32::to_bits));
        if let Some(slot) = self.slots.get(&key) { return Some(*slot); }
        // Managed immutable variants; cap the renderer-lifetime pool until an
        // eviction API with safe material-slot retirement exists.
        if self.slots.len()>=64 { return None; }
        let mut material=source.clone();
        material.base_color=color;
        let slot=renderer.add_material(material);
        self.slots.insert(key,slot);
        Some(slot)
    }
}

fn albedo_param(graph:&MaterialGraph) -> Option<Parameter> {
    if graph.nodes.len()!=2 { return None; }
    let output=graph.nodes.iter().find(|node| matches!(node.kind,NodeKind::SurfaceOutput))?;
    let link=output.inputs.first()?.as_ref()?;
    if link.port!=0 || output.inputs.iter().skip(1).any(Option::is_some) { return None; }
    let node=graph.nodes.iter().find(|node| node.id==link.node)?;
    let NodeKind::Param{name,ty:Ty::Vec3,default}= &node.kind else { return None; };
    Some((name.clone(),*default))
}
