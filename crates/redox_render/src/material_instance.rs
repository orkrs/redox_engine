//! Per-slot [`MaterialInstance`] state and frame sync (MAT-10).

use std::collections::HashMap;

use redox_matgraph::MaterialGraph;

use crate::material::{Material, MaterialGraphId, MaterialInstance};
use crate::matgraph_cache::MaterialGraphError;

impl crate::renderer::Renderer {
    pub fn register_material_graph(&mut self, id: MaterialGraphId, graph: MaterialGraph) {
        self.registered_graphs.insert(id, graph);
    }

    pub fn register_material_graphs_by_id(&mut self, graphs: HashMap<u32, MaterialGraph>) {
        for (id, graph) in graphs {
            self.registered_graphs.insert(MaterialGraphId(id), graph);
        }
    }

    pub fn material_instance(&self, index: usize) -> Option<&MaterialInstance> {
        self.material_instances.get(index)
    }

    pub fn set_material_instance_slot(
        &mut self,
        index: usize,
        instance: MaterialInstance,
        params: Vec<[f32; 4]>,
    ) {
        if index >= self.material_instances.len() {
            self.material_instances
                .resize(index + 1, MaterialInstance::new(Material::default()));
            self.material_graph_params.resize(index + 1, Vec::new());
            self.material_instance_managed.resize(index + 1, false);
        }
        self.material_instances[index] = instance;
        self.material_graph_params[index] = params;
        self.material_instance_managed[index] = true;
    }

    pub fn sync_material_instances(&mut self) {
        let graphs = self.registered_graphs.clone();
        for index in 0..self.material_instances.len() {
            // Direct `set_material_graph` bindings (unmanaged slots) win over instance sync:
            // applying an empty instance here used to wipe them every frame (spec F1-01).
            if !self
                .material_instance_managed
                .get(index)
                .copied()
                .unwrap_or(false)
            {
                continue;
            }
            let instance = self.material_instances[index].clone();
            let params = self.material_graph_params[index].clone();
            if let Err(MaterialGraphError::UnknownGraph(id)) =
                self.apply_material_instance(index, &instance, &graphs, &params)
            {
                if self.unknown_graph_logged.insert(id) {
                    log::warn!("material {index}: unknown material graph {}", id.0);
                }
            }
        }
    }

    pub(crate) fn ensure_instance_slots(&mut self, material_index: usize, material: &Material) {
        if material_index >= self.material_instances.len() {
            self.material_instances
                .resize(material_index + 1, MaterialInstance::new(material.clone()));
            self.material_graph_params
                .resize(material_index + 1, Vec::new());
            self.material_instance_managed
                .resize(material_index + 1, false);
        } else {
            self.material_instances[material_index].material = material.clone();
        }
    }

    pub(crate) fn apply_instance_from_material_data(
        &mut self,
        index: usize,
        graph: Option<MaterialGraphId>,
        params: Vec<[f32; 4]>,
    ) {
        if index < self.material_instances.len() {
            self.material_instances[index].graph = graph;
            self.material_graph_params[index] = params;
            if index < self.material_instance_managed.len() {
                // Material-data-driven slots are instance-managed (MAT-10 sync applies them).
                self.material_instance_managed[index] = true;
            }
        }
    }

    fn apply_material_instance(
        &mut self,
        material_index: usize,
        instance: &MaterialInstance,
        graphs: &HashMap<MaterialGraphId, MaterialGraph>,
        params: &[[f32; 4]],
    ) -> Result<(), MaterialGraphError> {
        let Some(id) = instance.graph else {
            self.matgraphs.clear_material(material_index);
            return Ok(());
        };
        let Some(graph) = graphs.get(&id) else {
            return Err(MaterialGraphError::UnknownGraph(id));
        };
        let result = self.set_material_graph(material_index, graph, params);
        if result.is_ok() && material_index < self.material_instance_managed.len() {
            // `set_material_graph` marks the slot unmanaged (direct binding); the sync path
            // re-marks it managed so instance changes keep applying on later frames.
            self.material_instance_managed[material_index] = true;
        }
        result
    }

    /// Returns the material slot that renders `base_slot` with per-entity
    /// parameter overrides applied (F5-03), minting and caching a managed
    /// instance slot on first use.
    ///
    /// Overrides resolve by parameter *name* against the base slot's graph
    /// (see [`resolve_instance_params`]); slots are cached by
    /// `(base_slot, resolved parameter bits)`, so identical override sets
    /// share one slot and no slot is created per frame. Returns `base_slot`
    /// unchanged when there is nothing to override: empty overrides, an
    /// out-of-range slot, a slot without a graph, or a graph that is not
    /// registered on this renderer.
    pub fn material_slot_with_overrides(
        &mut self,
        base_slot: usize,
        overrides: &[crate::systems::MaterialParamOverride],
    ) -> usize {
        if overrides.is_empty() {
            return base_slot;
        }
        let Some(instance) = self.material_instances.get(base_slot).cloned() else {
            return base_slot;
        };
        let Some(graph_id) = instance.graph else {
            return base_slot;
        };
        let Some(graph) = self.registered_graphs.get(&graph_id) else {
            return base_slot;
        };
        let params = resolve_instance_params(graph, overrides);
        let key: Vec<u32> = params
            .iter()
            .flat_map(|p| p.iter().map(|v| v.to_bits()))
            .collect();
        let cache_key = (base_slot, key);
        if let Some(&slot) = self.override_material_slots.get(&cache_key) {
            return slot;
        }
        let slot = self.add_material(instance.material.clone());
        self.set_material_instance_slot(slot, instance, params);
        self.override_material_slots.insert(cache_key, slot);
        slot
    }
}

/// Resolves named per-entity overrides against a graph's `Param` nodes, in
/// graph node order (the order `set_material_graph` consumes parameters):
/// each `Param` takes the override with its name (last entry wins), or its
/// graph default when no override names it. Overrides naming no `Param` are
/// ignored.
pub fn resolve_instance_params(
    graph: &MaterialGraph,
    overrides: &[crate::systems::MaterialParamOverride],
) -> Vec<[f32; 4]> {
    let mut params = Vec::new();
    for node in &graph.nodes {
        if let redox_matgraph::NodeKind::Param { name, default, .. } = &node.kind {
            let value = overrides
                .iter()
                .rev()
                .find(|o| &o.name == name)
                .map(|o| o.value)
                .unwrap_or(*default);
            params.push(value);
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::systems::{MaterialParamOverride, MaterialParamOverrides};
    use redox_matgraph::{Node, NodeKind};

    fn graph_with_params() -> MaterialGraph {
        MaterialGraph {
            version: 1,
            name: "test".into(),
            nodes: vec![
                Node {
                    id: 1,
                    kind: NodeKind::Param {
                        name: "tint".into(),
                        ty: redox_matgraph::Ty::Vec3,
                        default: [0.5, 0.5, 0.5, 0.0],
                    },
                    inputs: vec![],
                },
                Node {
                    id: 2,
                    kind: NodeKind::Param {
                        name: "scale".into(),
                        ty: redox_matgraph::Ty::F32,
                        default: [1.0, 0.0, 0.0, 0.0],
                    },
                    inputs: vec![],
                },
            ],
        }
    }

    #[test]
    fn overrides_resolve_by_name_in_graph_order() {
        let graph = graph_with_params();
        let overrides = vec![
            MaterialParamOverride {
                name: "scale".into(),
                value: [3.0, 0.0, 0.0, 0.0],
            },
            MaterialParamOverride {
                name: "tint".into(),
                value: [1.0, 0.0, 0.0, 0.0],
            },
            // Unknown names are ignored, not an error.
            MaterialParamOverride {
                name: "nope".into(),
                value: [9.0; 4],
            },
        ];
        let params = resolve_instance_params(&graph, &overrides);
        assert_eq!(params, vec![[1.0, 0.0, 0.0, 0.0], [3.0, 0.0, 0.0, 0.0]]);
    }

    #[test]
    fn missing_override_falls_back_to_the_graph_default() {
        let graph = graph_with_params();
        let params = resolve_instance_params(&graph, &[]);
        assert_eq!(params, vec![[0.5, 0.5, 0.5, 0.0], [1.0, 0.0, 0.0, 0.0]]);
    }

    #[test]
    fn override_setter_replaces_by_name() {
        let mut overrides = MaterialParamOverrides::default();
        overrides.set("tint", [1.0, 0.0, 0.0, 0.0]);
        overrides.set("tint", [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(overrides.values.len(), 1);
        assert_eq!(overrides.get("tint"), Some(&[0.0, 1.0, 0.0, 0.0]));
        assert_eq!(overrides.get("absent"), None);
    }

    #[test]
    fn overrides_reflect_roundtrip() {
        use redox_reflect::Reflect;
        let original = MaterialParamOverrides::new(vec![
            MaterialParamOverride {
                name: "tint".into(),
                value: [1.0, 0.25, 0.0, 1.0],
            },
            MaterialParamOverride {
                name: "scale".into(),
                value: [2.0, 0.0, 0.0, 0.0],
            },
        ]);
        let mut restored = MaterialParamOverrides::default();
        restored
            .apply(&original.to_value())
            .expect("reflect apply succeeds");
        assert_eq!(restored, original);
    }
}
