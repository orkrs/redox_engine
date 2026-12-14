# RedOx — мастер-спек «Доведение до идеала» (ТЗ по фазам)

- **Дата:** 2026-12-13. **База:** `main` = `origin/main` (`0a4e3ba`).
- **Статус документа:** мастер-план. Отдельные задачи оформляются спеками `specs/<ID>.md` по существующему процессу (`BACKLOG.md`): стабильный ID, статус, размер, крейт, зависимости, шаги, границы «читать/менять/не трогать», проверка, исход ✅/⛔/📌. ID вида `F<фаза>-<номер>` ниже — временные; при разбивке на спеки заменить на предметные (RND/EDT/NAV/…), сохранив трассировку в скобках.
- **Входы:** аудит RedOx по коду (рендер + системы + процесс); веб-верификация ~65 внешних проектов по первичным источникам; shallow-клоны и код-ревью каждого референса (лаборатория агентов, декабрь 2026); предыдущий аудит vs BRUTAL.
- **Стек RedOx (фиксирован):** Rust, wgpu 30 + naga, свой archetype ECS, редакто
- **Стек RedOx (фиксирован):** Rust, wgpu 30 + naga, свой archetype ECS, редактор на egui, Rapier, Kira. Внешние C++-стеки не подключаются без ADR (см. §4).
- **Подход к источникам:** из каждого референса берём информацию, реализации и лучшие решения тремя путями: **порт** (алгоритм переписывается на Rust, код не копируется построчно, кроме мелких пермиссивных фрагментов с атрибуцией), **офлайн-инструмент** (CLI в cook/CI, не линковка), **референс** (только дизайн). Лицензия проверяется по файлу LICENSE в клоне; при сомнении — потребительский аудит в задаче.

## 0. Принципы и глобальные ворота готовности

### 0.1. Глобальные ворота (каждая фаза не закрыта, пока не зелёны)

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace            # 0 failed (не fail-fast маскировка)
cargo doc --workspace --no-deps   # RUSTDOCFLAGS="-D warnings"
cargo deny check advisories licenses bans sources
python scripts/check_file_sizes.py        # exit 0
python scripts/gen_crates_doc.py --check  # exit 0
cargo run --release --example skinned_demo -p redox_core -- --golden crates/redox_core/tests/golden
```

### 0.2. Правила заимствования

1. C++-код в рантайм не тащить. Разрешённые формы: свой Rust-порт алгоритма; FFI для маленькой C-библиотеки (ufbx в cook, libopus) отдельным крейтом с владельцем; внешний CLI в cook/CI (ktx, spirv-val/opt, glslangValidator).
2. LGPL/GPL/несвободные компоненты — только clean-room референс (OpenAL Soft) или не использовать.
3. Каждый новый внешний крейт/инструмент — запись в `docs/adr/` (зачем, альтернативы, лицензия, условие отказа).
4. Запрет «молча выключено»: выключенный проход/фича = явный флаг + тест на выключенное состояние + строка в `KNOWN_LIMITS.md`.
5. **Движковые зависимости не тянем (правило владельца, 2026-12-14).** Чужие движки/фреймворки (Bevy и аналоги: `bevy_ecs`/`bevy_render`/`bevy_pbr` и т.п.) никогда не подключаются как зависимости — ни целиком, ни подсистемно. Их механизмы реализуем сами в своих крейтах (`redox_ecs`, `redox_core`, `redox_render`). Простые листовые утилиты разрешены по ADR — это не готовые системы: `rfd` (файл-диалог), `xxhash-rust`, `zstd`, `rusqlite`, а также `tracy-client` и `mimalloc` как обвязки инструментов/аллокатора (решение владельца, 2026-12-14: «подобные простые можно, но не прям готовые системы как Bevy»). Готовые движковые системы не подключаем никогда; подсистемы движка — только свои.

### 0.3. Ограничение параллельности (из BACKLOG)

Не больше двух агентов в одном крейте; `lib.rs`/`main.rs`/`renderer/mod.rs` — один владелец за раз. Фазы ниже идут **последовательно**, параллелизм — только внутри фаз по непересекающимся крейтам. Порядок после Phase 2 зафиксирован владельцем (2026-12-14): **Phase 3 (VG/GI) — первой**, далее Phase 5/6/7–8 по готовности; Phase 10 (сеть) активна, её позиция — после Phase 3.

## 1. Карта решений по источникам

Легенда: **П** — порт алгоритма/механизма на Rust; **К** — крейт/зависимость; **О** — офлайн-инструмент в cook/CI; **Р** — только референс; **×** — отклонить. Лицензии сверены по файлам в клонах (дек. 2026).

### 1.1. Движки и графические стеки

| Источник | Лицензия | Решение | Что берём в RedOx |
|---|---|---|---|
| Godot https://github.com/godotengine/godot | MIT | П/Р | RID-арены (index+generation в u64, per-type owner, free-list, валидация висячих хэндлов) между ECS и рендером; разделение «мир/сервер» с типизированной очередью команд (fire-and-forget + sync-return); кластеры света Forward+ как сверка со своим. Не берём: Object/Variant, дерево сцены, свой шейдерный язык, GLES3 |
| Wicked Engine https://github.com/turanszkij/WickedEngine | MIT | Р | RenderPath как чек-лист кадра (depth prepass → непрозрачные → volumetrics/async compute → прозрачные → пост-цепочка одним конфигом); job groups с shared memory на группу. Не берём: bindless на 500k, HLSL/DXC-путь, Lua, Jolt |
| Bevy https://github.com/bevyengine/bevy | MIT OR Apache-2.0 | П (механизмы) | Change detection (тики added/changed + `Changed<T>`, summary-tick); extraction-паттерн main→render world (read-only мост, отложенные команды, pipelined); RenderAsset с бюджетом байт/кадр; фазы Extract→Prepare→Queue→Render как дисциплина. Зависимость от Bevy запрещена правилом владельца (§0.2 п.5): крейты не подключаем, механизмы переписываем в своих. |
| Stride https://github.com/stride3d/stride | MIT | Р | Миксины эффектов → генерация вариантов WGSL + кэш по хэшу комбинации; material traits как стадии пайплайна; extract/prepare/draw. Не берём: SDSL, C#-ассеты, свои бэкенды |
| O3DE https://github.com/o3de/o3de | Apache-2.0 OR MIT (Qt — LGPLv3, не трогать) | Р | Двухслойность RHI/RPI как дисциплина слоёв поверх wgpu; слоты бинд-групп по частоте SRG (Persistent/PerFrame/PerDraw); декларативные `.pass`-слоты графа; bindless-дизайн как проектный документ на будущее. Не берём: EBus, RTTI, AZSL, бэкенды |
| The Forge https://github.com/ConfettiFX/The-Forge | Apache-2.0 (консоли — коммерч.) | П (шейдеры) | Visibility buffer: compute triangle-filtering (backface/frustum/min-size) + компакция индексов + indirect args → порт в WGSL под VG resolve; SRT-наборы → фиксированные слоты бинд-групп 0..3; SyncToken-загрузка → staging ring с fence-владением. Не берём: C-хосткод, мега-заголовок, FSL |
| Filament https://github.com/google/filament | Apache-2.0 | Р/П (дизайн) | Модель материала: домены, параметры (uniform/sampler/constants/buffers), матрица вариантов, spec constants через naga pipeline constants; офлайн-префильтр IBL (SH9 + мип-пирамида по roughness) — аналог уже есть в bake-ibl, довести до parity-проверок. Не берём: backend/Driver, C++ ABI, matc как зависимость |
| bgfx https://github.com/bkaradzic/bgfx | BSD-2-Clause | ×/Р | Дублирует wgpu включая WebGPU. Референс мелочей: embedded-таблица вариантов шейдеров, transient ring-буферы. Runtime — нет |
| Diligent https://github.com/DiligentGraphics/DiligentEngine | Apache-2.0 | Р | Именованная рефлексия ресурсов поверх bind groups (SRB-паттерн) на базе naga IR: биндинг по именам, сигнатуры при создании пайплайна; Archiver-идея offline-пакетов PSO; continuous-alloc раскладка ресурсов. C++ RHI и WebGPU-бэкенд (дубль wgpu) — нет |
| wgpu+naga https://github.com/gfx-rs/wgpu | MIT OR Apache-2.0 | К (уже база) | Использовать полностью: pipeline constants как spec constants Filament; рефлексию/валидацию naga вместо парсеров пакетов; staged compilation для холодного старта. Свой HAL не писать |

### 1.2. GPU/Vulkan/шейдеры

| Источник | Лицензия | Решение | Что берём |
|---|---|---|---|
| VMA https://github.com/GPUOpen-LibrariesAndSDKs/VulkanMemoryAllocator | MIT | П | Стратегии TLSF/Linear и `VirtualBlock` (offset/size/alignment без устройства) → свой субаллокатор поверх `wgpu::Buffer`: TLSF для долгоживущих, ring/linear для транзиентов кадра, dedicated для крупных, свой budget/stats. VkMemory-раздачу под wgpu не берём |
| volk https://github.com/zeux/volk | MIT | ×/Р | Под wgpu не нужен (лоадер внутри wgpu/ash). Только паттерн кодогенерации таблиц, если появится свой ash-бэкенд |
| SPIRV-Cross https://github.com/KhronosGroup/SPIRV-Cross | Apache-2.0 OR MIT (+ CC-BY/KhronosFreeUse в LICENSES) | О | CLI-оракул в CI: сверять naga-рефлексию (офсеты, active ranges) с эталоном; эмиттеры GLSL/MSL/HLSL не нужны |
| Slang https://github.com/shader-slang/slang | Apache-2.0 + LLVM exception | О (гейт D5) | Только пребилд `slangc` в cook (Slang→SPIR-V/WGSL→naga-валидация), если WGSL-перестанet хватать (generics/модули). WGSL-эмиттер experimental — пинить версию, не шипить в рантайм |
| DXC https://github.com/microsoft/DirectXShaderCompiler | LLVM/NCSA | ×/О-редко | DXIL не ест wgpu. Только пребилд-конвертер чужих HLSL→SPIR-V при появлении таких ассетов |
| glslang https://github.com/KhronosGroup/glslang | мозаика: ядро BSD-3 (по REUSE.toml) | О | `glslangValidator` пребилдом, если появятся GLSL-шейдеры. HLSL-фронтенд deprecated — на нём не строить |
| SPIRV-Tools https://github.com/KhronosGroup/SPIRV-Tools | Apache-2.0 | О | `spirv-val` + `spirv-opt` пребилдами в cook/CI перед naga-ингестом SPIR-V из внешних источников |

### 1.3. Производительность, аудио

| Источник | Лицензия | Решение | Что берём |
|---|---|---|---|
| Tracy https://github.com/wolfpld/tracy | BSD-3-Clause | К | Крейт `tracy-client` опциональной фичей + GPU-зоны из существующих wgpu timestamp queries (через `wgpu-profiler`-паттерн или свой мост). Сервер Tracy — внешний инструмент разработчика |
| RenderDoc https://github.com/baldurk/renderdoc | MIT | О/Р | Внешний захват Vulkan-кадров wgpu (`renderdoccmd capture`); в примеры — capture-маркеры debug labels `begin_capture/end_capture`; headless без present не ловится — правило документировать |
| Perfetto https://github.com/google/perfetto | Apache-2.0 | ×/Р | Для десктопного движка избыточен (нужен демон/тяжёлый SDK, Rust — community). Референс: SMB-дизайн, если понадобится единый системный трейс |
| mimalloc https://github.com/microsoft/mimalloc | MIT | К (гейт) | Крейт `mimalloc` как `#[global_allocator]` за фичей; принимать только по A/B-замеру на своих бенчмарках (RSS + purge-задержки) |
| Taskflow https://github.com/taskflow/taskflow / enkiTS https://github.com/dougbinks/enkiTS | MIT / zlib | Р | Не тащить C++. Роль закрывает rayon; брать идеи: граф задач с зависимостями поверх rayon scope; pinned-задачи (main/render-поток) вручную по образцу enkiTS |
| Google Benchmark https://github.com/google/benchmark | Apache-2.0 | × | Заменяется criterion (уже принят в экосистеме) |
| miniaudio https://github.com/mackron/miniaudio | Public Domain OR MIT-0 | Р | Перекрыт cpal+kira+symphonia. Референс: node-graph, конверсии/ресемплинг |
| SoLoud https://github.com/jarikomppa/soloud | zlib/libpng | × | Стагнация с 2024, перекрыт kira. Референс: катаlog фильтров/процедурных источников как чек-лист паритета |
| Steam Audio https://github.com/ValveSoftware/steam-audio | Apache-2.0 (+ товарные знаки, Intel IPP бинарь) | Р | Референс №1 по spatial: окклюзия/трансмиссия (3-band EQ), volumetric occlusion, HRTF SOFA, hybrid reverb (probes+baking). Нативная зависимость нереалистична (Embree/OpenCL/IPP) — свой spatial-модуль на движковых рейкастах по их моделям |
| FAudio https://github.com/FNA-XNA/FAudio | zlib | × | Только XNA/FNA совместимость; новому движку не нужен |
| OpenAL Soft https://github.com/kcat/openal-soft | **LGPL-2.0-or-later** (датасет SADIE II — Apache-2.0 отдельно) | Р (clean-room) | Код не копировать и не линковать статически. Референс: структура MixHrtf, загрузчик `.mhr`, bsinc-ресемплер, ambisonics-декодер. Датасет SADIE II допустим отдельно по Apache-2.0 |
| Opus https://github.com/xiph/opus | BSD-3-Clause | К/FFI | Только для голосовой сети (`redox_net` voice): тонкая FFI-обёртка над libopus отдельным крейтом. DNN-ветку не трогать |
| Vorbis https://github.com/xiph/vorbis | BSD-3-Clause | × | Декодер уже в symphonia; энкодер не нужен (новые ассеты — Opus/WAV) |
| SDL_mixer https://github.com/libsdl-org/SDL_mixer | zlib | × | Тянет SDL целиком, перекрыт kira+symphonia. Референс: dlopen-загрузчики опциональных кодеков |

### 1.4. Физика, навигация, ECS

| Источник | Лицензия | Решение | Что берём |
|---|---|---|---|
| Jolt https://github.com/jrouwe/JoltPhysics | MIT | Р (алгоритмы) | FFI нет (C++ без C-API). Алгоритмы в свой Rapier-слой/контроллер: layered quadtree broadphase, island splitting больших стеков, speculative contacts, каталог констрейнтов как чек-лист (SwingTwist/Gear/Rack/Pulley/Path — по нужде игры) |
| Bullet https://github.com/bulletphysics/bullet3 | zlib (кроме Extras) | Р | Семантики сна/островов, Generic6DofSpring2, raycast vehicle — спеки поверх Rapier по нужде. Код старый, разработка замерла |
| Box2D v3 https://github.com/erincatto/box2d | MIT | Р (+FFI-опция) | Если понадобится встраиваемое 2D — единственный реальный FFI-кандидат (C-API). Паттерны в любом случае: generational IDs, graph-color параллелизм солвера, snapshot/recording для replay-тестов |
| Recast https://github.com/recastnavigation/recastnavigation | zlib-подобная | П/Р | Схема Recast→Detour→Crowd→TileCache уже повторяется своим бейком на rerecast. Добрать: funnel/string-pulling и фильтры Detour; **TileCache** (динамические изменения навигации, ~3,5k LOC логики) — портировать; crowd avoidance — по нужде толп. FFI оригинала не нужен |
| ReactPhysics3D https://github.com/DanielChappuis/reactphysics3d | zlib-подобная | × | Спим с 2025, слабее Rapier; только подтверждение ECS-расклада солвера |
| Flecs https://github.com/SanderMertens/flecs | MIT | П (механизмы) | Dirty-state на колонку архетипа + явный `mark_changed`; кэш рёбер table graph (`HashMap<(ArchId,CompId,±),Transition>`); sparse-компоненты как opt-in; observers lite (отложенный dispatch вне borrow). Не брать сразу: живые IsA-префабы с traversable-запросами, pair-фрагментация — гейты D3/D4 |
| EnTT https://github.com/skypjack/entt | MIT | П | Пейджевый sparse-set (страницы 1024–4096, `sparse: Vec<Option<Box<page>>>` + packed + payload страницами) для разреженных компонентов; политики удаления swap-remove/in-place-tombstone осознанно; signals → lite-observers. Group не переносить |
| Arch https://github.com/genaray/Arch | Apache-2.0 | П/Р | Формула чанка 16 КиБ + минимум entities на чанк (оценить против текущих растущих колонок: стабильность указателей, параллелизм по чанкам); transition-cache; ops-таблица компонентов {size,align,drop,copy}; CommandBuffer отложенных структурных операций |
| Friflo ECS https://github.com/friflo/Friflo.Engine.ECS | MIT | П | Relations как side-storage (отдельная таблица на тип отношения + обратный индекс target→источники) — дешевле пар-в-архетипе; padding ёмкостей колонок под SIMD (32/64); O(1) индексы по значению компонента (`ComponentIndex`) для редактора/игровых запросов |
| Bevy ECS https://github.com/bevyengine/bevy | MIT OR Apache-2.0 | П/Р | Change detection (см. Bevy выше), schedule с sets/conditions (уже частично есть); зависимость от крейта запрещена правилом владельца (§0.2 п.5) — только свои механизмы в `redox_ecs` |

### 1.5. Анимация, импорт, геометрия

| Источник | Лицензия | Решение | Что берём |
|---|---|---|---|
| ozz-animation https://github.com/guillaumeblanc/ozz-animation | MIT | П (формат/алгоритмы) | Свой формат клипов поверх glTF-импорта: SoA-треки группами по 4, ключи сортируются по времени; iframe-кэш сэмплера; офлайн-оптимизатор: Ramer–Douglas–Peucker-децимация с иерархическим допуском (1 мм / 10 см по цепочке потомков); two-bone IK формулами (pole/twist/soften) — сверить со своим солвером |
| ACL https://github.com/nfrechette/acl | MIT | П (квантователь) | Свой Rust-квантователь в cook: drop-w/drop-largest variable bits для кватернионов, устранение constant/default подтреков, сегментный range reduction (ideal 16 / max 31 сэмплов), shell-метрика ошибки, keyframe stripping по contributing error. MVP без database/streaming LOD. Библиотеку не линковать |
| meshoptimizer https://github.com/zeux/meshoptimizer | MIT | К (уже есть) | Оставить Rust `meshopt`. Подключить по нужде: `simplifyWithAttributes/Update` для LOD, `buildMeshletsSpatial` при RT-кластерах |
| Assimp https://github.com/assimp/assimp | BSD-3-Clause (по сути) | О (fallback) | Не линковать. Только внешний CLI как офлайн-fallback для редких форматов (Collada/3DS/STL), с конверсией дампа своим слоем |
| ufbx https://github.com/ufbx/ufbx | MIT OR Unlicense | О/FFI (cook) | Основной кандидат офлайн-FBX в `redox_cook`: `cc` компилирует `ufbx.c`, `bindgen` по `ufbx.h`, тонкий C-shim флэттит сцену в Rust-DTO и освобождает сцену внутри C. Только cook, не рантайм |
| OpenFBX https://github.com/nem0/OpenFBX | MIT | × | Abandoned (автор отсылает в ufbx). Не использовать |
| TinyGLTF https://github.com/syoyo/tinygltf | MIT | ×/Р | Заменён Rust-крейтом `gltf`. v3 — alpha, governance-риск (PR от спонсоров). Не брать |
| KTX-Software https://github.com/KhronosGroup/KTX-Software | Apache-2.0 (+ per-file исключения, `etcdec` не-OS) | О | Только офлайн CLI `ktx create/encode` prebuilt-релизом, пин **v4.x** до стабильного v5 (v5.0.0-rc2 ломает API). `libktx` в движок не линковать; per-file аудит при любом заимствовании |
| Draco https://github.com/google/draco | Apache-2.0 | ×/О-редко | meshopt-кодеки закрывают геометрию без `.drc`. Внешний `draco_decoder` CLI — только если придут чужие Draco-ассеты. PMC experimental — не использовать |
| OpenUSD https://github.com/PixarAnimationStudios/OpenUSD | Tomorrow License 1.0 (модиф. Apache-2.0) | Р/О-импортёр | Рантайм не брать. Идеи: стек мнений strong→weak, session layer для предпросмотра правок редактора, секционный crate с интернингом строк, ленивая подгрузка payload. Импортёр `.usda/.usdc` — только при внешнем USD-пайплайне |
| glTF Sample Assets https://github.com/KhronosGroup/glTF-Sample-Assets | per-asset | О (тесты) | Только как тестовые ассеты с проверкой лицензии каждого файла; в репозиторий — выборочно с атрибуцией |

### 1.6. Сериализация, хранение, редактор/GUI

| Источник | Лицензия | Решение | Что берём |
|---|---|---|---|
| FlatBuffers https://github.com/google/flatbuffers | Apache-2.0 | К (пилот, гейт D6) | Пилот для mmap-паков горячих структур с verifier перед доступом; принимать по замеру против текущего формата (postcard/RON). Не для всего подряд |
| simdjson https://github.com/simdjson/simdjson | Apache-2.0 OR MIT | Р | C++ не тащить. Референс stage-1 структурного индекса — если свой JSON-импортёр станет узким местом; в Rust сначала замер `serde_json` |
| Protobuf https://github.com/protocolbuffers/protobuf | BSD-3-Clause | ×/Р | Для игровых данных не нужен (материализует сообщения). Wire-интероп при необходимости — `prost`. Идея: unknown fields при миграциях схем |
| SQLite https://sqlite.org / https://github.com/sqlite/sqlite | **Public Domain** (`src/` целиком) | К (пилот) | `rusqlite` (bundled) для метаданных редактора: каталог ассетов, теги, индекс превью, WAL. Не хранилище бинарных паков; миграции схемы — на приложении |
| Zstandard https://github.com/facebook/zstd | BSD-2-Clause OR GPL-2.0 (выбор) | К/О | Опция сжатия дистрибуционных/архивных паков и билдового кеша (крейт `zstd`, BSD-ветка). Random access — резать на независимые frame со своим индексом |
| LZ4 https://github.com/lz4/lz4 | BSD-2-Clause (`lib/`) | К (уже есть) | Остаёмся на pure-Rust `lz4_flex` для горячих секций; поверх block-формата — собственный заголовок секции |
| xxHash https://github.com/Cyan4973/xxHash | BSD-2-Clause | К | `xxhash-rust` (XXH64 seed=0 / XXH3_64) для ключей кешей ассетов/шейдеров. Не для недоверенных ключей |
| Dear ImGui https://github.com/ocornut/imgui | MIT | Р | C++ не брать (egui нативно). Семантика для своих виджетов: drag speed/format/clamp, invisible-button + hovered/active для кастомных контролов вьюпорта, sizing-политики таблиц, clipper больших списков |
| ImGuizmo https://github.com/CedricGuillemet/ImGuizmo | MIT | Р/П (математика) | В egui-гизмо: битмаска операций по осям + uniform scale, snap тремя массивами, local bounds, ray-plane drag с выбором плоскости по хендлу, axis flip/limits, наружу hovered/active handle type. Декомпозицию кватернионами (glam), не Эйлером. Крейт `transform-gizmo-egui` — оценить вместо самописа |
| Blender https://github.com/blender/blender | GPL-3.0 | Р (DCC) | Только внешний DCC/экспортёр. Код не трогать |
| BRUTAL https://github.com/ahwootech/BRUTAL | BRUTAL License (MIT+атрибуция) | Р/П (идея) | Код не копировать (лицензионные обязательства с логотипом). Переносим идеи: crash-tail ring, buddy-партиционеры с generation-хендлами, `ByteSize/ElementCount`-дисциплину newtype, метрики джобов окном 50, текстуры-абстракции/планировщик заливки, VertexInput→derive, пресеты пайплайнов, пример-на-крейт, гейт уровня лога до форматирования |

## 2. Фазы

### Phase 0 — Правда и гигиена (предусловие всех фаз)

Цель: документация, CI и гейты перестают врать; объёмы работ ниже опираются на факты.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F0-01 | Синхронизировать статус-документы с кодом | Переписать устаревшие места `README.md` (§2, §3, §18), `ARCHITECTURE_REALITY.md` (ddgi CPU→gi_update GPU-трасса; скиннинг Auto; ragdoll/joints лимиты+моторы есть), `PROJECT_MAP.md` (19→30 крейтов), `PROGRESS.md` (CI «не запускался», SDK «не сделан», скриптинг «не начат»); поправить противоречие `vg_enabled` (док `KNOWN_LIMITS.md:36` vs код `viewport_prefs.rs:31` = true) и NAV-числа (9,5→2,48 мс, радиус 2 м). Либо пометить устаревшие документы superseded со ссылкой на статус-таблицу README как единственный источник правды | `grep` по перечисленным ложным утверждениям пуст; дата сверки в шапках документов = дате правок; `gen_crates_doc.py --check` зелёный |
| F0-02 | Починить гейт размеров файлов | `renderer/init.rs` 1043 строки при cap-исключении 1020 → разбить файл или осознанно поднять cap с записью причины; разобрать WARN >800 (`dispatcher.rs`, `render_host.rs`, `undo.rs`, `service.rs`) по существующему правилу 800 строк | `python scripts/check_file_sizes.py` exit 0 на чистом дереве |
| F0-03 | Честные гейты CI | Снять `continue-on-error` с clippy/docs/miri/deny после починки причин (72 missing-docs; wasmtime advisories — обновить или задокументировать исключение с датой пересмотра); включить job `editor-pipeline` (снять `if: false`) или удалить job как мёртвый; `golden-gpu` перевести на schedule-trigger | CI на main зелёный целиком; ни одного `continue-on-error` без комментария-причины и даты |
| F0-04 | `Cargo.lock` в git | Трекать lockfile (в workspace есть бинари `redox_editor`, `redox_cook`; сейчас lock вне git — невоспроизводимые сборки и пин deny) | `git ls-files Cargo.lock` не пуст; чистая сборка из клона воспроизводит версии |
| F0-05 | Scope-freeze: письменный список «не делаем» | ADR: что заморожено до закрытия фаз 1–3 (кандидаты: новые пост-эффекты, RT-GI сверх спайка GI-05, USD-импортёр, Steam Audio FFI). Правило отклонения PR по образцу CONTRIBUTING BRUTAL | ADR принят; новые задачи вне фаз требуют изменения ADR |
| F0-06 | Убрать фейковые инструменты | `--bench` редактора: либо настоящий замер кадра (GPU timestamp + CPU timeline), либо команда удаляется. Заглушки `--play` — задача F5-01, до неё HELP_TEXT обязан говорить «stub» | Нет инструментов, пишущих dummy-данные под видом замеров |

**Приёмка фазы 0:** ворота §0.1 зелёны на чистом `main`; ложных утверждений из аудита в доках не осталось; фаза 1 может стартовать.

### Phase 1 — Рендер: убрать баги (P0)

Цель: рендерер не врёт — все «молча не работает» либо починены, либо честно выключены флагами с тестами. База: 24 упавших теста из 250 сьютов, `wave7_gpu` SIGKILL.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F1-01 | Матграф не красит (A2) | `matgraph_draw` ×2, `mat07_vg_gpu`, `mat03_tex_gpu` красные: центр кадра 220,220,220 вместо красного. Разобрать цепочку RON→IR→WGSL→bind groups/слоты, починить генерацию или привязку; до починки — тест обязан падать громко, фича помечена experimental в доках | Тесты зелёные на lavapipe и на реальной GPU; красный тест на синтетическом графе |
| F1-02 | WPO графов (A5) | Вершинное смещение графов не двигает вершины/тени, bounds не растут, velocity неверна. Починить применение WPO в forward+shadow+velocity путях или запретить WPO-узлы с явной ошибкой валидации | `mat07_gpu`, `mat07_velocity_gpu` зелёные; тест bounds |
| F1-03 | Golden IBL (A3) | `ibl_ktx2` mean error 1.659 при tol 1.0. Найти расхождение KTX2-пути с генерированными картами (не переписывать эталон вслепую); после починки — перегенерировать эталоны отдельным коммитом с описанием причины | Golden зелёный на эталонном адаптере; на прочих адаптерах — допуск §F2-07 |
| F1-04 | Семантика `dag_traverse` (A4/B1) | Регистрация DAG-ассета безусловно включает проход (сфера меняет 1599 px при «выключенном» пути). Сделать флаг честным: дефолт, явное включение, тест `the_dag_path_is_off_by_default` <20 px | Тест зелёный; флаг документирован |
| F1-05 | Тихие пост-эффекты (A7) | SSR не меняет зеркальный пиксель, SSS-блюр не меняет кадр, рефракция (roughness-variance/max-diff). Каждый эффект: починить замером или отключить проход с ошибкой при включении + строка в KNOWN_LIMITS | Для каждого эффекта: тест «вкл ≠ выкл» по целевому пикселю, или честный disable |
| F1-06 | Туман (A8, A10) | Дальний пиксель не приближается к цвету тумана; fog-shafts ratio 1.020 при пороге 1.5; промах VSM-страницы трактуется как тень; отключение тумана не дропает transient (красный тест, в Linux-CI) | `fog_*` тесты зелёные; отношение fog-shafts ≥1.5 на тест-сцене или порог пересмотрен с записью причины |
| F1-07 | SIGKILL wave7_gpu (A1) | Сьюта убита по памяти/таймауту после 12 passed. Найти причину (рост памяти в цикле тестов?), починить или разбить на меньшие сьюты | `wave7_gpu` доходит до конца в CI |
| F1-08 | Лимит 10000 объектов (A11) | Буфер моделей на 10 000 `RenderObject`, лишние молча отрезаются. Поднять лимит растущим буфером с chunked-аллокацией ИЛИ hard-error при переполнении в debug + счётчик в диагностику кадра | Тест на >10000 объектов без паники и без молчаливой потери |
| F1-09 | MAT-08 двусторонность | Кадр, обязанный быть неизменным, меняет хэш; двухсторонний режим только в forward PBR, препассы/velocity/тени режут задние грани, граф флаг не получает. Либо дублировать варианты проходов для `double_sided`, либо дублировать грани при импорте как задокументированный путь | Тест неизменности хэша зелёный; политика задокументирована в ASSETS.md |

**Приёмка фазы 1:** `cargo test --workspace` — 0 failed на Linux CI и локально; каждый пост-эффект либо работает с тестом, либо выключен честно; `KNOWN_LIMITS.md` без пунктов «молча не работает».

### Phase 2 — Рендер: архитектура (frame graph, GPU-driven, бюджеты, верификация)

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F2-01 | Frame graph v2: ресурсы на графе (RND-09 шаги 3–4) | Перевести проходы на ресурсы графа; единый физический аллокатор транзиентных текстур по слотам (непересекающиеся времена жизни + совместимые дескрипторы); сейчас пул привязан к 4/6 транзиентов и экономия алиасинга = 0 байт | Отчёт графа показывает экономию памяти >0; `declared_passes_match_the_hand_written_frame` зелёный |
| F2-02 | Авто-вывод зависимостей (RND-09) | `verify_usage` из debug-only ручных `touch()` → постоянная проверка: лишние и необъявленные обращения = ошибка в debug, метрика в release | Тест с намеренно необъявленным доступом падает |
| F2-03 | Условные проходы с замером экономии (RND-09 шаг 5) | Граф не отсекает ни одного прохода; добавить условность (fog уже есть) с измеренной экономией GPU-времени на каждый | Отчёт профайлера: выключенный проход = 0 мс |
| F2-04 | GPU-driven forward | Сейчас CPU-инстансинг: сортировка по (mesh,material) каждый кадр + слияние в ренжи. Добавить GPU culling/instancing для обычного forward по образцу VG-прохода (indirect draw), CPU-путь оставить fallback | Бенч: CPU-время кадра на 3000 объектов не растёт линейно с числом групп; golden не изменились |
| F2-05 | Velocity в основном проходе | ObjectVelocityPass перерисовывает движущиеся объекты отдельным дроу. Слить velocity в forward (per-vertex motion_vectors), WPO-объекты включены | Один дроу движущегося объекта вместо двух; TAA-тесты зелёные |
| F2-06 | Прозрачные объекты | Сейчас CPU back-to-front по центру bounds каждый кадр, попиксельный переключённый дроу. Улучшить: сортировка по глубине с учётом объёма (slice-sort для больших), слияние соседних прозрачных в батчи где возможно | Тест пересекающихся прозрачных объектов; число дроу в профайлере |
| F2-07 | Адаптерные допуски golden | Эталон бит-exact только на RTX 4060 Ti; lavapipe даёт 1.659. Ввести per-adapter допуски (mean error по классам адаптеров) + ≥2 реальных адаптера в верификации; lavapipe — smoke-уровень с широким допуском | Golden зелёный минимум на 2 реальных GPU и lavapipe (smoke) |
| F2-08 | Лимиты устройства не только Vulkan | Повышенные `required_limits` запрашиваются только для Vulkan; иначе дефолтные 16 sampled, а VG-resolve требует 18. Негатиация лимитов по факту с даунгрейдом фич и явной диагностикой | На DX12/Metal-адаптере (или mock) нет паник валидации |
| F2-09 | Pipeline cache вне Vulkan | Сейчас `None` везде не-Vulkan → ~45 пайплайнов компилятся каждый старт. Реализовать дисковый cache для DX12/Metal где API позволяет, иначе замер и документированный бюджет холодного старта | Холодный старт 2-го запуска не хуже Vulkan-пути на ≥20% или бюджет записан |
| F2-10 | Hot-reload на все 72 шейдера | Пересобираются 13 групп/22 стема; 50 файлов (VG compute, GI, IBL, fog, SSR/SSS, Hi-Z, VSM, skinning, sky, particles) требуют перезапуска. Расширить релоад с пересозданием состояния или честно разделить: reloadable / restart-required списком в доках + тест на каждый reloadable | Список restart-required пуст или закрыт ADR; тест релоада на группу |
| F2-11 | Enforced GPU-бюджет | `MemoryBudget` считает атлас GI 64 МиБ в отчёте, но создание без проверки лимита; буферы подсистем исключены из подсчёта. Единый учёт всех аллокаций + отказ с ошибкой при превышении (не молчаливое создание) | Тест превышения бюджета → ожидаемая ошибка, не OOM wgpu |
| F2-12 | Субаллокатор буферов по образцу VMA | TLSF/Linear стратегии `VirtualBlock` поверх чанков `wgpu::Buffer` (свои ring для транзиентов кадра, free-list для долгоживущих), stats/budget в общий отчёт F2-11. Свой staging ring с watermark сабмита (паттерн BRUTAL StagingPool) | Бенч аллокаций; фрагментация и reuse видны в отчёте |
| F2-13 | Именованная рефлексия ресурсов (Diligent SRB + naga) | Биндинг по именам поверх bind groups: сигнатура собирается из naga IR при создании пайплайна, приложение биндит по имени ресурса, а не по слоту в лоб | Пример с переименованным WGSL-ресурсом без переписывания биндингов |
| F2-14 | Пресеты и VertexInput-derive (BRUTAL/Vulkan.Abstractions) | `const`-пресеты pipeline-стейтов (blend/depth/sampler — частично есть, довести до полноты таблиц); derive-макрос вершинного layout из полей структуры с валидацией (stride ≠ 0, дубли локаций, offset < stride), layout кешируется на тип | Тесты валидации; примеры не дублируют ручные layout'ы |

**Приёмка фазы 2:** граф реально экономит память; forward не зависит от CPU-сортировки на больших сценах; hot-reload покрывает все шейдеры или честно списочен; бюджет GPU enforced; golden верифицируется ≥2 адаптера.

### Phase 3 — Рендер: завершить технологии (VG, HLOD, матграф, GI)

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F3-01 | VG streaming сквозной (VG-03 шаги 4–6) | GPU-запросы страниц из compute-прохода, заливка в `PagePool` рантайма (сейчас pool — CPU-таблица, вызовов вне тестов нет), LRU-эвикция по фактическим запросам, бюджет страниц. Ворота памяти пройдены отрицательно (~55 МиБ из 256 МиБ) — шаг не блокируется бюджетом | Сцена с мешем > резидентного бюджета рисуется без CPU-подгрузок в кадре; счётчик page-in/page-out в профайлере |
| F3-02 | HLOD рантайм (VG-04) | CPU `step_cell_lod` + GPU-прокси одним средним цветом. Сделать выбор уровня на GPU (по экранному размеру ячейки в compute), прокси — с вершинным цветом/материалом вместо flat solid | Дальние ячейки без смены цвета при зуме; тест выбора уровня |
| F3-03 | Матграф в VG resolve (MAT-07) | UV всегда vec2(0), WPO не применяется, ≤8 граф-слотов (каждый — отдельный текстовый модуль с discard). UV из мешлета, WPO в resolve, слоты графов без плодения модулей и лимита 8 | VG-графовый объект с UV-зависимым узлом рисуется корректно; тест >8 слотов |
| F3-04 | Матграф полнота (MAT-04, MAT-05, MAT-06) | Coat/анизотропия из графа (вынести в SurfaceData); SSS — блюр диффузной части, а не всего цвета, профиль на материал; рефракция — выбор mip в `pbr.wgsl` + t_reactive маска для стекла | Тесты по каждому узлу на эталонной сцене; SSS/refraction тесты F1-05 зелёны штатными путями |
| F3-05 | GI герметичность (GI-01) | Свет просачивается сквозь стену 0,2 м при шаге проб 0,5 м: 35% яркости при цели 5%. Плотность проб у стен / коррекция весов / проверка Chebyshev-текстуры; написать CPU-эталонный тест `the_gi_matches_the_cpu_reference_within_tolerance` (сейчас отсутствует) | Тёмная комната ≤5% после 300 кадров; цветной bounce в допуске эталона |
| F3-06 | GI карточки и отражения (GI-02, GI-04) | LOD атласа радиации + мипы, эмиссия карточек не скалярная, атлас в enforced-бюджете (F2-11); отражения из кеша — с радиацией карточек, не только по пробам | Тест отражений с деталями карточек |
| F3-07 | SDF-кирпичи для больших мешей (GI-06) | `redox_cook bake-sdf` разбивает большой меш на кирпичи ≤ max вместо «один кирпич на весь меш»; стриминг страниц SDF привязан к стримингу сцены | Меш > max-world-size запекается и стримится |
| F3-08 | RFL-01 линейный HDR захват | Грани отражений проходят пост-цепочку в LDR-формат поверхности — яркие источники обрезаются. HDR-выход граней мимо tone mapping/bloom/TAA | Тест отражения яркого источника без клиппинга |
| F3-09 | RT-GI — только спайк с воротами (GI-05) | Не реализовывать без решения: спайк на wgpu (нет RT-пайплайнов API-уровня без расширений) — зафиксировать ADR: делаем аппаратный RT позже отдельным бэкендом или никогда | ADR принят; спайк-результат записан числами |

**Приёмка фазы 3:** VG стримится в рантайме и включён по умолчанию осознанно; HLOD работает на GPU; графовые материалы корректны в VG; GI не протекает в тесте; каждый пункт KNOWN_LIMITS по GI/VG/MAT закрыт или переведён в ADR-решения.

### Phase 4 — Ядро и ECS: метрики, столкновения структур, отношения

База аудита: диспетчер умеет `before/after`/`run_if`/`par`, но профилирование систем включено только в тесте диспетчера; `dispatcher.rs` 830 строк > лимита 800.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F4-01 | Живой SystemTiming | Включить `set_system_timing_enabled` в редакторе и примерах по умолчанию (сейчас вызов есть только в `dispatcher.rs:790` тесте); добавить агрегаты: история по кадрам, перцентили p50/p95, top-систем за N кадров | CpuTimeline редактора показывает живые данные без ручных флагов; тест |
| F4-02 | Метрики по шаблону BRUTAL | Скользящее окно 50 сэмплов (MovingAverage), два снимка состояния: консистентный и атомарный по полям; CAS-max для агрегатов | Юнит-тесты окна и снимков |
| F4-03 | Разбить `dispatcher.rs` | 830 → ≤800 строк двумя модулями (планирование/исполнение) без смены семантики | Гейт размеров зелёный; тесты диспетчера зелёны |
| F4-04 | Transition-cache архетипов (Arch/Flecs) | Кэш переходов «архетип ± компонент → целевой архетип + маппинг колонок»; структурное изменение = табличное копирование по кешу | Бенч spawn/despawn не хуже; тест маппинга колонок |
| F4-05 | Dirty-колонки + change detection | Ленивый dirty-state на колонку архетипа (Flecs), явный `mark_changed(entity, comp)`; тики added/changed на компоненте (Bevy) для рендер-заливок: `Changed<T>`-фильтр вместо пере-заливки буферов | Тест: мутация компонента видна query-фильтру; рендер не перезаливает неизменённые буферы (счётчик) |
| F4-06 | Оценка чанков (Arch 16 КиБ) | Сравнить текущие растущие колонки с фиксированными чанками 16 КиБ + минимум entities: замер spawn/итерации/параллелизма; решение ADR — остаться или мигрировать | ADR с числами; миграция (если принята) — отдельная цепочка спек |
| F4-07 | Sparse-компоненты opt-in (EnTT/Flecs) | Пейджевый sparse-set для компонентов с редким присутствием (не фрагментирует архетипы); query объединяет архетипный и sparse пути | Тесты query на смешанных компонентах; бенч разреженного компонента |
| F4-08 | Relations: side-storage (Friflo) vs пары (Flecs) — ворота D4 | Сначала side-storage: таблица на тип отношения + обратный индекс target→источники + каскады удаления. Пары-в-архетип — только для горячих отношений после профиля | ADR с выбором; тесты каскадов |
| F4-09 | Observers lite (Flecs) | События OnAdd/OnRemove/OnSet по comp_id с отложенным dispatch вне borrow (очередь событий, дренаж после итерации); полный query-matched observer с yield_existing — отдельной задачей позже | Тесты реентранси не падают; хуки on_add/on_remove не ломаются |
| F4-10 | Prefab v1 snapshot (Flecs) | Инстанцирование префаба копированием компонентов (+дети рекурсивно по именам); живой IsA с traversable-запросами — не в v1 (самый дорогой механизм Flecs) | Тест инстанцирования иерархии; override после спавна не течёт в префаб |

**Приёмка фазы 4:** профилирование живёт в проде; структурные изменения не пересчитывают сигнатуры; изменения компонентов детектируются без ручного списывания; sparse и relations доступны без фрагментации архетипов.

### Phase 5 — Редактор: из просмотрщика в инструмент

База: 9 крейтов, undo/автосейв/PIE-изоляция есть; пробелы по KNOWN_LIMITS EDT-A/B и аудиту клипа.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F5-01 | Настоящий `--play` | Standalone PIE-хост вместо stub-печати: окно, цикл, изоляция записи в мир (как in-editor PIE) | `--play` открывает сцену, играет 60 с без записи в файл-сцену; тест изоляции |
| F5-02 | Нативный файловый диалог (EDT-A-03) | Крейт `rfd` (нативные диалоги Win/Linux/macOS), заменить текстовый ввод пути | Диалог открывается нативно в smoke-тесте; fallback при отсутствии портала документирован |
| F5-03 | Per-instance overrides материала (EDT-B5) | UI overrides на `MaterialInstance`/компоненте сущности поверх asset-level Param | Две сущности с одним материалом имеют разные параметры в сцене и превью |
| F5-04 | Material preview живой (EDT-B5) | Отдельный viewport превью материала на renderer host (сейчас GPU-тесты `#[ignore="gpu: coordinator"]`, док-комментарий «report unavailable» устарел) | Превью сферы в редакторе; GPU-тест включён в CI |
| F5-05 | Debug view режимы (EDT-B3) | Unlit/Normals/Roughness/Depth через `ShaderDebugVizMode`/prepass export (по коду shading-маппинг частично есть — довести и починить устаревший комментарий) | Каждый режим отображается в viewport; скриншот-тесты |
| F5-06 | Плагины: настоящий loader или убрать стаб | `libloading`-загрузка нативных плагинов (сейчас `native.rs` — «dlopen not wired yet», кнопка UI хардкодит `plugin.dll`); манифест+версии API; при отказе — удалить кнопку и честно писать builtins-only | Тестовый плагин .so/.dll грузится в редакторе; битая DLL не роняет редактор |
| F5-07 | Честный bench | Живой замер кадра (см. F0-06) + GPU timeline из профайлера редактора | Отчёт bench с реальными числами двух запусков в допуске ±5% |
| F5-08 | GUI-верификация (EDT-A-05) | Сценарные тесты дополнить проверкой окна/viewport: golden-скриншоты редактора, smoke-открытие окна в CI (headless с пробным адаптером) | CI падает при поломке окна, а не пропускает |
| F5-09 | Gizmo уровня ImGuizmo | Оценить `transform-gizmo-egui` против текущего гизмо; недостающее добрать паттернами ImGuizmo: bitmask операций по осям, uniform scale, snap тремя массивами, local bounds, ray-plane drag, axis flip/limits, наружу hovered/active handle | ADR выбора; snap и local/world режимы в тестах |
| F5-10 | Консоль редактора с типизированными командами | По образцу BRUTAL TerminalInterface: команды с атрибутами, типизированный разбор аргументов (векторы/числа/строки), история | Тесты разбора; help-вывод команды |
| F5-11 | Восстановление сессий (EDT-A-01/02) | Живость по pid (pidfd/OpenProcess — без unsafe-хаков, крейтом или std) вместо только heartbeat; OFPA-автосейв: ручка восстановления, а не только «предложение» | Тест мёртвого pid; восстановление мира после краша в тесте |

**Приёмка фазы 5:** редактор открывает проект, правит сцену/материалы, играет, бенчит и восстанавливается — без текстовых путей, стабов и молчаливых заглушек.

### Phase 6 — Скриптинг: из прототипа в продакшн

База: рантайм wasmi (+wasmtime фичей) работает, world queries есть; SDK без тестов; ввод — голые f32; hot reload теряет world.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F6-01 | Тесты SDK + CI wasm32 | Юнит-тесты `redox_script_sdk` (макрос, host-вызовы фейком); CI job с таргетом `wasm32-unknown-unknown` собирает пример `coins`; интеграционный тест не должен молча `return` без wasm — падать или быть отдельным job | `cargo test -p redox_script_sdk` >0 тестов; CI job зелёный |
| F6-02 | Полный ввод в скриптах | API действий/состояний ввода (`InputState`, экшены, pressed/released) вместо только именованных f32; именованные f32 оставить совместимым путём | Пример скрипта на экшенах; тест эмуляции ввода |
| F6-03 | Hot reload без потери мира | После reload автоматически переставлять world queries и переносить outputs/events по миграции (не «обязан заново» в голове автора скрипта) | Тест: reload во время игры сохраняет привязки мира |
| F6-04 | Судьба wasmtime | Либо починить `cargo deny` по Cranelift-стеку и сделать wasmtime дефолтом, либо зафиксировать wasmi-only в ADR | deny зелёный; ADR записан |

**Приёмка фазы 6:** автор скрипта пишет геймплей без доступа к внутренностям хоста; релоад не ломает мир; SDK покрыт тестами.

### Phase 7 — Анимация: текстуры, импорт, сжатие клипов, IK

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F7-01 | Материал/текстура в скиннинге | `SkinnedModel` несёт материал; glTF-импорт не выбрасывает images (`_images` сейчас теряются); лиса в courier рисуется с текстурой штатными путём, не обходом примера foxrun | Screenshot-тест текстурированного скина |
| F7-02 | glTF-импорт полнота | Кубические сплайны семплируются корректно (не step→linear молча); mesh-трансформ ноды учитывается или явно отклоняется с ошибкой; морфы: тангенты применяются в скиннинге (CPU+GPU) | Тесты на кубических ключах и трансформ-нодах |
| F7-03 | 2D blend space | Направление+скорость (сейчас только 1D blend tree) | Тест бленда по диагонали |
| F7-04 | Аддитивные слои и события клипов | Additive-слой продуктивно (сейчас заглушки/отсутствие); события клипов (шаги) доходят до gameplay | Тест аддитивного слоя накладывается без дрейфа базы |
| F7-05 | IK ног по местности | Two-bone IK на неровной земле (foot placement по рейкасту), pole-вектор по образцу ozz | Тест шага по ступеньке |
| F7-06 | SoA-сэмплер с iframe-кешем (ozz) | Переход сэмплинга на SoA-батчи (треки группами по 4, ключи по времени) + контекст-кеш текущих ключей с битмаской outdated; iframe-интервалы для сика | Бенч сэмплинга на 100+ суставах; побитовая детерминированность |
| F7-07 | Офлайн-оптимизатор клипов в cook (ozz+ACL) | Децимация RDP с иерархическим допуском (ошибка по цепочке потомков, per-joint override) → квантование своего формата: drop-largest variable bits кватернионы, constant/default подтреки выкидываются, сегментный range reduction (ideal 16/max 31), shell-метрика; метрики ошибки в отчёт cook | Клип после оптимизации в допуске px-ошибки; размер клипов замерен в BENCHMARKS |
| F7-08 | GPU-скиннинг нормалей | Normal map у скинов: тангенты в GPU-пути (сейчас фикс. тангент) | Тест нормалей на согнутом суставе |

**Приёмка фазы 7:** glTF-модель с текстурой/морфами/кубическими ключами играет штатно; клипы сжимаются офлайн с измеренной ошибкой; сэмплер не аллоцирует в кадре.

### Phase 8 — Физика, навигация, аудио, ввод: довести и проверить на железе

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F8-01 | PHY-06 закрыть | Перенос вращения платформы неполный, дрейф 4–5% без найденной причины. Корневой разбор (порядок применения трансформов платформы vs контроллера), фикс, регрессионный тест | Дрейф ≤0,1% на тесте круговой платформы; 📌 снят |
| F8-02 | Ragdoll под произвольные фреймы | Шаблон гуманоида предполагает Mixamo-pose; кости с повёрнутыми фреймами требуют ручного шаблона — добавить авто-вычисление осей из скелета или честный валидатор шаблона с ошибками | Тест ragdoll на не-Mixamo скелете |
| F8-03 | Nav: цель 1 мс / 200 агентов (NAV-05 шаги 2–4) | Избегание на 20 Гц (путь 4 Гц, сохранённая желаемая скорость между апдейтами); усыпление агентов без цели/соседей; `dodgy_2d` напрямую параллельно по равномерной сетке (UniformGrid 2 м) с детерминизмом по id; бенчмарк вывести из `#[ignore]` в видимые измерения (nightly) | 200 агентов < 1 мс на ядре в одной конфигурации ИЛИ принятое владельцем число с ADR; качество без столкновений в коридоре |
| F8-04 | Nav TileCache (Recast) | Динамические препятствия: инкрементальная перестройка тайлов по маркерам (box/cylinder), таймслайсинг апдейта | Дверь/блокада меняет проходимость без переbake мира; тест |
| F8-05 | Аудио: живая верификация | Матрица проверок на реальном устройстве: spatial, окклюзия, адаптивная музыка со стемами, кроссфейд — чек-лист QA с записанными результатами; `audio_lab` должен играть звук (сейчас только показывает решение по cue) | QA-чеклист закрыт владельцем/тестером; окклюзия слышна в демо |
| F8-06 | Окклюзия per-source lowpass | Отдельный kira-трек на эмиттер с lowpass по окклюзия-фактору (модель трансмиссии Steam Audio: occlusion factor + 3-band EQ — упрощённый вариант 1 полосы) | Тест затухания ВЧ за стеной фейком+живой сценой |
| F8-07 | Адаптивная музыка + кроссфейд микс | Снять взаимоисключение слоёв адаптивной музыки и кроссфейдов; демо-стемы в репозиторий (лицензионно чистые) | Одна сцена демонстрирует оба механизма одновременно |
| F8-08 | Ввод: железная матрица | IME с CJK (Win/Linux), геймпад (2–3 модели): ручные проверки с записью в QA; покрытие `input/state.rs` (было 32%) поднять тестами | QA-записи по каждой паре ОС×устройство; покрытие >80% |
| F8-09 | Spatial-трек развития (опционально, гейт D6) | Свой spatial-модуль по моделям Steam Audio/OpenAL (HRTF-кроссфейды, окклюзия рейкастами движка) ИЛИ зафиксировать текущий уровень suficiente. FFI Steam Audio не подключать без отдельного ADR | Решение записано; при реализации — тесты HRTF/окклюзии |

**Приёмка фазы 8:** PHY-06 и NAV-05 закрыты числами; аудио и ввод проверены на железе, а не только юнитами; известные провалы бюджетов сняты или приняты ADR.

### Phase 9 — Ассеты, импорт, сериализация

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F9-01 | Кнопка PNG→KTX2 в редакторе | Переиспользовать `redox_cook::texture::encode_ktx2` из import- диалога редактора (сейчас только CLI cook) | Импорт PNG в редакторе даёт KTX2 и превью |
| F9-02 | Живой статус стриминга в браузере | Показывать резидентное состояние (`stream_status`, pending mips) рантайма, а не статичный probe заголовка | Смена статуса видна при стриминге большой текстуры |
| F9-03 | Текстуры: дескрипторы и планировщик (BRUTAL Texture.Abstractions) | Выделить backend-независимое ядро: таблица FormatDescriptor (packed/compressed/depth/stencil, размер блока), memory layouts по мипам (pitch/padding), планировщик заливки (batch/per-image, срез KTX1-паддинга, `RequiredBufferSizeBytes`) | Юнит-тесты раскладок для BC/UASTC/KTX2; кодеры не знают про GPU |
| F9-04 | Трейсинг загрузок (BRUTAL Texture) | Опциональный load tracing: стек загрузки с фильтрацией фреймов движка, счётчики total/current, диагностика в редакторе | Включённый трейсинг показывает путь загрузки текстуры |
| F9-05 | FBX-импорт в cook (ufbx) | `cc`+`bindgen`+C-shim флэттинга сцены в Rust-DTO (ноды/скиннинг/анимации), только офлайн; `UFBX_REAL_IS_FLOAT` или конверсия при флэттинге | Cook конвертирует тестовый FBX в сцену/клипы; битый файл — ошибка, не падение |
| F9-06 | KTX CLI офлайн | Подключить prebuilt `ktx` v4.x как внешний инструмент cook (не линковать libktx); пин версии, проверка выхода валидатором | Cook-encode через внешний ktx в CI-совместимом режиме |
| F9-07 | zstd-опция паков + xxHash ключи | `zstd` (BSD-ветка) как опция сжатия дистрибуционных паков рядом с LZ4 (независимые frame + индекс); `xxhash-rust` для ключей кешей ассетов/шейдеров | Бенч размер/паковка; кеш-ключи стабильны между запусками |
| F9-08 | FlatBuffers пилот (гейт D6) | Один горячий формат (например, индекс пака или метаданные мира) переписать на FlatBuffers с verifier; замер против текущего формата на реальном паке | ADR по числам: быстрее/медленнее — решение принято |
| F9-09 | SQLite для метаданных редактора (пилот) | Каталог ассетов/теги/индекс превью на `rusqlite` bundled, WAL; миграции схемы версиями | Редактор открывает проект с БД >10k ассетов без деградации UI |
| F9-10 | meshopt расширить | `simplifyWithAttributes/Update` для LOD-генерации в cook; `buildMeshletsSpatial` — только при RT-кластерах (гейт) | LOD-цепочки из cook; HLOD прокси из F3-02 питаются этим |
| F9-11 | Shader-офлайн гейты | В cook/CI: `spirv-val`+`spirv-opt` пребилдами для внешних SPIR-V; опционально `slangc` (гейт D5) и `glslangValidator` — только если появятся такие шейдеры. SPIRV-Cross CLI как оракул рефлексии в тесте | Внешний SPIR-V проходит val+opt+naga в CI |

**Приёмка фазы 9:** редактор импортирует текстуры и FBX без CLI; формат-ядро текстур отделено от кодеков; решения по FlatBuffers/SQLite приняты числами.

### Phase 10 — Сеть: геймплейный неткод (активна по решению владельца, 2026-12-14)

База: транспорт/сервер/клиент/ARQ/снапшоты есть; ECS-репликации и предсказания нет; payload упирается в `MAX_PACKET_BYTES`; HELLO не валидируется.

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F10-01 | Фрагментация и валидация | Фрагментация пакетов > MTU; валидация источника HELLO (токен/подпись по решению ADR), лимиты на неавторизованные пакеты | Тест спам-HELLO не кладёт сервер; большой снапшот доставляется |
| F10-02 | NET-02: ECS-репликация | Репликация указанных компонентов по снапшотам с delta, интерполяция удалённых сущностей | Два клиента видят движущуюся сущность третьего с задержкой ≤ снапшот-тика |
| F10-03 | NET-03: предсказание ввода | Client-side prediction + серверная сверка для character controller (PHY-фазы) | Тест рассинхрона при потере пакетов; откат без рывков > порога |
| F10-04 | Голос (Opus) — опционально | FFI-обёртка libopus отдельным крейтом, jitter buffer | Голосовой круг в net_chat-демо за loopback |

**Приёмка фазы 10:** мультиплеерная сцена играется по сети двумя процессами, репликация и предсказание покрыты тестами F10-02/F10-03. Фаза активна (решение владельца 2026-12-14), не parked.

### Phase 11 — Геймплей и игровой UI

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F11-01 | Текстовый ввод в игровом UI | Виджеты TextEdit/TextInput в `redox_ui::game`, подключение к `set_wants_text` и IME-стейтмашине `redox_input` | Ввод с CJK работает в courier-меню; тесты композиции |
| F11-02 | GAS-lite: продукт или заморозка | Либо расширить (теги, стекинг эффектов, таргеты, события), либо ADR «задел, не продукт» с честным README крейта. Сейчас 2 файла/762 строки/8 тестов — не продукт | Решение ADR; при расширении — тесты на каждый механизм |
| F11-03 | StateTree применимость | Редактор деревьев или хотя бы визуализатор текущего состояния в редакторе; при заморозке — ADR как в F11-02 | Дерево видно в редакторе или ADR |
| F11-04 | Локализация до продакшн | Плюралы RU×3/EN×2 уже есть; добавить fallback-цепочки, проверку отсутствия ключей в CI (скрипт по словарям) | CI падает на отсутствующем ключе |

**Приёмка фазы 11:** игровой UI умеет текст и IME; геймплейные системы либо работают, либо честно заморожены ADR.

### Phase 12 — Профилирование, аллокатор, диагностика крашей

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F12-01 | Tracy-интеграция | Крейт `tracy-client` опциональной фичей `tracy`: CPU-зоны по системам (стык с F4-01), GPU-зоны из существующих timestamp queries рендера; в CI — smoke, что зоны не падают при выключенном сервере | Трейс кадра виден во внешнем Tracy; без фичи — ноль оверхеда (compile-time) |
| F12-02 | RenderDoc в примерах | Capture-маркеры (`begin_capture/end_capture` debug labels) в courier/skinned_demo по клавише; инструкция в docs (Vulkan-путь, present-требование) | `.rdc` снимается из примера одной клавишей |
| F12-03 | Crash-tail и фоновый лог-писатель (BRUTAL Monitor) | В `redox_log`: memory-mapped ring (1024 слота × 4 КиБ, seqlock: seq+len+UTF-8 payload, заголовок 64 Б), panic-hook пишет последний лог в кольцо; bounded-канал 8192 drop-oldest, форматирование на писательском потоке, гейт уровня до форматирования, счётчики drop; нейминг запусков `<name>.<stamp>.<pid>`, свип мёртвых запусков при старте с восстановлением `<stem>.previous-crash.log`; watchdog-подпроцесс — опционально позже (исходники сабпроцесса BRUTAL в их репо отсутствуют — делать свой минимальный) | Тест: краш (panic) оставляет читаемый previous-crash.log; чистый выход кольцо удаляет |
| F12-04 | mimalloc гейт | Фича `mimalloc-global`: A/B замер на criterion-наборе (аллокации ECS/ассетов) + peak RSS; принимать только при выигрыше >10% без роста RSS >5% | ADR с числами |
| F12-05 | Критерий-бенчмарки как актив | Курируемый набор criterion: ECS spawn/query, dispatcher, asset load, nav update, skinning; nightly-запуск с трендом; `#[ignore]`-бенчи видимыми | Графики тренда публикуются; регрессия >10% видна |
| F12-06 | Аллокации в горячем пути — аудит | Поиск аллокаций в кадре (сортировки batching, Commands, логи): ScratchSpan-паттерн «стековый буфер или пул» для временных span'ов; пулы с потолком ёмкости (не возвращать >4 КиБ) | Отчёт аллокаций кадра в профайлере; ни одного растущего тренда |

**Приёмка фазы 12:** каждый кадр можно разложить в Tracy; краш оставляет хвост лога; аллокатор выбран замером.

### Phase 13 — Платформы и релизная гигиена

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F13-01 | DX12/Metal верификация | Прогоны skinned_demo/courier на Windows DX12 и macOS Metal (железо или CI-раннеры с GPU); найденное — в фазу 1/2 хвостами | Записи прогонов в BENCHMARKS; падения заведены задачами |
| F13-02 | macOS CI | Runner macos в ci.yml (build+test без GPU минимум) | CI зелёный на трёх ОС |
| F13-03 | Версионная политика | Решение ADR: workspace lockstep 0.x vs независимые патч-версии крейтов (BRUTAL-модель). Для движка по умолчанию — lockstep до 1.0 | ADR |
| F13-04 | Релизный чек-лист v0.1.0 | CHANGELOG по факту, теги, проверка `cargo publish --dry-run` для публичных крейтов или честный статус private workspace | Чек-лист в CONTRIBUTING выполнен |

### Phase 14 — Примеры и документация как продукт

| ID | Задача | Что сделать | Приёмка |
|---|---|---|---|
| F14-01 | Hello-пример на крейт (BRUTAL samples) | Один минимальный запускаемый пример (`examples/hello_*.rs`) на каждый публичный крейт + индекс в README examples с маршрутом «start here» | Каждый hello работает одной командой; список без дыр по крейтам |
| F14-02 | Demo-комбинации | Сохранить courier/skinned_demo/forest как демо; добавить демо на связки (nav+physics+anim, net+gameplay) по мере готовности фаз 8/10 | Демо запускаются по README-командам |
| F14-03 | Предотвращение дрейфа доков | Расширить `gen_crates_doc.py --check` проверками: число крейтов в PROJECT_MAP/README, счётчики тестов в PROGRESS, даты сверок старше 60 дней = warning в CI | CI ловит рассинхрон счётчиков |
| F14-04 | ADR-серия | Зафиксировать решения: D1 стек wgpu, D2 Bevy, D3/D4 ECS-модель, D5 Slang, D6 spatial/FlatBuffers/SQLite, D7 netcode-скоуп (см. §3) | ADR в docs/adr/, ссылки из фаз |

**Приёмка фазы 14:** новичок за 15 минут запускает hello по своему крейту и понимает, куда смотреть дальше; документация не расходится с кодом молча.

## 3. Решения-ворота (принимаются до старта соответствующих фаз)

| ID | Решение | Дефолт до решения | Критерий пересмотра |
|---|---|---|---|
| D1 | Стек: остаться на wgpu vs переход на ash+gpu-allocator (полный контроль GPU-памяти, VMA) | **wgpu**. VMA-стратегии портируются поверх `wgpu::Buffer` (F2-12) | Только доказанная профилем невозможность бюджетов/саб-аллокаций на wgpu |
| D2 | Зависимость от Bevy (bevy_ecs/bevy_render) vs свои механизмы по их образцу | **Зависимость запрещена (жёсткое правило владельца). Только свои реализации механизмов в `redox_ecs`/`redox_core`/`redox_render`** (change detection — F4-05; extraction-паттерн — только если понадобится разрыв main/render миров, своими силами) | Не пересматривается: правило владельца от 2026-12-14. Скрипт оценки bevy_ecs не запускать |
| D3 | Sparse-компоненты: делать сейчас (F4-07) или отложить | Делать после F4-04/F4-05, если игровой код покажет разреженные компоненты | Появление первого массового разреженного компонента |
| D4 | Relations: side-storage vs пары-в-архетип | **Side-storage (Friflo)**; пары — только горячим отношениям по профилю | Профиль показывает узкое место side-storage |
| D5 | Slang как авторский шейдерный язык | **Гейт с делегированием выбора владельцем (2026-12-14): «если полезен — можно работать». Оценка по аудиту: WGSL-эмиттер ещё experimental, компилятор тяжёлый; реальная польза — только при нужде в generics/модулях. Поэтому в ближайшие фазы Slang не входит; офлайн-`slangc` пребилдом в cook (F9-11) разрешён при первой доказанной такой нужде, с пиннингом версии и обязательной naga-валидацией | Доказанная потребность в generics/модулях шейдеров; до неё — WGSL |
| D6 | Spatial-аудио свой vs Steam Audio FFI; FlatBuffers/SQLite пилоты | Свой spatial по моделям Steam/OpenAL (F8-09); пилоты F9-08/F9-09 — по замерам | Замеры и ADR |
| D7 | Мультиплеер в скоупе движка | **Входит (решение владельца, 2026-12-14). Phase 10 активна**: NET-02 репликация и NET-03 предсказание — обязательные задачи; позиция в очереди — после Phase 3 по приоритету владельца | Решение пересматривается только явным решением владельца |

## 4. Риски

1. **Объём.** Это программа на месяцы при соло/малой команде. Порядок фаз — обязательный: 0→1→2 критичны, 3–14 можно резать по ценности. Не начинать Phase 3 до закрытия Phase 1.
2. **Регрессии рендера.** Фазы 2–3 трогают кадр целиком: каждая задача — golden/time-diff до и после, эталоны не переписывать без коммита-причины (F1-03).
3. **Портируемость.** Референс-код C++: портируются алгоритмы и интерфейсы, не текст. Любой перенос фрагмента — с файл лицензии в THIRD-PARTY и записью в ADR.
4. **Проверка на железе.** Фазы 5/8 требуют живых устройств и GPU, которых в CI нет: без владельческих QA-прогонов приёмка этих фаз не наступает (правило QA-01).
5. **Pre-1.0 зависимости экосистемы** (Bevy, wgpu 30, rapier 0.36): пины версий + ADR при каждом мажорном апгрейде.

## Приложение. Соответствие существующим спекам (переиспользовать, не плодить дубли)

| Существующая спека/документ | Судьба в этом плане |
|---|---|
| NAV-05 (шаги 2–4) | F8-03 (исполнить шаги 2–4 спеки дословно) |
| VG-03 шаги 4–6, VG-04 | F3-01, F3-02 |
| RND-09 шаги 3–5 | F2-01…F2-03 |
| MAT-04/05/06/07/08 | F3-03, F3-04, F1-09 |
| GI-01…06 | F3-05…F3-08, F2-11 |
| PHY-06 | F8-01 |
| NET-02/03 | F10-02/F10-03 (гейт D7) |
| EDT-A-01/02/03/05, EDT-B3/B5 | F5-02, F5-04, F5-05, F5-08, F5-11 |
| AUD-03/AUD-05 | F8-05/F8-06 |
| KNOWN_LIMITS.md (все строки) | Каждая строка закрывается фазой выше или переводится в ADR; файл обновлять по ходу, не в конце |

**Конец спека.** Следующий шаг после утверждения: разбить Phase 0–1 на спеки `specs/<ID>.md` и начать с F0-01/F0-02.