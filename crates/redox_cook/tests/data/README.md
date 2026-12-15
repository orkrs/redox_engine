# Test fixtures

- `tiny.frag` / `tiny.frag.spv` — trivial fragment shader compiled with
  glslangValidator for the `shader-check` gate (F9-11); regenerate the `.spv` from the
  `.frag` with `glslangValidator -V tiny.frag -o tiny.frag.spv`.
- `tiny16.png` — 16x16 RGBA PNG generated for the external `ktx` gate (F9-06).
- `cube_anim.fbx`, `half_skinned.fbx` — Blender/3ds Max-exported fixtures copied from
  the ufbx project's public test data (`github.com/ufbx/ufbx`, `data/`, MIT OR
  Unlicense; see `crates/redox_cook/vendor/ufbx/LICENSE`) for the FBX import gate (F9-05).
