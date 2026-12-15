# Assets and textures

## Preparing textures

| Task | Command |
|---|---|
| Look inside a texture | `redox_cook texture-info file.ktx2` |
| PNG/JPEG to Basis KTX2 (UASTC or ETC1S, with mips) | `redox_cook texture out.ktx2 in.png` (`--etc1s`, `--linear`, `--no-mips`, `--no-zstd`, `--array`, `--cube`) |
| Bake IBL cubes (irradiance, prefiltered, BRDF) from an HDR | `redox_cook bake-ibl env.hdr out_dir` (feature `bake`) |
| Pack a folder with textures converted on the way | `redox_cook pack assets out.pak --textures` (also `--compress`, `--incremental`) |

Pak v2 entries are LZ4-compressed or raw; KTX2 files go in raw so mips can be read by range.

## Loading

- Whole texture: `assets.load_async::<Ktx2Texture>("a.ktx2")`, then `sync_ktx2_textures_to_render`.
  Materials refer to it with `MaterialData::with_albedo_ktx2` (and normal/MR variants).
- Streamed: `TextureStreamer::add(&mut assets, "a.ktx2", Priority::HIGH)`. Each frame call
  `update_from_scene(&renderer, &objects)` and `update(&mut renderer, &mut assets)`. The texture is
  usable (blurry) as soon as `slot_of` is `Some`; reference it from a material with
  `Handle::<Ktx2Texture>::new(handle.id())`.
- Settings: `StreamConfig { upload_budget_bytes, texture_budget_bytes, floor_edge, demote_after_frames }`.

## Format choice

`Renderer::basis_target` decides what Basis data becomes: BC7 on devices with BC support (textures
whose size is a multiple of 4), RGBA8 otherwise. Plain KTX2 block formats fall back to RGBA8 the
same way when the device cannot hold them.

## Priorities

`Priority::URGENT` (255), `HIGH`, `NORMAL`, `LOW`. The streamer reads the floor mips urgently and the
mip it wants next at `HIGH`. Queued reads can be re-prioritised or cancelled.

## Файлы `.sdf` (GI-06)

`redox_cook bake-sdf <world.bin> <out-dir> [--kinds actor_kinds.ron] [--max-world-size 8]` пишет `<x>_<y>.sdf` на ячейку: кирпичи расстояний 64³ в мировых осях. Формат: `RSDF`, версия 1, число кирпичей, на кирпич — центр, размер, диапазон `D = 0.5·max(size)` и `64³` значений `u16` (`round((d/D+1)·32767)`), в конце FNV-1a 32. Читает `redox_render::sdf::format::read_bricks`; стриминг по ячейкам — `redox_core::gi_streaming`.

## Файлы `.nav` (NAV-06)

`redox_cook bake-navmesh <level.glb> <out.nav>` и профиль `redox_cook cook` пишут `<project>/.redox/<profile>.nav` из первого glTF/GLB в замыкании cook. Packager **Bake Navmesh** вызывает тот же код. Читает `redox_core::nav_load::insert_nav_from_path` на старте игры/PIE; `NavPlugin` в `App::with_navigation()`.

## Двусторонние материалы (MAT-08)

glTF `doubleSided: true`: загрузчик (`redox_asset`) дублирует грани с обратной намоткой и инвертированными нормалями/тангентами при импорте — все проходы (префасс, тени, velocity, VG) видят обе стороны без вариантных пайплайнов. Программный `Material::double_sided(true)` влияет только на forward PBR. Пример `forest` (удалён в F14) дублировал сам по предикату `double_sided || alphaMode != Opaque`, потому что читал glTF напрямую, минуя лоадер ассетов.
