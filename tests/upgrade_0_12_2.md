# elk-rs 0.12.3 / ELK v0.12.2 Port Validation

Date: 2026-11-30. Package version: **0.12.3**. Target upstream references: **Java ELK v0.12.2** (including **v0.12.1**) and **elkjs 0.12.2**.
Branch: `port/0.12.2` (branched from `main` at `be2f0770`).

Per [VERSIONING.md](../VERSIONING.md) § 1, because `0.12.1` and `0.12.2` were already published for elk-rs patches on Java ELK `0.12.0`, the upstream ELK `v0.12.1` + `v0.12.2` port takes the next free patch version, **`0.12.3`**, across all 18 publishable Cargo workspace crates and all 7 npm packages (`python3 scripts/bump_version.py --check` -> `0.12.3`). All `0.12.3` optimizations preserve **100% public API compatibility** (0 breaking changes); a Zero-Copy Arena architecture is planned for **`0.13.0`**.

## Pinned Inputs and Environment

| Input | Version / Commit |
|---|---|
| ELK Java (`external/elk`) | `v0.12.2`, `cd287dc28adc79628ebaaee93d4e47b9e54f4622` |
| elkjs (`external/elkjs`) | `0.12.2`, `4ef2a1def157aab8a5ba6ae0807f888c982f8f7d` |
| elk-models (`external/elk-models`) | `ac5af2ba511c0037e4f347e8bd91f013950951c7` (unchanged) |
| Rust | `1.97.1` (`rust-toolchain.toml` / `mise.toml`), `[profile.release] lto = "thin"` |
| Java / Maven | Temurin OpenJDK `21.0.13.1`, Maven `3.9.16`, `-Ddash.skip=true` |
| JavaScript | Node `24` (development/Vitest/parity), Node `18.15.0` (CJS `simd128` WASM check), `elkjs@0.12.2` exact devDependency |
| WASM / NAPI | `wasm-pack 0.15.1` (`web` ESM + `nodejs` CJS, `crate-type = ["cdylib"]`, `RUSTFLAGS="-C target-feature=+simd128"`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `wasm-opt -O3 --enable-simd`, `WasmSmallBinAlloc`), NAPI `darwin-arm64` (`mimalloc` `local_dynamic_tls` on Unix non-musl, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `12.3 MiB -> 6.9 MiB`) |
| Measurement machine | Mac mini (`Macmini9,1`), Apple M1, 8 cores (4P+4E), 8 GB RAM, macOS `27.2` (`26B123`) |

No files inside `external/` were modified. Java verification builds ran from an isolated worktree outside the repository.

## Upstream Changes Ported (ELK v0.12.1 + v0.12.2 and elkjs 0.12.2)

### ELK Java v0.12.1 + v0.12.2

- **Self-loops**: deterministic opposing self-loop side ordering (`#1188`/`2228710c`, `SelfLoopRoutingDirector`); four-sided self-loop label placement using rightmost port side (`#1225`, `SelfLoopLabelPlacer`); splitting self-loop ports at the first non-negative flow (`#1227`, `SelfLoopPortRestorer`); preserving inside self-loop port constraints (`#1230`, `ElkGraphImporter` + `SelfLoopPortRestorer`); translating inside self-loop labels with their parent node (`#1232`, `CompoundGraphPostprocessor` + `BreakingPointInserter`).
- **Layered crossing minimization, layering, wrapping, and end labels**:
  - Checking `port_influence != 0.0` alongside `node_influence != 0.0` when choosing the model-order crossing counter (`#1210`, `LayerSweepCrossingMinimizer`).
  - Ignoring in-layer constraints whose target is outside the node's layer (`#1221`, `InteractiveLayeredGraphVisitor` ported and wired).
  - Refusing BF/DF model-order layerers on edges that do not point forward (`#1219`, `BreadthFirstModelOrderLayerer` + `DepthFirstModelOrderLayerer`).
  - Refusing model-order strategies on nested graphs under `INCLUDE_CHILDREN` (`#1241`, `ElkLayered`).
  - Forbidding only listed cut indices in `wrapping.validify.forbiddenIndices` and fixing graph-wrapping cut validation (`#1223`, `#1245`, `SingleEdgeGraphWrapper` + `GraphStats`).
  - Deterministic end-label group ordering and removal of no-op `addAll` in `EndLabelSorter` (`#1216`, `#1217`).
  - Deterministic edge order in spline hyperedge segments (`#1229`).
  - Output option metadata (`positionId`, `layerId`) definitions (`#1234`, `LayeredMetaDataProvider`).
- **Rectpacking**: handling more than two equal candidates in area approximation (`#1215`, `#1214`), consistent tie-breaking in `InteractiveNodeReorderer` (`#1237`), and setting parent row when compaction places a block beside another (`#1239`).
- **SPOrE**: seeded random shifting of coincident node centers with `RANDOM_SEED` option support on `sporeCompaction` and `sporeOverlap` (`#1242`), keeping node centers unique across overlap-removal iterations (`#1244`), and reporting all overlaps of an inserted node in `ScanlineOverlapCheck` (`#1247`).
- **Core / Common**: `GraphFeature::COMPOUND` description spacing (`#1202`), plus `RecursiveGraphLayoutEngine` / `CellSystem` adjustments needed for nested layout parity.

### Latent Rust Bugs Fixed Along the Way

Porting the upstream regression tests and profiling the synthetic suite exposed pre-existing Rust divergences that were fixed:

1. `SelfLoopPortRestorer::sl_port_net_flow`: fixed net-flow sign/accounting for restored self-loop ports.
2. `CompoundGraphPostprocessor`: fixed inside self-loop self-deadlock when locking source/target nodes on the same node.
3. `ensure_external_port_dummy`: prevented unintended port-constraints downgrade when adding external port dummies.
4. `LayerConstraintPostprocessor::graph_ref_for`: added hidden-nodes fallback when resolving the owning graph reference.
5. `AbstractRadiusExtensionCompaction::default()` (`org.eclipse.elk.alg.radial`): replaced `#[derive(Default)]` (which zero-initialized `compaction_step = 0`) with `Self::new()` (`compaction_step = 1`, matching Java's `private int compactionStep = 1;`). Previously, `RadiusExtensionOverlapRemoval::default()` moved nodes by `0.0` per iteration and spun through all 10,000 safeguard iterations without separating overlapping rings; added regression test `test_overlap_removal_uses_nonzero_default_step`.
6. Test harness helpers: matched `ElkLayered::run_layout_test_until` against `type_name()` and added identifier fallback in `ensure_no_model_order_strategies`.

### elkjs 0.12.2 Compatibility

- Exported `module.exports.default = FakeWorker` (with `__esModule: true` interop) in `plugins/org.eclipse.elk.js/js/elk-worker.js` (matching `elkjs` PR `#378`) and exported `./js/elk-worker.js` and `exports["."].types` in `plugins/org.eclipse.elk.js/package.json`.
- Updated `devDependencies.elkjs` to `"0.12.2"` (DisCo, restored by `elkjs` PR `#379`, is in elkjs since `0.12.1`; the update reduces `ELKJS_DRIFT` in JS parity from 20 to 3).
- Added seven regression tests in `plugins/org.eclipse.elk.js/test/testElk0122.test.js` (plus musl/exports/interop coverage in `testEntryPoints.test.js`).

## Performance Optimizations (100% API-Compatible & Parity-Preserving)

Nine hot-path areas were optimized across four passes (initial port pass + Phase 1, Phase 2, and Phase 3 profile-driven optimizations) with zero public API breaking changes and exact intermediate-step and final-output parity:

1. **Global Property Default Lookup, Core `ElkGraph`, and Lazy Layout Arena** (`org.eclipse.elk.graph/`, `org.eclipse.elk.core/`):
   - Cached `clone_verified: AtomicBool` on `Property<T>` (`Property::get_default()` / `is_cloneable()`), empty-map guard on `MapPropertyHolder::get_property()`, and `FxHashMap` registries in `ElkReflect`.
   - Eliminated O(N^2)/O(E^2) duplicate linear scans in `NodeChildList`, `NodeEdgeList`, `NodePortList`, `LabelList`, `EdgeSectionList`, and `ConnectableEdgeList` `add_internal` paths by relying on their enforced 1-to-1 containment/endpoint deduplication invariants.
   - Changed `LayoutArenaGuard` / `LAYOUT_ARENA` in `layout_arena_context.rs` to lazily materialize `Box<ElkGraphArenaSync>` only on the first `with_layout_arena` call, and read directly via `RefCell` in `RecursiveGraphLayoutEngine` (`read_node_prop` / `arena_children`), avoiding full-graph `MapPropertyHolder` cloning on every layout invocation. Downstream Rust callers invoking `with_layout_arena` must not hold an active `ElkGraph` `RefCell` borrow on that first call, as lazy `ElkGraphArenaSync::from_root` materialization borrows graph nodes and edges.
2. **Layered P3 Crossing Minimization** (`p3order/`, `l_node.rs`):
   - Precomputed port immutability, input counts, East/West ranges, 1-byte `port_io_flags` (`port_has_in`, `port_has_out`), and single-edge fast-path tables in `CrossMinSnapshot`; added lock-free `live_port_ids` (`deferred_port_sync`) and contiguous `SweepCopy::flat_live_ports`.
   - Replaced branch-mispredicting Fenwick loops in `CrossingsCounter` with a fixed-depth branchless Barth-Junger-Mutzel power-of-2 accumulator tree (`bjm_tree`, fused 1-pass query+update for single-edge ports) and rolling flat node-index buffers in `AllCrossingsCounter`.
   - Added packed register `(side_u8, encode_bary_key_u64)` inline stable insertion sort (`len <= 16`, NaN fallback to `cmp_ports`), hoisted `calculate_port_ranks_flat_layer`, register-accumulated `BarycenterHeuristic`, and conditional `ArenaSync` skip in `GraphInfoHolder` when no N/S ports, constraints, associates, or timing hooks are present.
3. **Layered P5 Orthogonal Edge Routing** (`p5edges/orthogonal/`):
   - Sweep-line `O(S log S + K)` over contiguous `ActiveSeg` with swap-free 1-to-1 conflict/crossing fast path and `crit_le_conf` gating, 16-byte flat `SegmentDep` + tiny `crit_deps` critical-cycle pre-check, 8-byte `FlatDep` CSR `HyperEdgeCycleDetector`, and reusable `RoutingScratch` / `FlatCycleScratch` buffers (including `topological_numbering_flat_into`, clearing `port_to_segment_map` immediately so zero `Rc` handles persist).
4. **`ArenaSync` Clone Elimination & `NetworkSimplex`** (`layered/graph/arena_sync.rs`, P4/P5/intermediate callers, `alg.common/networksimplex/`):
   - Added `LArenaBuilder::with_capacity` and `ArenaSyncOptions` (`from_lgraph_geometry_only`, `from_graph_for_p3`, `from_lgraph_for_p3`, `from_lgraph_nodes_only`) so P4/P5 placers and routers skip unused `MapPropertyHolder`, label, bend-point, and port/edge copies; replaced full `ArenaSync` builds in `ConstraintsPostprocessor` and `LayerSizeAndGraphHeightCalculator` with direct single-pass loops.
   - Stored `(opp_nid, eid)` pairs in `NetworkSimplex::tree_edges` for parent-edge DFS in `postorder_traversal`, added single-interval `tree_edge_head_interval`, and reused `head_buf` across pivots (cleared in `dispose`).
5. **Force Fruchterman-Reingold & Stress Majorization Explicit SIMD (NEON / SSE2 / WASM `simd128`)** (`org.eclipse.elk.alg.force/`):
   - Replaced dense `n x n` connections with sparse upper-triangle CSR and dropped per-iteration O(n log n) distinctness sorting in favor of inline SIMD `dx == 0 && dy == 0` mask detection with exact fallback.
   - Implemented explicit `aarch64` NEON (`float64x2_t`), `x86_64` SSE2 (`__m128d`), and `wasm32` `simd128` (`f64x2`) vectorized repulsion and stress kernels (no FMA, strictly ordered ascending IEEE-754 scalar accumulation for bit-for-bit parity), plus flat `apsp`/`w` matrices and exact O(V+E) BFS APSP in `StressMajorization`.
6. **Radial Layout** (`org.eclipse.elk.alg.radial/`):
   - Fixed `AbstractRadiusExtensionCompaction::default()` (`compaction_step = 1`), added `overlap_layer_soa_from` persistent index hint, added exact analytical O(n) radius-extension jump (`RadiusExtensionOverlapRemoval::extend`, with unequal-size regression test), and switched internal maps/sets to `FxHashMap`/`FxHashSet`.
7. **JSON API (`layout_api.rs`, `json_importer.rs`)**:
   - Eliminated the second `ElkGraphArenaSync::from_root` build during `transfer_layout`, added `IdMap` split string/int maps (zero-alloc `Value::String` lookups), dropped dead `edge_id_map` writes, combined per-node/port/edge/section `RefCell` borrows, replaced eager per-element coordinate/global maps with sparse coordinate maps and lazy memoized `resolve_global_xy`, added `"{}"` fast path in `GlobalOptions::parse`, and switched all internal maps/sets to `FxHashMap`/`FxHashSet` + inline `JsonPath`.
   - Added zero-allocation direct JSON output streaming (`JsonImporter::try_transfer_and_serialize`) for `layout_api::layout_json`: streams node/port/label/edge coordinates, `sections`, `bendPoints`, `junctionPoints`, and `container` directly into a pre-sized UTF-8 buffer without allocating tens of thousands of temporary `serde_json::Map`/`Value` nodes, with automatic fallback when `serde_json/preserve_order`, global defaults, pre-existing sections, coordinate-mode overrides, or self-loop/passthrough compaction apply (cutting `rust_api` JSON overhead by -34.7% and verifying 0 byte-for-byte diffs against `layout_value`).
8. **Release Build, NAPI, WASM, and JS Wrapper Optimization**:
   - Enabled workspace `[profile.release] lto = "thin"`, and configured NAPI/WASM distribution builds (`build.sh` & `.github/workflows/release.yml`) with `CARGO_PROFILE_RELEASE_LTO=fat`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`, and `CARGO_PROFILE_RELEASE_STRIP=symbols`; changed `org-eclipse-elk-wasm` to `crate-type = ["cdylib"]` so Cargo actually executes fat LTO on WASM (previously skipped when `rlib` was listed). NAPI `darwin-arm64` binary shrank from `12.3 MiB -> 6.9 MiB` (-44%, npm tarball `3.3 MB`).
   - Added `mimalloc` (`local_dynamic_tls`) to `org-eclipse-elk-napi` on Unix non-musl targets (`#[cfg(all(unix, not(target_env = "musl")))]`, safe for `dlopen`'d Node.js addons and avoiding Windows FLS worker teardown and musl cross-compile risks).
   - Added a bounded single-threaded L2-sized `WasmSmallBinAlloc` free-list cache (`12` classes `16..=1024 B`, `<= 2.38 MiB` cap, 0-byte memory growth across 30 consecutive `layered_xlarge` runs) wrapping `dlmalloc` on `wasm32` (benchmarking proved `talc` regressed allocation-heavy WASM scenarios by up to +41%, whereas `WasmSmallBinAlloc` improved small/medium/tree/radial/routing WASM by 19–43%), plus `layout_json_bytes` UTF-8 slice entry point (avoiding `wasm-bindgen`'s `charCodeAt` loop for `>= 256 B` JSON via `Buffer.from` / `TextEncoder`).
   - Enabled `RUSTFLAGS="-C target-feature=+simd128"` and `wasm-opt -O3 --enable-simd` for both browser ESM (`dist/wasm/`) and Node CJS (`dist/wasm-node/`) WASM bundles, documented in `plugins/org.eclipse.elk.js/README.md` (Chrome 96+, Firefox 89+, Safari 16.4+, Node 18+).
   - Optimized JS wrappers (`elk-api.js`, `index.js`, `load-wasm.js`, `index.browser.js`, `elk-worker.js`): empty `layoutOptions` fast path, zero-extra-microtask sync `JSON.parse` return (including post-init browser WASM), transparent `layout_json_bytes` dispatch, and fixed `index.js` to honor explicit `{ backend }`.

## Correctness Verification (Final Pre-Release Gate)

| Gate | Result |
|---|---|
| `cargo build --workspace` | 0 errors, 0 warnings |
| `cargo clippy --workspace --all-targets -- -D warnings` (`aarch64` & `x86_64-apple-darwin`) | 0 warnings on both targets |
| `cargo build --workspace --release` + `x86_64-apple-darwin` NAPI `fat LTO` cross-build | 0 errors, 0 warnings |
| `cargo check -p org-eclipse-elk-wasm --target wasm32-unknown-unknown` (plain & `+simd128`) | 0 warnings on both |
| `cargo test --workspace` (`scripts/run_fast_checks.sh`) | **1,167 passed, 0 failed, 2 ignored** (includes `test_streaming_layout_json_matches_layout_value_byte_for_byte`, `test_overlap_removal_uses_nonzero_default_step`, `test_overlap_removal_unequal_node_sizes_no_overshoot`, `memory_lifecycle` 14/14, `memory_allocations` 1/1 including unwind path, doc-test 1/1) |
| Full-corpus release `memory_allocations` (`ELK_MEMORY_MANIFEST`, all 1,998 models) | **1,998/1,998 passed** (1,997 normal + `588_hierarchicalLayoutNPE` expected exception; **0 retained bytes, 0 retained allocations**) |
| Static metadata & phase wiring parity (strict, against ELK `v0.12.2` Tycho `src-gen`) | **12/12 `status: ok`** (441 option pairs across 21 algorithms; +2 from `RANDOM_SEED` on `sporeCompaction` and `sporeOverlap`; layered phase wiring re-verified `ok`) |
| Full Model Parity (`MODEL_PARITY_STRICT=true`, ELK `v0.12.2` Java export + 3 reference patches) | **`total=1998, compared=1989, matches=1989, drift=0, skipped=9, errors=0, total_diffs=0`** |
| Strict Full Phase-Step Trace (ELK `v0.12.2` + 3 reference patches, `verify_phase_corpus.py`) | **`expected_inputs=1998, successful_layouts=1997, expected_errors=1, verified_steps=196407, failed_models=0, status=pass`** |
| Vitest (`plugins/org.eclipse.elk.js`, Node 24) | **64 passed, 0 failed** (15 test files, including explicit `backend` + multi-byte UTF-8 `layout_json_bytes`, `linux-x64-musl` mapping, structured `exports`/dual TS typings/`__esModule` interop, browser-safe `elk-worker.browser.js` lazy retry, `layout(graph, null)`/`toJSON()`/sync-throw hardening, and WASM fallback direct/fakeWorker/`worker_threads`) |
| Packed npm tarball install smoke (`@openedges/elk-layout` + `darwin-arm64`, Node `v24.22.1` & `v18.15.0`) | **Passed on both Node 24 and Node 18.15.0** (NAPI + isolated WASM-only, direct/fakeWorker/`worker_threads`, CJS & ESM `@openedges/elk-layout` and `@openedges/elk-layout/js/elk-worker.js`) |
| 3-way JS Parity — NAPI (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Web WASM `simd128` (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Node CJS WASM `simd128` (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| `publish_crates.py --dry-run --allow-dirty --expect-version 0.12.3` | **18/18 crates packaged & verified** |
| `publish_npm.sh --dry-run --expect-version 0.12.3` | **7/7 packages passed** (`@openedges/elk-layout-darwin-arm64@0.12.3`: `3.3 MB` tarball / `7.2 MB` unpacked; `@openedges/elk-layout@0.12.3`: `3.5 MB` tarball with both `dist/wasm/` and `dist/wasm-node/`) |
| Recursive 60 ms runtime budget (`check_recursive_parity_runtime_budget.sh`) | **8/8 scenarios passed** (`status: ok`, `violations: 0`, `box_sparse` `0.13 ms`, `fixed_dense` `0.41 ms`, max `4.51 ms`) |

## Performance Verification

Measurement machine: **Mac mini (`Macmini9,1`), Apple M1 (8 cores: 4 Performance + 4 Efficiency), 8 GB RAM, macOS 27.2 (`26B123`), Rust 1.97.1, Node 24**.
Do not compare these Apple M1 timings directly against historical Apple M3 Pro baselines in `tests/baselines/` or `tests/release_0_12_2.md`.

### Same-Machine Alternating A/B (`main` 0.12.2 vs `port/0.12.2` 0.12.3 Final — Rust, NAPI, and WASM)

All `0.12.2` baselines were built from a clean detached worktree of `main` (`be2f0770`) and compared in alternating 3-round runs (`stable,current` -> `current,stable` -> `stable,current`; 26 synthetic scenarios, 10 iterations, 3 warmups, median of per-round means per scenario, arithmetic mean across scenarios):
- Rust `perf_benchmark` (`mimalloc-alloc`, host load `8.67 -> 6.42`):
  - `0.12.2`: SHA-256 `dc7f74ae4b9cb6831e53995de8c30822030ac48605ea80b46c2d3f783a075b48`
  - `0.12.3`: SHA-256 `b520d21618d55af01c31b00243058ae30667f67104e9aa4680214d811673c676`
- NAPI & WASM (prewarmed WASM modules so TurboFan tier-up completes before timed rounds, host load ~`4.55`):
  - NAPI `0.12.2` (`12,910,512 B`): SHA-256 `6d4c792779b6089fdc0262f268a922e921a29cc8d3ca1345f1a386a739da62cc`
  - NAPI `0.12.3` (`7,221,424 B`, **-44.1% binary size**): SHA-256 `f897740f5bbad525a49dbe2c6a62aad3d2eef09a0c1f5900e44d2745232f008b`
  - WASM `0.12.2` (`5,474,208 B`): SHA-256 `3f1d5343429b9ecfba00e8351efd1685586f70bf11f3eb8ef0a60ced2fc73f67`
  - WASM `0.12.3` (`5,695,044 B`, `fat LTO` + `WasmSmallBinAlloc` + `simd128`): SHA-256 `4b319da0af89548a0b86aa1d6aa90c7104001598ed35d42d881780feb4e954e9`
  - WASM memory stability (30 consecutive `layered_xlarge` runs): **0 bytes delta** (`21,757,952 -> 21,757,952 B`).

Raw CSVs, binary hashes, and summary JSONs live under [`upgrade_0_12_2/perf/`](upgrade_0_12_2/perf/performance-summary.json) (`performance-summary.json`, `napi-wasm-0123.csv`, `napi-wasm-ab-summary.json`). Compared against same-machine Java ELK `0.12.2` (`115.283 ms` mean) and `elkjs 0.12.2` (`1,452.949 ms` mean):

| Engine | `0.12.2` (`main`) mean (ms) | `0.12.3` Final mean (ms) | Change / Speedup vs `0.12.2` | Improved / >+5% | vs Java ELK `0.12.2` | vs `elkjs 0.12.2` |
|---|---:|---:|---:|---:|---:|---:|
| `rust_native` (`mimalloc-alloc`) | 27.468 | **7.184** | **-73.85%** (`3.82x`) | **26 / 26** / **0** | **16.05x** (26/26 faster) | — |
| `rust_api` (`mimalloc-alloc`, streaming JSON) | 28.873 | **7.673** | **-73.42%** (`3.76x`) | **26 / 26** / **0** | **15.02x** (26/26 faster) | **189.36x** |
| **NAPI** (`darwin-arm64`, `mimalloc`, `fat LTO`) | 30.138 | **7.877** | **-73.86%** (`3.83x`) | **26 / 26** / **0** | **14.64x** (26/26 faster) | **184.45x** |
| **WASM** (`layout_json`, `simd128` + `WasmSmallBinAlloc` + `fat LTO`) | 43.056 | **10.513** | **-75.58%** (`4.10x`) | **26 / 26** / **0** | **10.97x** (26/26 faster) | **138.20x** |
| **WASM bytes** (`load-wasm.js` / `layout_json_bytes`) | 43.056 | **10.344** | **-75.98%** (`4.16x`) | **26 / 26** / **0** | **11.15x** (26/26 faster) | **140.47x** |

- Mean `WASM / NAPI` ratio dropped from `1.38x` (with `1.6x–2.4x` on small/medium/tree/radial/routing) to **`1.33x`** across all 26 scenarios (near the V8 TurboFan vs native AArch64 compute floor); mean `rust_api - rust_native` JSON overhead shrank from `0.749 ms` to **`0.489 ms`** (-34.7%).
- End-to-end `ELK.layout(graph)` JS object API 3-round medians (including `JSON.stringify` + `JSON.parse`):
  - `layered_medium`: NAPI **`1.618 ms`**, WASM **`2.124 ms`**; `layered_large`: NAPI **`7.840 ms`**, WASM **`11.001 ms`**; `layered_xlarge`: NAPI **`87.738 ms`**, WASM **`116.102 ms`**; `force_xlarge`: NAPI **`34.187 ms`**, WASM **`45.310 ms`**; `stress_xlarge`: NAPI **`48.406 ms`**, WASM **`61.823 ms`**; `radial_xlarge`: NAPI **`4.581 ms`**, WASM **`7.617 ms`**; `mrtree_xlarge`: NAPI **`5.650 ms`**, WASM **`8.229 ms`**; `rectpacking_xlarge`: NAPI **`3.262 ms`**, WASM **`5.341 ms`**.

Full 26-scenario comparison (all timings in ms; 3-round alternating medians):

| Scenario | `rust_native` 0.12.2 -> 0.12.3 | `rust_api` 0.12.2 -> 0.12.3 | NAPI 0.12.2 -> 0.12.3 | WASM 0.12.2 -> 0.12.3 | WASM bytes | Java 0.12.2 | NAPI / WASM vs Java |
|---|---:|---:|---:|---:|---:|---:|---:|
| `layered_xlarge` | 282.901 -> 76.826 (**-72.84%**) | 294.190 -> 81.151 (**-72.42%**) | 307.222 -> 84.186 (**-72.6%**) | 402.828 -> 109.542 (**-72.8%**) | 106.787 | 457.768 | **5.44x / 4.18x** |
| `layered_large` | 14.977 -> 6.894 (**-53.97%**) | 16.605 -> 7.057 (**-57.50%**) | 19.626 -> 7.366 (**-62.5%**) | 27.506 -> 10.948 (**-60.2%**) | 9.429 | 36.714 | **4.98x / 3.35x** |
| `layered_medium` | 2.919 -> 1.368 (**-53.14%**) | 3.334 -> 1.426 (**-57.22%**) | 3.827 -> 1.438 (**-62.4%**) | 5.641 -> 2.205 (**-60.9%**) | 2.053 | 11.404 | **7.93x / 5.17x** |
| `layered_small` | 0.355 -> 0.225 (**-36.56%**) | 0.416 -> 0.256 (**-38.39%**) | 0.565 -> 0.257 (**-54.6%**) | 0.752 -> 0.342 (**-54.5%**) | 0.341 | 3.407 | **13.28x / 9.96x** |
| `crossmin_layer_sweep` | 2.988 -> 1.340 (**-55.17%**) | 3.585 -> 1.514 (**-57.76%**) | 4.017 -> 1.496 (**-62.8%**) | 6.195 -> 2.340 (**-62.2%**) | 2.239 | 3.563 | **2.38x / 1.52x** |
| `crossmin_none` | 1.545 -> 0.909 (**-41.20%**) | 2.000 -> 1.094 (**-45.28%**) | 2.660 -> 1.127 (**-57.6%**) | 3.566 -> 1.425 (**-60.0%**) | 1.492 | 1.566 | **1.39x / 1.10x** |
| `routing_orthogonal` | 3.063 -> 1.344 (**-56.12%**) | 3.309 -> 1.627 (**-50.82%**) | 3.809 -> 1.444 (**-62.1%**) | 5.617 -> 1.998 (**-64.4%**) | 2.043 | 3.549 | **2.46x / 1.78x** |
| `routing_polyline` | 2.878 -> 1.229 (**-57.29%**) | 3.016 -> 1.393 (**-53.80%**) | 3.554 -> 1.381 (**-61.1%**) | 5.397 -> 1.920 (**-64.4%**) | 1.781 | 3.450 | **2.50x / 1.80x** |
| `routing_splines` | 3.549 -> 1.973 (**-44.40%**) | 3.827 -> 2.214 (**-42.15%**) | 4.637 -> 2.125 (**-54.2%**) | 5.940 -> 2.408 (**-59.5%**) | 2.445 | 5.232 | **2.46x / 2.17x** |
| `force_xlarge` | 150.137 -> 30.742 (**-79.52%**) | 152.352 -> 32.012 (**-78.99%**) | 153.400 -> 32.630 (**-78.7%**) | 237.994 -> 44.529 (**-81.3%**) | 43.587 | 1059.444 | **32.47x / 23.79x** |
| `force_large` | 13.907 -> 3.253 (**-76.61%**) | 14.896 -> 3.742 (**-74.88%**) | 15.689 -> 3.733 (**-76.2%**) | 23.139 -> 5.105 (**-77.9%**) | 5.290 | 85.192 | **22.82x / 16.69x** |
| `force_medium` | 3.075 -> 0.745 (**-75.77%**) | 3.382 -> 0.842 (**-75.11%**) | 3.546 -> 0.839 (**-76.3%**) | 5.385 -> 1.157 (**-78.5%**) | 1.143 | 22.201 | **26.47x / 19.20x** |
| `stress_xlarge` | 181.838 -> 45.622 (**-74.91%**) | 184.886 -> 46.088 (**-75.07%**) | 188.451 -> 46.716 (**-75.2%**) | 280.628 -> 60.722 (**-78.4%**) | 60.717 | 1122.136 | **24.02x / 18.48x** |
| `stress_large` | 15.656 -> 4.505 (**-71.23%**) | 17.006 -> 4.895 (**-71.22%**) | 18.308 -> 5.062 (**-72.3%**) | 26.673 -> 6.524 (**-75.5%**) | 7.398 | 86.452 | **17.08x / 13.25x** |
| `stress_medium` | 3.694 -> 1.082 (**-70.72%**) | 4.025 -> 1.170 (**-70.94%**) | 4.125 -> 1.186 (**-71.2%**) | 6.497 -> 1.594 (**-75.5%**) | 1.617 | 22.449 | **18.92x / 14.08x** |
| `radial_xlarge` | 13.401 -> 1.148 (**-91.43%**) | 18.019 -> 2.540 (**-85.90%**) | 19.110 -> 2.640 (**-86.2%**) | 32.409 -> 4.098 (**-87.4%**) | 4.020 | 17.412 | **6.59x / 4.25x** |
| `radial_large` | 3.081 -> 0.221 (**-92.82%**) | 3.934 -> 0.483 (**-87.72%**) | 4.130 -> 0.496 (**-88.0%**) | 6.575 -> 0.724 (**-89.0%**) | 0.707 | 1.666 | **3.36x / 2.30x** |
| `radial_medium` | 1.410 -> 0.059 (**-95.78%**) | 1.624 -> 0.124 (**-92.36%**) | 1.743 -> 0.135 (**-92.3%**) | 1.767 -> 0.200 (**-88.7%**) | 0.188 | 0.569 | **4.22x / 2.84x** |
| `mrtree_xlarge` | 4.265 -> 2.678 (**-37.22%**) | 8.789 -> 3.858 (**-56.10%**) | 11.252 -> 4.364 (**-61.2%**) | 13.765 -> 5.772 (**-58.1%**) | 5.784 | 31.806 | **7.29x / 5.51x** |
| `mrtree_large` | 0.779 -> 0.523 (**-32.83%**) | 1.583 -> 0.743 (**-53.06%**) | 1.905 -> 0.795 (**-58.2%**) | 2.972 -> 1.155 (**-61.1%**) | 1.271 | 5.662 | **7.12x / 4.90x** |
| `mrtree_medium` | 0.191 -> 0.130 (**-32.29%**) | 0.393 -> 0.191 (**-51.38%**) | 0.488 -> 0.200 (**-59.0%**) | 0.759 -> 0.271 (**-64.3%**) | 0.274 | 1.890 | **9.45x / 6.98x** |
| `rectpacking_xlarge` | 4.503 -> 2.245 (**-50.14%**) | 5.783 -> 3.045 (**-47.34%**) | 7.026 -> 3.139 (**-55.3%**) | 10.639 -> 5.507 (**-48.2%**) | 5.458 | 7.987 | **2.54x / 1.45x** |
| `rectpacking_large` | 0.655 -> 0.279 (**-57.37%**) | 0.956 -> 0.413 (**-56.86%**) | 1.067 -> 0.429 (**-59.8%**) | 1.718 -> 0.627 (**-63.5%**) | 0.612 | 1.805 | **4.21x / 2.88x** |
| `rectpacking_medium` | 0.153 -> 0.065 (**-57.55%**) | 0.236 -> 0.099 (**-58.00%**) | 0.276 -> 0.112 (**-59.5%**) | 0.463 -> 0.156 (**-66.2%**) | 0.183 | 0.608 | **5.43x / 3.89x** |
| `hierarchy_flat` | 1.456 -> 0.853 (**-41.40%**) | 1.682 -> 0.939 (**-44.20%**) | 1.992 -> 0.945 (**-52.6%**) | 2.866 -> 1.166 (**-59.3%**) | 1.126 | 2.035 | **2.15x / 1.74x** |
| `hierarchy_nested` | 0.794 -> 0.532 (**-32.96%**) | 0.877 -> 0.584 (**-33.44%**) | 1.150 -> 0.563 (**-51.1%**) | 1.762 -> 0.913 (**-48.2%**) | 0.954 | 1.397 | **2.48x / 1.53x** |
| **26-scenario mean** | **27.468 -> 7.184 (-73.85%)** | **28.873 -> 7.673 (-73.42%)** | **30.138 -> 7.877 (-73.9%)** | **43.056 -> 10.513 (-75.6%)** | **10.344** | **115.283** | **14.64x / 10.97x** |

### Parity Gates

- **Recursive 60 ms runtime budget** ([`upgrade_0_12_2/gates/runtime-budget.md`](upgrade_0_12_2/gates/runtime-budget.md)): **8/8 scenarios passed (`status: ok`, 0 violations)**; `box_sparse` `0.13 ms`, `fixed_dense` `0.41 ms`, slowest average `4.51 ms` (`random` with validation, budget `60 ms`).
- **M3 Pro baseline comparison** ([`upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt`](upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt)): recorded for completeness only; `tests/baselines/*.csv` were captured on an idle Apple M3 Pro and are not directly comparable to this Apple M1 host (unchanged baselines are preserved). Same-machine A/B above is the authoritative performance verdict.

## Planned Architecture Roadmap (`0.13.0`)

`0.12.3` completes the 100% API-compatible optimization tier. The next major optimization wave — replacing `Arc<Mutex<LNode/LPort/LEdge>>` and `Rc<RefCell<ElkNode/ElkEdge>>` internals with a **Zero-Copy Arena** (`LGraph` / `ElkGraph` indexed handles) — is planned for **`0.13.0`** where breaking low-level Rust crate API changes are permitted.
