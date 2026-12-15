/* Flattening shim over vendored ufbx: converts a loaded scene into the plain DTOs of
 * shim.h and frees the ufbx scene before returning, so no ufbx type leaks into Rust. */
#include "shim.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ufbx.h"

static void copy_name(char dst[128], ufbx_string s) {
	memset(dst, 0, 128);
	if (!s.data) return;
	size_t n = s.length < 127 ? s.length : 127;
	memcpy(dst, s.data, n);
}

static int32_t node_index(ufbx_scene *scene, ufbx_node *node) {
	if (!node) return -1;
	for (size_t i = 0; i < scene->nodes.count; i++) {
		if (scene->nodes.data[i] == node) return (int32_t)i;
	}
	return -1;
}

static void mat_to_colmajor(const ufbx_matrix *m, float out[16]) {
	out[0] = m->cols[0].x; out[1] = m->cols[0].y; out[2] = m->cols[0].z; out[3] = 0.0f;
	out[4] = m->cols[1].x; out[5] = m->cols[1].y; out[6] = m->cols[1].z; out[7] = 0.0f;
	out[8] = m->cols[2].x; out[9] = m->cols[2].y; out[10] = m->cols[2].z; out[11] = 0.0f;
	out[12] = m->cols[3].x; out[13] = m->cols[3].y; out[14] = m->cols[3].z; out[15] = 1.0f;
}

static void *xcalloc(size_t n, size_t size) {
	void *p = calloc(n ? n : 1, size ? size : 1);
	if (!p) { fputs("redox_fbx: out of memory\n", stderr); exit(1); }
	return p;
}

int redox_fbx_load(const char *path, redox_fbx_scene **out, char *err, size_t err_cap) {
	*out = NULL;
	ufbx_load_opts opts;
	memset(&opts, 0, sizeof(opts));
	opts.target_axes.right = UFBX_COORDINATE_AXIS_POSITIVE_X;
	opts.target_axes.up = UFBX_COORDINATE_AXIS_POSITIVE_Y;
	opts.target_axes.front = UFBX_COORDINATE_AXIS_POSITIVE_Z;
	opts.target_unit_meters = 1.0f;
	opts.generate_missing_normals = true;

	ufbx_error error;
	memset(&error, 0, sizeof(error));
	ufbx_scene *scene = ufbx_load_file(path, &opts, &error);
	if (!scene) {
		if (err && err_cap) {
			snprintf(err, err_cap, "%s", error.info[0] ? error.info : "ufbx failed to load the file");
		}
		return 1;
	}

	redox_fbx_scene *result = xcalloc(1, sizeof(*result));
	result->internal = scene;
	double fps = scene->settings.frames_per_second;
	result->fps = (fps > 0.0 && isfinite(fps)) ? fps : 30.0;

	/* Nodes */
	result->num_nodes = (uint32_t)scene->nodes.count;
	result->nodes = xcalloc(result->num_nodes, sizeof(redox_fbx_node));
	for (uint32_t i = 0; i < result->num_nodes; i++) {
		ufbx_node *node = scene->nodes.data[i];
		copy_name(result->nodes[i].name, node->name);
		result->nodes[i].parent = node_index(scene, node->parent);
		mat_to_colmajor(&node->node_to_parent, result->nodes[i].bind_local);
	}

	/* Meshes */
	result->num_meshes = (uint32_t)scene->meshes.count;
	result->meshes = xcalloc(result->num_meshes, sizeof(redox_fbx_mesh));
	for (uint32_t mi = 0; mi < result->num_meshes; mi++) {
		ufbx_mesh *mesh = scene->meshes.data[mi];
		redox_fbx_mesh *dst = &result->meshes[mi];
		dst->node = -1;
		for (uint32_t ni = 0; ni < scene->nodes.count; ni++) {
			if (scene->nodes.data[ni]->mesh == mesh) { dst->node = (int32_t)ni; break; }
		}
		dst->num_vertices = (uint32_t)mesh->num_vertices;
		dst->positions = xcalloc((size_t)dst->num_vertices * 3, sizeof(float));
		for (uint32_t v = 0; v < dst->num_vertices; v++) {
			ufbx_vec3 p = mesh->vertices.data[v];
			dst->positions[v * 3 + 0] = p.x;
			dst->positions[v * 3 + 1] = p.y;
			dst->positions[v * 3 + 2] = p.z;
		}
		dst->num_faces = (uint32_t)mesh->num_faces;
		dst->face_begin = xcalloc(dst->num_faces, sizeof(uint32_t));
		dst->face_count = xcalloc(dst->num_faces, sizeof(uint32_t));
		uint32_t total_corners = 0;
		for (uint32_t f = 0; f < dst->num_faces; f++) {
			ufbx_face face = mesh->faces.data[f];
			dst->face_begin[f] = face.index_begin;
			dst->face_count[f] = face.num_indices;
			total_corners += face.num_indices;
		}
		dst->num_corners = total_corners;
		dst->corner_vertex = xcalloc(total_corners, sizeof(uint32_t));
		dst->corner_normal = xcalloc((size_t)total_corners * 3, sizeof(float));
		dst->corner_uv = xcalloc((size_t)total_corners * 2, sizeof(float));
		dst->corner_tangent = xcalloc((size_t)total_corners * 3, sizeof(float));
		for (uint32_t f = 0; f < dst->num_faces; f++) {
			ufbx_face face = mesh->faces.data[f];
			for (uint32_t k = 0; k < face.num_indices; k++) {
				uint32_t idx = face.index_begin + k;
				uint32_t corner = idx;
				dst->corner_vertex[corner] = mesh->vertex_indices.data[idx];
				if (mesh->vertex_normal.exists) {
					ufbx_vec3 n = mesh->vertex_normal.values.data[mesh->vertex_normal.indices.data[idx]];
					dst->corner_normal[corner * 3 + 0] = n.x;
					dst->corner_normal[corner * 3 + 1] = n.y;
					dst->corner_normal[corner * 3 + 2] = n.z;
				}
				if (mesh->vertex_uv.exists) {
					ufbx_vec2 uv = mesh->vertex_uv.values.data[mesh->vertex_uv.indices.data[idx]];
					dst->corner_uv[corner * 2 + 0] = uv.x;
					dst->corner_uv[corner * 2 + 1] = uv.y;
				}
				if (mesh->vertex_tangent.exists) {
					ufbx_vec3 t = mesh->vertex_tangent.values.data[mesh->vertex_tangent.indices.data[idx]];
					dst->corner_tangent[corner * 3 + 0] = t.x;
					dst->corner_tangent[corner * 3 + 1] = t.y;
					dst->corner_tangent[corner * 3 + 2] = t.z;
				}
			}
		}
		/* Skinning from the first deformer (top-4 by weight, ufbx sorts descending). */
		dst->skin_bones = xcalloc((size_t)dst->num_vertices * 4, sizeof(uint32_t));
		dst->skin_weights = xcalloc((size_t)dst->num_vertices * 4, sizeof(float));
		for (uint32_t v = 0; v < dst->num_vertices * 4; v++) dst->skin_bones[v] = UINT32_MAX;
		if (mesh->skin_deformers.count > 0 && mesh->skin_deformers.data) {
			ufbx_skin_deformer *deformer = mesh->skin_deformers.data[0];
			if (deformer->vertices.data && deformer->weights.data) {
				for (uint32_t v = 0; v < dst->num_vertices; v++) {
					ufbx_skin_vertex sv = deformer->vertices.data[v];
					uint32_t take = sv.num_weights < 4 ? sv.num_weights : 4;
					for (uint32_t k = 0; k < take; k++) {
						ufbx_skin_weight w = deformer->weights.data[sv.weight_begin + k];
						int32_t bone = -1;
						if (w.cluster_index < deformer->clusters.count) {
							bone = node_index(scene, deformer->clusters.data[w.cluster_index]->bone_node);
						}
						dst->skin_bones[v * 4 + k] = bone >= 0 ? (uint32_t)bone : UINT32_MAX;
						dst->skin_weights[v * 4 + k] = w.weight;
					}
				}
			}
		}
	}

	/* Animation stacks, sampled at the scene frame rate (the offline clip optimizer
	 * decimates these keys afterwards). */
	result->num_stacks = (uint32_t)scene->anim_stacks.count;
	result->stacks = xcalloc(result->num_stacks, sizeof(redox_fbx_stack));
	for (uint32_t si = 0; si < result->num_stacks; si++) {
		ufbx_anim_stack *stack = scene->anim_stacks.data[si];
		redox_fbx_stack *dst = &result->stacks[si];
		copy_name(dst->name, stack->name);
		dst->time_begin = stack->time_begin;
		dst->time_end = stack->time_end;
		double span = stack->time_end - stack->time_begin;
		uint32_t frames = 1;
		if (span > 0.0 && isfinite(span)) {
			double wanted = span * result->fps + 1.0;
			frames = wanted >= 1200.0 ? 1200 : (uint32_t)(wanted + 0.5);
			if (frames == 0) frames = 1;
		}
		dst->num_frames = frames;
		dst->transforms = xcalloc((size_t)frames * result->num_nodes * 16, sizeof(float));
		if (stack->anim) {
			for (uint32_t f = 0; f < frames; f++) {
				double t = stack->time_begin + (double)f / result->fps;
				for (uint32_t ni = 0; ni < result->num_nodes; ni++) {
					ufbx_transform tr = ufbx_evaluate_transform(stack->anim, scene->nodes.data[ni], t);
					ufbx_matrix mat = ufbx_transform_to_matrix(&tr);
					mat_to_colmajor(&mat, &dst->transforms[((size_t)f * result->num_nodes + ni) * 16]);
				}
			}
		}
	}

	*out = result;
	return 0;
}

void redox_fbx_free(redox_fbx_scene *scene) {
	if (!scene) return;
	for (uint32_t i = 0; i < scene->num_meshes; i++) {
		redox_fbx_mesh *m = &scene->meshes[i];
		free(m->positions);
		free(m->corner_vertex);
		free(m->corner_normal);
		free(m->corner_uv);
		free(m->corner_tangent);
		free(m->face_begin);
		free(m->face_count);
		free(m->skin_bones);
		free(m->skin_weights);
	}
	for (uint32_t i = 0; i < scene->num_stacks; i++) {
		free(scene->stacks[i].transforms);
	}
	free(scene->nodes);
	free(scene->meshes);
	free(scene->stacks);
	ufbx_free_scene((ufbx_scene *)scene->internal);
	free(scene);
}
