/* Flat DTO between the vendored ufbx (single-file C loader) and the Rust importer.
 *
 * This header is the project's own shim interface (not upstream ufbx): all ufbx types stay
 * inside shim.c, and Rust mirrors these structs with #[repr(C)]. Matrices are 4x4
 * column-major (glam-compatible). Strings are NUL-terminated, truncated to 127 bytes.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
	char name[128];
	int32_t parent; /* index into nodes, -1 for roots */
	float bind_local[16]; /* node_to_parent, column-major */
} redox_fbx_node;

typedef struct {
	int32_t node; /* owning node index, -1 when unknown */
	uint32_t num_vertices; /* logical vertices */
	uint32_t num_corners;
	float *positions; /* num_vertices * 3 */
	uint32_t *corner_vertex; /* num_corners logical vertex ids */
	float *corner_normal; /* num_corners * 3 */
	float *corner_uv; /* num_corners * 2 */
	float *corner_tangent; /* num_corners * 3 */
	uint32_t *face_begin; /* num_faces corner ranges */
	uint32_t *face_count; /* num_faces */
	uint32_t num_faces;
	uint32_t *skin_bones; /* num_vertices * 4 node indices, UINT32_MAX = none */
	float *skin_weights; /* num_vertices * 4 */
} redox_fbx_mesh;

typedef struct {
	char name[128];
	double time_begin;
	double time_end;
	uint32_t num_frames;
	float *transforms; /* num_frames * num_nodes * 16 local matrices, column-major */
} redox_fbx_stack;

typedef struct {
	redox_fbx_node *nodes;
	uint32_t num_nodes;
	redox_fbx_mesh *meshes;
	uint32_t num_meshes;
	redox_fbx_stack *stacks;
	uint32_t num_stacks;
	double fps;
	void *internal; /* owned ufbx_scene, released by redox_fbx_free */
} redox_fbx_scene;

/* Loads `path` normalized to right-handed Y-up meters. Returns 0 on success. */
int redox_fbx_load(const char *path, redox_fbx_scene **out, char *err, size_t err_cap);
void redox_fbx_free(redox_fbx_scene *scene);

#ifdef __cplusplus
}
#endif
