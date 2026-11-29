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
| WASM / NAPI | `wasm-pack 0.15.1` (`web` ESM + `nodejs` CJS, `RUSTFLAGS="-C target-feature=+simd128"`, `wasm-opt -O3 --enable-simd`), NAPI `darwin-arm64` (`mimalloc` `local_dynamic_tls` on Unix non-musl) |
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

- Exported `module.exports.default = FakeWorker` in `plugins/org.eclipse.elk.js/js/elk-worker.js` (matching `elkjs` PR `#378`).
- Updated `devDependencies.elkjs` to `"0.12.2"` (which also restores DisCo via `elkjs` PR `#379`, reducing `ELKJS_DRIFT` in JS parity from 20 to 3).
- Added six regression tests in `plugins/org.eclipse.elk.js/test/testElk0122.test.js`.

## Performance Optimizations (100% API-Compatible & Parity-Preserving)

Nine hot-path areas were optimized across four passes (initial port pass + Phase 1, Phase 2, and Phase 3 profile-driven optimizations) with zero public API breaking changes and exact intermediate-step and final-output parity:

1. **Global Property Default Lookup, Core `ElkGraph`, and Lazy Layout Arena** (`org.eclipse.elk.graph/`, `org.eclipse.elk.core/`):
   - Cached `clone_verified: AtomicBool` on `Property<T>` (`Property::get_default()` / `is_cloneable()`), empty-map guard on `MapPropertyHolder::get_property()`, and `FxHashMap` registries in `ElkReflect`.
   - Eliminated O(N^2)/O(E^2) duplicate linear scans in `NodeChildList`, `NodeEdgeList`, `NodePortList`, `LabelList`, `EdgeSectionList`, and `ConnectableEdgeList` `add_internal` paths by relying on their enforced 1-to-1 containment/endpoint deduplication invariants.
   - Changed `LayoutArenaGuard` / `LAYOUT_ARENA` in `layout_arena_context.rs` to lazily materialize `Box<ElkGraphArenaSync>` only on the first `with_layout_arena` call, and read directly via `RefCell` in `RecursiveGraphLayoutEngine` (`read_node_prop` / `arena_children`), avoiding full-graph `MapPropertyHolder` cloning on every layout invocation.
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
   - Eliminated the second `ElkGraphArenaSync::from_root` build during `transfer_layout`, added `IdMap` split string/int maps (zero-alloc `Value::String` lookups), combined per-node/port/edge/section `RefCell` borrows, replaced eager per-element coordinate/global maps with sparse coordinate maps and lazy memoized `resolve_global_xy`, added `"{}"` fast path in `GlobalOptions::parse`, and switched all internal maps/sets to `FxHashMap`/`FxHashSet` + inline `JsonPath`.
8. **Release Build, NAPI, and WASM Optimization**:
   - Enabled workspace `[profile.release] lto = "thin"` for cross-crate inlining and smaller `.node`/`.wasm` binaries (`5.3 MB -> 5.2 MB`).
   - Added `mimalloc` (`local_dynamic_tls`) to `org-eclipse-elk-napi` on Unix non-musl targets (`#[cfg(all(unix, not(target_env = "musl")))]`, safe for `dlopen`'d Node.js addons and avoiding Windows FLS worker teardown and musl cross-compile risks).
   - Enabled `RUSTFLAGS="-C target-feature=+simd128"` and `wasm-opt -O3 --enable-simd` for both browser ESM (`dist/wasm/`) and Node CJS (`dist/wasm-node/`) WASM bundles (in both `build.sh` and `.github/workflows/release.yml`), documented in `plugins/org.eclipse.elk.js/README.md` (Chrome 91+, Firefox 89+, Safari 16.4+, Node 18+).

## Correctness Verification (All Post-Phase 3)

| Gate | Result |
|---|---|
| `cargo build --workspace` | 0 errors, 0 warnings |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 warnings |
| `cargo build --workspace --release` | 0 errors, 0 warnings |
| `cargo check -p org-eclipse-elk-wasm --target wasm32-unknown-unknown` (plain & `+simd128`) | 0 warnings on both |
| `cargo test --workspace` | **1,160 passed, 0 failed, 2 ignored** (includes `test_overlap_removal_uses_nonzero_default_step`, `test_overlap_removal_unequal_node_sizes_no_overshoot`, `memory_lifecycle` 14/14, `memory_allocations` 1/1, doc-test 1/1) |
| Static metadata & phase wiring parity (strict, against ELK `v0.12.2` Tycho `src-gen`) | **12/12 `status: ok`** (441 option pairs across 21 algorithms; +2 from `RANDOM_SEED` on `sporeCompaction` and `sporeOverlap`; layered phase wiring re-verified `ok`) |
| Full Model Parity (`MODEL_PARITY_STRICT=true`, ELK `v0.12.2` Java export + 3 reference patches) | **`total=1998, compared=1989, matches=1989, drift=0, skipped=9, errors=0, total_diffs=0`** |
| Strict Full Phase-Step Trace (ELK `v0.12.2` + 3 reference patches, `verify_phase_corpus.py`) | **`expected_inputs=1998, successful_layouts=1997, expected_errors=1, verified_steps=196407, failed_models=0, status=pass`** |
| Vitest (`plugins/org.eclipse.elk.js`, Node 24) | **55 passed, 0 failed** (15 test files, including WASM fallback direct/fakeWorker/`worker_threads`) |
| Node `v18.15.0` `simd128` WASM compatibility check | **Passed** (direct, fakeWorker, and `worker_threads` produce identical outputs for Layered, Force, and Stress) |
| 3-way JS Parity — NAPI (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Web WASM `simd128` (`--require-java`, `elkjs 0.12.2` + Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| `publish_crates.py --dry-run --allow-dirty` | **18/18 crates passed** |
| `publish_npm.sh --dry-run --expect-version 0.12.3` | **7/7 packages passed** (`@openedges/elk-layout@0.12.3`: both `dist/wasm/` and `dist/wasm-node/` included, 5.2 MiB `.wasm`) |
| Recursive 60 ms runtime budget (`check_recursive_parity_runtime_budget.sh`) | **8/8 scenarios passed** (`status: ok`, `violations: 0`, `box_sparse` `0.13 ms`, `fixed_dense` `0.41 ms`, max `4.51 ms`) |

## Performance Verification

Measurement machine: **Mac mini (`Macmini9,1`), Apple M1 (8 cores: 4 Performance + 4 Efficiency), 8 GB RAM, macOS 27.2 (`26B123`), Rust 1.97.1, Node 24**.
Do not compare these Apple M1 timings directly against historical Apple M3 Pro baselines in `tests/baselines/` or `tests/release_0_12_2.md`.

### Same-Machine Alternating A/B (`main` 0.12.2 vs `port/0.12.2` 0.12.3 Phase 3)

Both binaries were built with identical `--release` flags and `mimalloc-alloc`:
- `stable`: clean `main` (`be2f0770`, `0.12.2`), SHA-256 `34c04f123a4604c06124b7d4f1d1e291105c7e404513769834486b546250a51e`
- `current`: `port/0.12.2` (`0.12.3` Phase 3 optimized, thin LTO), SHA-256 `fa4be4c3203b8b71265a292845014ff070b8e5a08c58495e23fca504dbd76d63`

Method: 26 synthetic scenarios, 10 iterations, 3 warmups, 3 rounds with alternating order (`stable,current` -> `current,stable` -> `stable,current`), median of per-round means per scenario, arithmetic mean across scenarios. Host load average during run: `3.75` (start) to `3.73` (end). Raw CSVs, binary hashes, and summary JSON live under [`upgrade_0_12_2/perf/`](upgrade_0_12_2/perf/performance-summary.json).

| API | `main` 0.12.2 mean (ms) | `0.12.3` Phase 3 mean (ms) | Aggregate Change | Scenarios Improved | Scenarios > +5% |
|---|---:|---:|---:|---:|---:|
| Native graph API (`rust_native`) | 26.7509 | 6.8127 | **-74.53%** (`3.93x`) | **26 / 26** | **0** |
| JSON API (`rust_api`) | 27.3628 | 7.5620 | **-72.36%** (`3.62x`) | **26 / 26** | **0** |

### Same-Machine NAPI & WASM (`simd128`) 3-Round Medians

Method: `node plugins/org.eclipse.elk.js/bench/bench.mjs --mode synthetic --engines napi,wasm --iterations 10 --warmup 3`, 3 rounds on the same Apple M1 host, per-scenario median recorded in [`napi-wasm-0123.csv`](upgrade_0_12_2/perf/napi-wasm-0123.csv), compared against same-machine Java ELK `0.12.2` (`115.283 ms` mean) and `elkjs 0.12.2` (`1,452.949 ms` mean):

| Engine | 26-Scenario Mean (ms) | vs `main` 0.12.2 | vs Java ELK `0.12.2` (`115.283 ms`) | vs `elkjs 0.12.2` (`1,452.949 ms`) |
|---|---:|---:|---:|---:|
| `rust_native` (`mimalloc-alloc`) | **6.813** | **3.93x** (`-74.53%`) | **16.92x** | — |
| `rust_api` (`mimalloc-alloc`) | **7.562** | **3.62x** (`-72.36%`) | **15.24x** | **192.14x** |
| **NAPI** (`darwin-arm64`, `mimalloc`) | **7.619** | **-32.5%** vs Phase 2 NAPI | **15.13x** | **190.7x** |
| **WASM** (`web`, `simd128` + `wasm-opt -O3`) | **11.005** | **-22.0%** vs Phase 2 WASM | **10.48x** | **132.0x** |

Full 26-scenario comparison (all timings in ms; medians across 3 rounds):

| Scenario | `rust_native` 0.12.2 -> 0.12.3 (delta) | `rust_api` 0.12.2 -> 0.12.3 (delta) | NAPI `0.12.3` | WASM `0.12.3` | Java `0.12.2` | `native` / NAPI / WASM vs Java |
|---|---:|---:|---:|---:|---:|---:|
| `layered_xlarge` | 282.614 -> 72.933 (**-74.19%**) | 271.188 -> 79.508 (**-70.68%**) | 80.414 | 107.968 | 457.768 | **6.28x / 5.69x / 4.24x** |
| `layered_large` | 14.091 -> 6.096 (**-56.73%**) | 16.067 -> 7.052 (**-56.11%**) | 7.103 | 14.845 | 36.714 | **6.02x / 5.17x / 2.47x** |
| `layered_medium` | 2.790 -> 1.275 (**-54.28%**) | 3.188 -> 1.466 (**-54.01%**) | 1.465 | 5.760 | 11.404 | **8.94x / 7.78x / 1.98x** |
| `layered_small` | 0.371 -> 0.229 (**-38.20%**) | 0.417 -> 0.261 (**-37.40%**) | 0.264 | 1.254 | 3.407 | **14.87x / 12.89x / 2.72x** |
| `crossmin_layer_sweep` | 2.781 -> 1.274 (**-54.20%**) | 3.237 -> 1.482 (**-54.23%**) | 1.507 | 2.414 | 3.563 | **2.80x / 2.37x / 1.48x** |
| `crossmin_none` | 1.450 -> 0.854 (**-41.09%**) | 1.917 -> 1.070 (**-44.17%**) | 1.085 | 1.863 | 1.566 | **1.83x / 1.44x / 0.84x** |
| `routing_orthogonal` | 2.785 -> 1.249 (**-55.13%**) | 3.209 -> 1.459 (**-54.54%**) | 1.486 | 2.408 | 3.549 | **2.84x / 2.39x / 1.47x** |
| `routing_polyline` | 2.516 -> 1.187 (**-52.80%**) | 2.905 -> 1.352 (**-53.47%**) | 1.364 | 2.284 | 3.450 | **2.91x / 2.53x / 1.51x** |
| `routing_splines` | 3.263 -> 1.878 (**-42.45%**) | 3.729 -> 2.119 (**-43.18%**) | 2.142 | 3.549 | 5.232 | **2.79x / 2.44x / 1.47x** |
| `force_xlarge` | 142.364 -> 29.558 (**-79.24%**) | 147.140 -> 31.249 (**-78.76%**) | 31.469 | 43.504 | 1059.444 | **35.84x / 33.67x / 24.35x** |
| `force_large` | 13.675 -> 3.135 (**-77.08%**) | 14.047 -> 3.708 (**-73.60%**) | 3.734 | 5.424 | 85.192 | **27.18x / 22.81x / 15.71x** |
| `force_medium` | 3.239 -> 0.728 (**-77.51%**) | 3.224 -> 0.846 (**-73.78%**) | 0.863 | 1.830 | 22.201 | **30.48x / 25.72x / 12.13x** |
| `stress_xlarge` | 176.141 -> 43.228 (**-75.46%**) | 178.509 -> 44.922 (**-74.83%**) | 45.312 | 59.236 | 1122.136 | **25.96x / 24.76x / 18.94x** |
| `stress_large` | 15.010 -> 4.167 (**-72.24%**) | 16.350 -> 5.305 (**-67.56%**) | 4.774 | 6.963 | 86.452 | **20.75x / 18.11x / 12.42x** |
| `stress_medium` | 3.559 -> 1.032 (**-71.00%**) | 3.855 -> 1.172 (**-69.61%**) | 1.159 | 1.919 | 22.449 | **21.75x / 19.36x / 11.70x** |
| `radial_xlarge` | 12.729 -> 1.111 (**-91.28%**) | 17.170 -> 2.884 (**-83.20%**) | 3.023 | 5.145 | 17.412 | **15.68x / 5.76x / 3.38x** |
| `radial_large` | 2.972 -> 0.211 (**-92.89%**) | 3.831 -> 0.566 (**-85.22%**) | 0.575 | 1.080 | 1.666 | **7.89x / 2.90x / 1.54x** |
| `radial_medium` | 1.368 -> 0.057 (**-95.85%**) | 1.599 -> 0.150 (**-90.63%**) | 0.152 | 0.332 | 0.569 | **10.02x / 3.75x / 1.71x** |
| `mrtree_xlarge` | 4.048 -> 2.491 (**-38.46%**) | 8.470 -> 4.213 (**-50.26%**) | 4.303 | 6.954 | 31.806 | **12.77x / 7.39x / 4.57x** |
| `mrtree_large` | 0.741 -> 0.502 (**-32.31%**) | 1.630 -> 0.826 (**-49.34%**) | 0.841 | 1.634 | 5.662 | **11.29x / 6.74x / 3.46x** |
| `mrtree_medium` | 0.202 -> 0.131 (**-35.50%**) | 0.398 -> 0.214 (**-46.17%**) | 0.211 | 0.464 | 1.890 | **14.48x / 8.94x / 4.07x** |
| `rectpacking_xlarge` | 4.000 -> 2.164 (**-45.89%**) | 5.704 -> 2.802 (**-50.88%**) | 2.858 | 5.511 | 7.987 | **3.69x / 2.79x / 1.45x** |
| `rectpacking_large` | 0.591 -> 0.273 (**-53.85%**) | 0.951 -> 0.406 (**-57.37%**) | 0.408 | 0.793 | 1.805 | **6.61x / 4.43x / 2.28x** |
| `rectpacking_medium` | 0.143 -> 0.064 (**-55.50%**) | 0.234 -> 0.097 (**-58.42%**) | 0.099 | 0.254 | 0.608 | **9.54x / 6.16x / 2.40x** |
| `hierarchy_flat` | 1.380 -> 0.807 (**-41.56%**) | 1.613 -> 0.924 (**-42.71%**) | 0.931 | 1.508 | 2.035 | **2.52x / 2.19x / 1.35x** |
| `hierarchy_nested` | 0.701 -> 0.494 (**-29.55%**) | 0.847 -> 0.559 (**-34.02%**) | 0.563 | 1.250 | 1.397 | **2.83x / 2.48x / 1.12x** |
| **26-scenario mean** | **26.751 -> 6.813 (-74.53%)** | **27.363 -> 7.562 (-72.36%)** | **7.619** | **11.005** | **115.283** | **16.92x / 15.13x / 10.48x** |

### Parity Gates

- **Recursive 60 ms runtime budget** ([`upgrade_0_12_2/gates/runtime-budget.md`](upgrade_0_12_2/gates/runtime-budget.md)): **8/8 scenarios passed (`status: ok`, 0 violations)**; `box_sparse` `0.13 ms`, `fixed_dense` `0.41 ms`, slowest average `4.51 ms` (`random` with validation, budget `60 ms`).
- **M3 Pro baseline comparison** ([`upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt`](upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt)): recorded for completeness only; `tests/baselines/*.csv` were captured on an idle Apple M3 Pro and are not directly comparable to this Apple M1 host (unchanged baselines are preserved). Same-machine A/B above is the authoritative performance verdict.

## Planned Architecture Roadmap (`0.13.0`)

`0.12.3` completes the 100% API-compatible optimization tier. The next major optimization wave — replacing `Arc<Mutex<LNode/LPort/LEdge>>` and `Rc<RefCell<ElkNode/ElkEdge>>` internals with a **Zero-Copy Arena** (`LGraph` / `ElkGraph` indexed handles) — is planned for **`0.13.0`** where breaking low-level Rust crate API changes are permitted.
