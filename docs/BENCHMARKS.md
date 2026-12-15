# Benchmarks

Run: `cargo bench -p redox_ecs --bench world`. Numbers below are dated point
measurements on the machines named in each section (the 2026-10 Windows tables are
historical records; the maintained suite was seeded 2026-12-15 on the Linux dev
machine, i5-12400F / RTX 4060 Ti). Treat them as regression baselines, not promises.

## Curated criterion suite + nightly trend (F12-05)

The maintained set (54 benches) runs nightly in `.github/workflows/bench-nightly.yml`
(`--sample-size 50 --warm-up-time 2 --measurement-time 3`, `--save-baseline nightly`).
Committed baselines live in `benches/baselines/` (seeded 2026-12-15 on the Linux dev
machine, i5-12400F; refresh via `python3 scripts/bench_baselines.py save` after a
reviewed green run). `scripts/bench_trend.py` appends each run's means to
`docs/benchmarks/trend.jsonl` and redraws `docs/benchmarks/trend.svg`; a >10% worsening
of the last-7 median vs the previous-7 median is flagged as a warning (non-blocking —
hosted-runner noise). Publishing is maintainer-refresh: workflow artifacts carry the
raw criterion output; committed trend files update on review.

| Area | Command |
|---|---|
| ECS spawn/query + despawn | `cargo bench -p redox_ecs --bench world` |
| ECS Commands record/apply | `cargo bench -p redox_ecs --bench commands` |
| Dispatcher run (seq/parallel/conflict/run_if/timing) | `cargo bench -p redox_core --bench dispatcher` |
| Asset load (pak open/read, glTF, PNG decode, hash) | `cargo bench -p redox_asset --bench load` |
| KTX2 decode | `cargo bench -p redox_asset --bench ktx2` |
| Nav avoidance backend (+ radius sweep) | `cargo bench -p redox_nav --bench avoidance` |
| Nav ECS systems (avoid+move) | `cargo bench -p redox_nav --bench nav_systems` |
| Skinning CPU (+ morph deform) | `cargo bench -p redox_anim --bench skinning` |
| VG/meshlet build | `cargo bench -p redox_render --bench meshlets` |

Manual-only measurements (need a GPU adapter or the editor harness; listed in the
nightly summary as SKIPPED so they never silently vanish): `redox_render` GPU suites
(`gpu_skinning` thresholds, `object_count_bench`, `gi_bench`, `gi_cards_bench`,
`velocity_cost`, `tsr`, `motion_blur_spread`, `vg_dag_frame`, `wave7_gpu`, `sss_gpu`,
`fog_shafts_gpu`), editor scene-io/asset-scan numbers (`redox_editor` bench tests),
outliner 50k build (`redox_editor_scene`).

## F12-04: mimalloc gate (2026-12-15)

Interleaved A/B over this suite (system allocator vs mimalloc 0.1.52 `v2`,
opt-in `mimalloc-global` per bench crate): geomean +5.6% (grey zone), worst
bench −8.4%, median peak RSS +58% — **rejected as default** by the pre-set
gate; full numbers and decision in `docs/adr/0023-mimalloc-gate-rejected.md`.
The feature stays as measurement scaffolding for a future re-test.

## F12-06: hot-path allocation audit (2026-12-15)

Scratch/pool discipline (`redox_ecs::scratch`: inline-span + 4 KiB-ceiling
VecPool) applied to the measured hot paths: dispatcher parallel scheduling
(metadata borrowed from slots instead of cloned per frame, hash-set-free
access checks, reused layer buffers), Commands queue capacity retained
across flushes, nav systems + backend `update_agents_into` over scratch on
`NavWorld`, temp-free morph deform (per-vertex offsets, no 50k temp arrays),
render grouping/upload/shadow/VSM buffers reused via pools and fields.

Counting allocator (`redox_core` feature `alloc-count`, editor enables it)
feeds the profiler's per-frame allocation line; steady-state proof:
`warm_dispatcher_run_allocates_nothing` in `redox_core::alloc_count` tests.

Baseline comparisons after the changes (criterion `--baseline nightly`,
sample-size 30): `deform_morphed_all_into_50k_vertices` −9.3% (p<0.05),
`nav_systems/avoid_move_200` −9.6% (p<0.05), dispatcher parallel not worse
(−1.9%, n.s.). Nightly trend tracks the rest.

| Benchmark | Time |
|---|---|
| `spawn_bundle_100k` (two components per entity) | ~17.5 ms |
| `iter_100k` (`Query<(&Position, &Velocity)>`, sequential) | ~0.64 ms |
| `par_iter_100k` (same query, rayon) | ~0.20 ms |
| `add_component_10k` (archetype migration) | ~1.5 ms |

Animation: `cargo bench -p redox_anim` (64 bones, 60 keys per track, 50 000 vertices):

| Benchmark | Time |
|---|---|
| `clip_sample_64_bones` | ~4.3 us |
| `pose_skin_matrices_64_bones` | ~1.4 us |
| `deform_into_50k_vertices` (CPU skinning, 2 bones per vertex) | ~0.53 ms |
| `clip_sample_128_bones` (allocating `AnimationClip::sample`, F7-06) | ~8.5 us |
| `clip_sampler_into_128_bones` (`ClipSampler::sample_into`, reused pose, zero steady-state allocs) | ~6.6 us |

The cursor sampler is bitwise-identical to `sample` (determinism test in
`skeleton.rs` covers forward/backward/random seeks); the remaining win
headroom is the HashMap-by-name track lookup, which needs the track-storage
migration planned with F7-07's format.

## F8-03: nav avoidance (`cargo bench -p redox_nav --bench avoidance`, 2026-12-15)

Linux, Intel Core i5-12400F, release profile. Open 30x12 m floor; agents start on a grid
and walk to one goal. Each iteration is one 60 Hz `update_agents` call plus the harness-side
integration of the desired velocities, so the backend-only cost is lower than the numbers
below. `throttled_call` uses the default 20 Hz avoidance throttle (cached desired velocity
between backend ticks); `due_tick` disables throttling, so every call is a backend tick (the
peak a throttled frame can hit); `no_goal` is the sleeping case (no goals, no neighbours).

| Agents | Throttled call (amortised per frame) | Due tick (throttle off) | No goal (sleeping) |
|---|---|---|---|
| 50 | ~169 us | ~474 us | ~142 us |
| 100 | ~360 us | ~1.11 ms | ~299 us |
| 200 | ~782 us | ~2.32 ms | ~602 us |
| 400 | ~1.19 ms | ~3.19 ms | ~919 us |

The NAV-05 target (200 agents < 1 ms) is met amortised with the default throttle: 0.78 ms
per frame call at 200 agents, harness integration included. The backend tick peak is
2.32 ms every third frame. NAV-05 step 3 (direct `dodgy_2d` + uniform grid) is gated on
step 2 missing the target and was not triggered; revisit it if the due-tick peak matters.
Path-only baseline from the stage profile: ~0.45 ms at 200 agents.

## F7-07: offline clip optimization (`bake-clips`, 2026-12-14)

`redox_cook bake-clips assets/foxrun/Fox.glb <out>` (tolerance 1.0 mm,
12 quat bits): greedy key decimation under world-space error, then `.rclip`
v1 quantization. Input bytes estimated at 44 B/key (f32 time+T/R/S).

| Clip | Keys in → out | Bytes est. → `.rclip` | Max world err | px err @2m 1080p |
|---|---|---|---|---|
| Survey (idle) | 1660 → 1100 | 73 040 → 11 535 | 0.991 mm | 0.23 |
| Walk | 360 → 296 | 15 840 → 6 077 | <0.001 mm | 0.00 |
| Run | 500 → 408 | 22 000 → 6 887 | <0.001 mm | 0.00 |

Walk/Run source keys sit almost exactly on linear segments (error rounds
to zero at the reported precision); Survey is the binding case at the
tolerance edge.

Virtual geometry: `cargo bench -p redox_render --bench meshlets` (`build_vg_asset`, default 3-level LOD chain):

| Benchmark | Time |
|---|---|
| 8k triangles | ~8.8 ms |
| 32k triangles | ~37 ms |

Textures: `cargo bench -p redox_asset --bench ktx2` (RGBA8 KTX2 file, whole file decoded):

| Benchmark | Time |
|---|---|
| 1024 px, stored | ~272 us |
| 1024 px, Zstd | ~2.9 ms |
| 4096 px, stored | ~4.1 ms |
| 4096 px, Zstd | ~42.9 ms |

## GPU/CPU skinning threshold (ANM-04)

Measured 2026-10-30, release, RTX 4060 Ti (`cargo test --release -p redox_render --test gpu_skinning threshold_bench -- --ignored --nocapture`). Milliseconds per frame:

| vertices | characters | CPU | GPU, one submit each | GPU, one batch |
|---:|---:|---:|---:|---:|
| 500 | 1 | 0.076 | 0.071 | 0.036 |
| 500 | 10 | 0.256 | 0.377 | 0.068 |
| 500 | 100 | 2.479 | 2.666 | 0.238 |
| 2 000 | 1 | 0.099 | 0.027 | 0.023 |
| 2 000 | 10 | 0.907 | 0.367 | 0.063 |
| 2 000 | 100 | 11.738 | 3.635 | 0.305 |
| 10 000 | 1 | 0.501 | 0.034 | 0.030 |
| 10 000 | 10 | 4.987 | 0.287 | 0.054 |
| 10 000 | 100 | 51.608 | 3.245 | 0.566 |
| 50 000 | 1 | 2.982 | 0.049 | 0.050 |
| 50 000 | 10 | 31.230 | 0.402 | 0.227 |
| 50 000 | 100 | 262.608 | 3.800 | 2.134 |

Reading: at 500 vertices one mesh costs the same on both paths; from about 1 000 vertices the GPU wins even with a submit per mesh; for small meshes the GPU only wins when they are skinned together in one batch (`update_gpu_batch`). Hence `GPU_SKIN_MIN_VERTICES = 1024` and `GPU_BATCH_MIN_MESHES = 4`; `MORPH_COST_FACTOR = 2` is an estimate (the benchmark has no morph case).

## VG-02: выбор кластеров DAG на GPU (2026-10-30)

Тест `dag_bench_thousand_spheres` (`crates/redox_render/tests/vg_dag_frame.rs`, `--release -- --ignored --nocapture`): 1000 экземпляров сферы 99 856 треугольников (DAG строится 1,6 с), окно 512×512, порог ошибки 1 px, камера на расстоянии 30 м, 5 прогревочных и 30 замеряемых кадров. Отрисовано 56 228 кластеров.

| Что | Время |
|---|---:|
| GPU: `cluster_vg_cull` (в него входит обход DAG; отдельной метки у обхода нет) | 0,28 мс |
| GPU: `vg_visibility_resolve` | 1,03 мс |
| GPU: весь кадр по меткам | 1,61 мс |
| Стена: кадр от `render_frame_view` до `poll(wait)` | 12,75 мс |

Цель проход выбора ≤ 1 мс: по метке `cluster_vg_cull` (0,28 мс) достигнута; точное время обхода без отдельной метки не выделено. Расхождение «GPU 1,6 мс» и «стена 12,75 мс» означает, что кадр упирается в CPU (запись команд, загрузка данных экземпляров); причина не искалась. Замер на машине разработчика, не на эталонной станции; по умолчанию `VGConfig` мал для такого ассета (нужно `max_vertices` 1<<20, `max_indices` 1<<22), без этого `register_dag_asset` возвращает `None`.
## Motion blur spreading (PST-03)

Cost of the two tile compute passes and the spreading blur, `tests/motion_blur_spread.rs::spreading_cost_per_frame` (`#[ignore]`, 128×128, wall time per frame including the readback). Run: `cargo test -p redox_render --test motion_blur_spread -- --ignored --nocapture`.

| Spreading | ms per frame | Notes |
|---|---|---|
| off | not measured | run the ignored test on the owner's GPU |
| on | not measured | |
## TSR upscale (PST-07)

Bench: `cargo test -p redox_render --test tsr --release -- --ignored --nocapture`
(1080 and 2160 square targets, scales 1.0 / 0.77 / 0.67 / 0.5, wall-clock ms per
frame including readback, PSNR to the native frame). Measured 2026-12-15, RTX 4060 Ti:

| Target | Scale 1.0 | 0.77 | 0.67 | 0.5 |
|---|---|---|---|---|
| 1080² ms/frame | 6.96 | 4.98 | 5.00 | 3.44 |
| 2160² ms/frame | 17.11 | 12.47 | 12.12 | 11.74 |

PSNR vs native: ~44.7 dB at 0.77 (1080²), degrading to 38.6 dB at 0.5. At 2160² the
upscale win saturates early (~12 ms floor): output-resolution passes (TAA history,
bloom, tonemap) dominate there. Note every example ships `render_scale = 1.0`, so
this path is opt-in; the AA-mode defaults measured above are the always-on cost.

## VG-04: HLOD, 4000 объектов в 40 ячейках (2026-10-30)

Тест `four_thousand_objects_in_forty_cells_seen_from_300m` (`crates/redox_core/tests/hlod_measure.rs`, `--release -- --ignored --nocapture`). Камера на ~300 м.

| Режим | Вызовов отрисовки | `hlod_frame`, CPU |
|---|---:|---:|
| без HLOD | 4000 | 92 мкс |
| с HLOD | 40 | 152 мкс |

Число вызовов падает в 100 раз; GPU-время кадра не измерено (нужна сцена с загруженными прокси, загрузка `.hlod` при старте игры не подключена).

## RND-08 ворота (шаг 3 «два слоя страниц»)

`wave7_gpu::shadow_gate_walking_hero_cost` (ignored, release): пол + 40 статичных кубов + «герой» 0,5×1,8×0,5, идущий 120 кадров; кадр 128², VSM включён. Среднее грязных страниц 2,17 за кадр (порог 12); проходы теней (суммарно по меткам «shadow») 0,042 мс за кадр (порог 1,5 мс). Вывод: шаг 3 не нужен. Оговорка: синтетическая сцена, не Courier/Foxfire на 1080p; перепроверить на реальной сцене при жалобах.
## RND-10 шаг 1: стоимость прохода скорости объектов

Тест `object_velocity_pass_cost_table` (`crates/redox_render/tests/velocity_cost.rs`, `--release -- --ignored --nocapture`, 1024 квадрат, TAA включён). Сцена: 20 движущихся сфер по 5151 вершине, 3000 статических кубов, 50 прозрачных. Ворота: слияние при выигрыше ≥ 0,3 мс GPU или ≥ 15 % вызовов отрисовки.

| Режим | GPU, мс | CPU, мс | Вызовов forward | Вызовов скорости объектов | Всего |
|---|---:|---:|---:|---:|---:|
| (а) как сейчас | 1,902 | 3,908 | 3 | 20 | 23 |
| (б) без прохода скорости объектов | 1,878 | 3,649 | 3 | 0 | 3 |

Выигрыш: GPU 0,024 мс, CPU 0,26 мс, вызовов отрисовки −87 % (20 из 23). Формально ворота пройдены по вызовам (≥ 15 %), но абсолютный выигрыш мал: на этой сцене GPU почти не меняется. Решение о шагах 2–3 (скорость вторым выводом основного прохода) за владельцем; рекомендация — не делать, пока CPU-стоимость вызовов не станет узким местом.

## GI-01 G1: стоимость GI (заготовка, цифры — координатор)

Тест `gi_cost_by_quality` (`crates/redox_render/tests/gi_bench.rs`, `cargo test -p redox_render --test gi_bench --release -- --ignored --nocapture`). Сцена: комната Cornell и 3000 статических коробок на полу, 1080×1080, GPU-таймеры проходов `gi*` (трассировка и обновление атласов), среднее за 90 кадров.

| Качество | Лучей | Каскадов | Время GI, мс (GPU) | Цель |
|---|---:|---:|---:|---|
| High | 128 | 2 | _не измерено_ | — |
| Medium | 64 | 2 | _не измерено_ | ≤ 2,5 (ворота A7) |
| Low | 32 | 1 | _не измерено_ | — |

Если Medium выше 2,5 мс, в отчёте указывается число, без оптимизации в этом шаге.

## Граф кадра: память транзиентных целей (RND-09 шаг 5)

Пересчитано 2026-12-15 по актуальному объявлению `frame_graph(1920, 1080)`
(ранее было 6 транзиентов; `vg_clusters` и `hiz` теперь импорты, а не
транзиенты — тест `nothing_is_culled_and_slot_plan_is_valid` фиксирует 4):

| Транзиент | Формат | Байты при 1080p |
|---|---|---:|
| `depth` | Depth32Float | 8 294 400 |
| `normals` | Rgba16Float | 16 588 800 |
| `ao` | Rgba16Float | 16 588 800 |
| `hdr_color` | Rgba16Float | 16 588 800 |
| **Итого логических = физических (4 слота)** | | **58 060 800** |

Экономия алиасингом: 0 байт (0 %) — у четырёх транзиентов разные форматы
(`Depth32Float` против трёх `Rgba16Float` с пересекающимися временами жизни),
поэтому слот-план не может слить ни одну пару. Ping-pong цели пост-эффектов и
цели вне графа здесь не учтены.

## VG-03 ворота памяти: нужен ли стриминг (2026-10-30)

Ворота шага 3 спеки: стриминг нужен, только если память VG не помещается в бюджет. Бюджет — `stream_pool_mib` = 256 МиБ (значение по умолчанию из спеки VG-03, шаг 5). Замер: `VGSystem::gpu_bytes` (ёмкость буферов, выделяемых при `init_virtual_geometry`), считано по размерам структур: `CompressedVertex` 16 Б, индекс 4 Б, `VGInstanceData` 112 Б, `MeshletDescriptor` 64 Б. Фактическое заполнение (watermark) наружу не выводится; ёмкость — верхняя граница.

| Конфигурация | Вершины | Индексы | Экземпляры | Меши | Итого `gpu_bytes` |
|---|---:|---:|---:|---:|---:|
| `VGConfig::default()` | 4 МиБ | 2 МиБ | 0,44 МиБ | 4 МиБ | 10,44 МиБ |
| сцена `dag_bench_thousand_spheres` (1000 сфер, 99 856 треугольников) | 16 МиБ | 16 МиБ | 0,44 МиБ | 16 МиБ | 48,44 МиБ |

Буферы обхода DAG (`DagState`: до 2^16 кластеров, 2^17 child id, очереди 2^15) в `gpu_bytes` не входят. Оценка по константам с размером кластера 96 Б (из спеки VG-02): ≈ 6,5 МиБ, итого верхняя граница ≈ 55 МиБ = 22 % бюджета.

Текущие сцены (Courier, Foxfire, примеры) не вызывают `init_virtual_geometry` вне тестов, VG в них не выделяется: память VG = 0.

Вывод: ⛔ стриминг не нужен при текущих сценах. Время загрузки не замерялось: DAG строится офлайн (1,6 с на сферу 100k треугольников), в рантайме загрузки ассета по сцене нет. Пересмотреть, если появится сцена с DAG-ассетами суммарно более ~200 МиБ или загрузка станет заметной.


## GI-02 G2: стоимость карточек (заготовка, цифры — координатор)

Тест `gi_cards_cost_for_200_static_objects` (`crates/redox_render/tests/gi_cards_bench.rs`, `cargo test -p redox_render --test gi_cards_bench --release -- --ignored --nocapture`). Сцена: 200 статических кубов, карточки на 0,25 м, SDF 128³, две каскады Medium (64 луча). Печатаются размер атласа карточек и время кадра с карточками и без них (CPU-часы вокруг отправки и ожидания; для пассов — GPU-таймеры `profiler.rs`).

| Показатель | Значение |
|---|---|
| Атлас карточек, МБ | _не измерено_ (расчёт: 2048² × 16 Б = 64 МБ) |
| `gi_card_light` (1/4 атласа), мс (GPU) | _не измерено_ |
| `gi_trace` с карточками, мс (GPU) | _не измерено_ |
| `gi_trace` без карточек (GI-01), мс (GPU) | _не измерено_ |
| Сумма GI-01 + GI-02, Medium, мс | _не измерено_; цель ≤ 2,5 (ворота A7) |

Если сумма выше 2,5 мс, по закрытию GI-02 снижаем число карточек (меньше текселей на грань) и частоту обновления света (1/4 → 1/8 строк), время не растим. Ожидание до замера: карточки добавляют к трассировке чтение трёх граней (три выборки и одна загрузка глубины на попадание), освещение — до 32 шагов SDF на тексель в обновляемой четверти атласа.

## Замеры финальной волны (2026-10-30, release, RTX 4060 Ti, 1080p)

| Что | Результат | Цель |
|---|---|---|
| GI-01: проходы `gi*`, Cornell + 3000 боксов, High / Medium / Low | 2,735 / 1,421 / 0,788 мс | Medium ≤ 2,5 мс ✅ |
| GI-02: карточки + пробы против одних проб, 200 объектов, 2 каскада (wall clock) | 0,336 против 0,258 мс (+0,08 мс) | GI-01 + GI-02 на Medium укладываются в 2,5 мс ✅ |
| VG-02: `cluster_vg_cull`, 1000 сфер (99 856 треугольников), DAG-путь | 0,29 мс; всего GPU-проходы кадра 1,74 мс; память VG 50,8 МБ | ≤ 1 мс ✅ |

Атлас карточек: 64 МиБ, таблица 200 записей, 0 отброшенных граней.


## SSS: стоимость блюра (MAT-05 шаг 4, 2026-10-30, release, 1080p)

Сфера на пол-экрана с SSS-материалом, TAA включён, среднее за 60 кадров (после 10 прогревочных). Блюр включён по умолчанию (`set_sss` не вызывается), для сравнения выключен `set_sss(None)`. Тест `sss_blur_cost_at_1080p` в `tests/sss_gpu.rs`.

| Прогон | Блюр вкл.: GPU, мс | Блюр выкл.: GPU, мс | Разница GPU, мс | Разница wall, мс |
|---|---|---|---|---|
| 1 | 3,201 | 2,630 | 0,571 | 0,622 |
| 2 | 2,989 | 2,519 | 0,470 | 0,402 |

Два прохода (`sss_blur_horizontal`, `sss_blur_vertical`) не имеют GPU-меток, поэтому стоимость каждого прохода отдельно не измерена. Оценка по кадру: 0,47–0,57 мс GPU, 0,40–0,62 мс wall. Цель ≤ 0,5 мс: на границе, между прогонами разброс больше 0,1 мс. ✅ / ⛔ не назначено (решает координатор).

## Число объектов (FOL-01)

Замер 2026-11-05 (dev-профиль с оптимизацией, один прогон `object_count_bench`, 512×512, среднее по 30 кадрам после 5 прогревочных). Команда: `cargo test -p redox_render --test object_count_bench -- --ignored --nocapture`.

| Объекты | Порядок | Кадр CPU, мс | prepare, мс | record, мс | submit, мс |
|---|---|---|---|---|---|
| 1 000 | случайный | 1,401 | 0,047 | 0,756 | 0,556 |
| 2 500 | случайный | 2,058 | 0,134 | 1,415 | 0,472 |
| 5 000 | случайный | 3,975 | 0,345 | 2,913 | 0,545 |
| 10 000 | случайный | 8,021 | 0,691 | 6,618 | 0,602 |
| 1 000 | отсортирован | 1,332 | 0,047 | 0,742 | 0,508 |
| 2 500 | отсортирован | 2,087 | 0,114 | 1,429 | 0,510 |
| 5 000 | отсортирован | 4,068 | 0,300 | 3,039 | 0,544 |
| 10 000 | отсортирован | 7,744 | 0,668 | 6,385 | 0,578 |

Вывод: стоимость линейная, около 0,8 мс на 1 000 объектов; главный участок это `record` (запись команд), порядок объектов почти не влияет (склейка соседей уже работает). При 10 000 объектов 8,0 мс CPU: выше порога 6 мс из `FOL-01`, поэтому шаг 3 (растущий буфер) отклонён (⛔), плотную растительность нужно делать GPU-слоями (FOL-03).

## Редактор: ввод-вывод (EDT-A7)

**Замер: координатор.** Исполнитель не запускал ни один замер; ниже записаны команды, состав замера и место для чисел. Пороги не заданы (ТЗ §18): фиксируется только цель на ревизию, что 10 000 сущностей сохраняются и открываются без заметного зависания UI (проверяется в B1 вручную).

Железо и окружение (заполняет координатор): CPU, ОЗУ, диск (SSD/HDD), Windows 11, профиль сборки (dev/release), версия Rust, коммит.

Команды (по одному разу, с `--nocapture`):

```text
cargo test -p redox_editor --test bench_scene_io -- --ignored --nocapture
cargo test -p redox_editor --test bench_asset_scan -- --ignored --nocapture
```

Сцены: 1 000, 10 000 и 50 000 сущностей с `Transform`, `Name` и `EntityGuid`, один родитель на каждые 10 детей (`EditorHarness::spawn_bulk`). Числа печатаются строками `entities=… save_ms=… load_ms=… snapshot_ms=… is_dirty_ns_per_call=…`.

| Сущности | Размер файла, байт | Сохранение, мс | Загрузка, мс | Снимок, мс | `is_dirty`, нс на вызов | Загружено |
|---|---|---|---|---|---|---|
| 1 000 | | | | | | |
| 10 000 | | | | | | |
| 50 000 | | | | | | |

`is_dirty` после A3 — позиция в стеке Undo: время не должно расти с размером сцены (проверяется сравнением строк таблицы).

Ассеты (`AssetService::open` и `tick`):

| Файлы | Создание, мс | Первое открытие, мс | Повторное открытие, мс | Пачка 1 000 новых, `tick`, мс | Пачка 1 000 изменённых, `tick`, мс |
|---|---|---|---|---|---|
| 1 000 | | | | | |
| 10 000 | | | | | |

Стресс «1 000 случайных операций с полным Undo» идёт в обычном прогоне сценариев (`s04_undo_stress`, фиксированный seed `0x5EED_A7_0001`), отдельного замера не имеет.

## EDT-B1: outliner на 50k сущностей (2026-11-14)

**Замер: координатор.** Исполнитель не запускал сборку и тесты. Порог для «кадра» outliner с высотой 800 px не задан — координатор заполняет после прогона.

Команды:

```text
cargo test -p redox_editor_scene outliner_model::tests::virtual_list_does_not_draw_all_rows_at_50k -- --nocapture
cargo test -p redox_editor_scene outliner_model::tests::bench_build_50k_entities -- --ignored --nocapture
```

Ожидание: `virtual_list_does_not_draw_all_rows_at_50k` ограничивает число строк отрисовки (≈ `800/20 + 1`, не 50 000); `bench_build_50k_entities` печатает время построения модели (порог внести сюда после замера).

| Что | Значение |
|---|---|
| Построение `OutlinerModel`, 50k | |
| Плоский список + виртуальное окно 800 px | |
## Редактор: `--bench` (EDT-C3)

**Замер: координатор.** Агент пишет JSON со схемой `BenchReport`; живой GPU заполняет `gpu_name`, драйвер и реальные кадры.

```text
redox_editor --bench <project_dir> --frames N --out report.json
```

Без wgpu timestamp queries длительности проходов в Profiler — **n/a** (см. `docs/KNOWN_LIMITS.md`).

## AA modes at 1920x1080 (2026-12-15, `tests/aa_modes.rs`)

Demo-like scene (floor + hero + coins + crates, ~15 objects), release, RTX 4060 Ti,
median GPU/CPU frame time over 30 frames after 5 warmup (`gpu_profiler.total_ms()`).
Before the fix, creation defaults enabled **both** Sharp AA and TAA (MSAA x4 targets
plus the TAA history chain) for every host that never called the AA setters — the
windowed examples included. Defaults are now Sharp-only; `enable_taa(true)` opts in.

| Mode | aa_sharp | taa | msaa | GPU ms | CPU ms |
|---|---|---|---|---|---|
| creation defaults (pre-fix) | true | true | 4 | 2.968 | 0.934 |
| sharp (MSAA+SMAA+RCAS) | true | false | 4 | 2.556 | 1.071 |
| taa (native scale) | false | true | 4 | 3.110 | 0.960 |
| none | false | false | 1 | 2.187 | 0.960 |
| sharp+taa (bug state, reproduced) | true | true | 4 | 2.888 | 0.969 |

Removing the accidental second AA path saves ~0.4 ms GPU/frame at 1080p (~14%);
none is cheapest but also drops MSAA to x1. All screen-space costs scale with pixel
count (1080p -> 1440p is x1.78 the pixels), which is why the same scene feels
heavier in fullscreen. TSR upscale proper (`render_scale < 1`) was not the cause:
the config default is native scale 1.0 in every example.

## F13-01: platform verification notes (2026-12-15)

- Windows (DX12 code paths): whole-workspace `cargo check --all-targets`
  for `x86_64-pc-windows-gnu` **green** (zig-cc cross toolchain; no Windows
  hardware run yet).
- macOS (Metal code paths): verification **skipped by owner decision**
  (2026-12-15); no macOS CI job (F13-02 likewise skipped). Hardware
  DX12/Metal frame runs remain open items.
