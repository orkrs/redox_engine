// GPU frustum culling + grouping of forward instances (spec F2-04).
//
// Modes dispatched over the same entry point (`params.mode`):
//   0 — count only: visible instances increment the total counter (step 1).
//   1 — histogram: visible instances also increment their group's counter.
//   2 — scan (single thread): prefix-sum group offsets, seed cursors, and fill
//       the indirect draw args per group from the mesh/group tables.
//   3 — scatter: visible instances copy their model + previous-model matrices
//       into the compact buffers at their group's cursor slot, so the CPU can
//       issue one `draw_indexed_indirect` per group over compacted instances.
//
// The bounding sphere is a conservative overestimate of the object AABB, so no
// visible instance is ever culled.

struct Params {
    planes: array<vec4<f32>, 6>,
    count: u32,
    group_count: u32,
    mode: u32,
    _pad: u32,
};

struct Desc {
    center_radius: vec4<f32>,
    group: u32,
    _pad: vec3<u32>,
};

struct ModelUniform {
    model: mat4x4<f32>,
    normal_matrix: mat3x3<f32>,
    color: vec4<f32>,
    bounds_min: vec4<f32>,
    bounds_extent: vec4<f32>,
};

struct PrevModel {
    model: mat4x4<f32>,
};

struct GroupEntry {
    mesh_slot: u32,
    material_slot: u32,
    _pad: vec2<u32>,
};

struct MeshEntry {
    index_count: u32,
    _pad: vec3<u32>,
};

struct IndirectArgs {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> descs: array<Desc>;
@group(0) @binding(2) var<storage, read_write> counter: array<atomic<u32>, 1>;
@group(0) @binding(3) var<storage, read_write> group_counts: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read_write> group_offsets: array<u32>;
@group(0) @binding(5) var<storage, read_write> group_cursors: array<atomic<u32>>;
@group(0) @binding(6) var<storage, read> models: array<ModelUniform>;
@group(0) @binding(7) var<storage, read> prev_models: array<PrevModel>;
@group(0) @binding(8) var<storage, read_write> compact_models: array<ModelUniform>;
@group(0) @binding(9) var<storage, read_write> compact_prev: array<PrevModel>;
@group(0) @binding(10) var<storage, read> group_table: array<GroupEntry>;
@group(0) @binding(11) var<storage, read> mesh_table: array<MeshEntry>;
@group(0) @binding(12) var<storage, read_write> indirect: array<IndirectArgs>;

fn sphere_visible(i: u32) -> bool {
    let d = descs[i];
    let center = d.center_radius.xyz;
    let radius = d.center_radius.w;
    for (var p = 0u; p < 6u; p++) {
        let plane = params.planes[p];
        if (dot(plane.xyz, center) + plane.w < -radius) {
            return false;
        }
    }
    return true;
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (params.mode == 2u) {
        // Scan runs on a single thread of a (1,1,1) dispatch.
        if (id.x != 0u || id.y != 0u || id.z != 0u) {
            return;
        }
        var running = 0u;
        for (var g = 0u; g < params.group_count; g++) {
            let count = atomicLoad(&group_counts[g]);
            group_offsets[g] = running;
            atomicStore(&group_cursors[g], running);
            let mesh_slot = group_table[g].mesh_slot;
            indirect[g] = IndirectArgs(
                mesh_table[mesh_slot].index_count,
                count,
                0u,
                0,
                running,
            );
            running += count;
        }
        return;
    }

    let i = id.x;
    if (i >= params.count) {
        return;
    }
    if (!sphere_visible(i)) {
        return;
    }
    if (params.mode == 3u) {
        // Scatter into the compact buffers at the group's cursor.
        let dst = atomicAdd(&group_cursors[descs[i].group], 1u);
        compact_models[dst] = models[i];
        compact_prev[dst] = prev_models[i];
        return;
    }
    _ = atomicAdd(&counter[0], 1u);
    if (params.mode == 0u) {
        return;
    }
    if (params.mode == 1u) {
        _ = atomicAdd(&group_counts[descs[i].group], 1u);
    }
}
