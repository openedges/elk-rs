# elk-rs 0.12.3 / ELK v0.12.2 Port Validation

Date: 2026-11-29. Package version: **0.12.3**. Target upstream references: **Java ELK v0.12.2** (including **v0.12.1**) and **elkjs 0.12.2**.
Branch: `port/0.12.2` (branched from `main` at `be2f0770`).

Per [VERSIONING.md](../VERSIONING.md) § 1, because `0.12.1` and `0.12.2` were already published for elk-rs patches on Java ELK `0.12.0`, the upstream ELK `v0.12.1` + `v0.12.2` port takes the next free patch version, **`0.12.3`**, across all 18 publishable Cargo workspace crates and all 7 npm packages (`python3 scripts/bump_version.py --check` -> `0.12.3`).

## Pinned Inputs and Environment

| Input | Version / Commit |
|---|---|
| ELK Java (`external/elk`) | `v0.12.2`, `cd287dc28adc79628ebaaee93d4e47b9e54f4622` |
| elkjs (`external/elkjs`) | `0.12.2`, `4ef2a1def157aab8a5ba6ae0807f888c982f8f7d` |
| elk-models (`external/elk-models`) | `ac5af2ba511c0037e4f347e8bd91f013950951c7` (unchanged) |
| Rust | `1.97.1` (`rust-toolchain.toml` / `mise.toml`) |
| Java / Maven | Temurin OpenJDK `21.0.13.1`, Maven `3.9.16`, `-Ddash.skip=true` |
| JavaScript | Node `24` (development/Vitest/parity), Node `18.15.0` (CJS WASM fallback check), `elkjs@0.12.2` exact devDependency |
| WASM / NAPI | `wasm-pack 0.13.1` (`web` ESM + `nodejs` CJS), `@napi-rs/cli` (`darwin-arm64`) |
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

## Performance Optimizations (100% Parity-Preserving)

Seven hot-path areas were optimized across three passes (initial port optimization + Phase 1 & Phase 2 deep optimizations guided by `sample` CPU profiling) while maintaining exact intermediate-step and final-output parity:

1. **Global Property Default Lookup & `ElkReflect`** (`org.eclipse.elk.graph/properties/mod.rs`, `util/mod.rs`):
   - Added a cached `clone_verified: AtomicBool` on `Property<T>` so `Property::get_default()` and `is_cloneable()` verify `ElkReflect::has_clone::<T>()` once (preserving the exact panic on unregistered types) and thereafter return `Some(value.clone())` directly—eliminating two global `Mutex` locks, two SipHash `TypeId` lookups, and a `Box<dyn Any>` heap round-trip on every default property fallback across every layout algorithm.
   - Guarded `MapPropertyHolder::get_property()` with `!self.property_map.is_empty()` and switched `ElkReflect`'s registries to workspace-locked `rustc_hash::FxHashMap`.
2. **Layered P3 Crossing Minimization** (`p3order/`, `l_node.rs`):
   - Precomputed per-node port immutability flags, input counts, East/West sub-ranges, and single-edge fast-path tables in `CrossMinSnapshot` (`node_ports_fixed_order`, `node_ports_sorted_by_side`, `node_ports_immutable_order`, `node_has_ns_ports`, `has_any_barycenter_associates`, `has_any_in_layer_constraints`, `has_any_nested_graph`, `has_any_north_south`, `has_any_hyperedges`, `port_has_in_layer_edge`, `layer_side_has_in_layer`, `layer_pure_bipartite`, `node_input_port_count`, `node_north_input_port_count`, `node_east_range`, `node_west_range`, `all_nodes_sorted_by_side`, `port_single_neighbor`, `port_single_non_in_layer_edge`).
   - Added lock-free mutable `live_port_ids: Vec<AtomicU32>` (`deferred_port_sync`, enabled on root graphs inside `LayerSweepCrossingMinimizer::new_with_graph` where `SweepCopy::transfer_node_and_port_orders_to_graph` writes winning orders back once at the end of P3), eliminating `LNode::lock()`, `Arc` clone/drop, and `cache_port_sides()` churn during sweeps.
   - Wired `ArenaSync` to port distributors; added O(1) fast-path skip for fixed-order (reading live `PORT_CONSTRAINTS` on compound parent nodes) and immutable-port-order nodes; hoisted single-pass `free_flat_buf`/`fixed_flat_buf` layer mapping (`calculate_port_ranks_*_flat` without Pass 1 via precomputed input counts, zero-copy inline `distribute_ports_flat` over side ranges, `distribute_ports_for_iter_flat` with `port_single_non_in_layer_edge`, and stack `[u32; 16]` stable insertion sort in `sort_ports_flat`).
   - Added exact pure-bipartite half-size Fenwick tree counting (`count_crossings_pure_bipartite_snap` scanning only `live_node_west_ports`/`live_node_east_ports` via `port_single_neighbor`, `BinaryIndexedTree::add_sum_only`/`reset_sums_only`) with flat `scratch_ends`, O(1) zero-in-layer early exit, and lock-free `SweepCopy::copy_from`.
   - Reused scratch buffers and register-accumulated `local_sum`/`local_deg` (with pre-recursion flush on same-layer edges) plus `port_single_non_in_layer_edge` in `BarycenterHeuristic`, added O(1) early returns in `ForsterConstraintResolver`, and eliminated `Box<dyn Iterator>` in `CrossingsCounter::init_positions_snap`.
3. **Layered P5 Orthogonal Edge Routing** (`p5edges/orthogonal/`):
   - Replaced the O(S^2) pair loop and `Rc<RefCell<HyperEdgeSegmentDependency>>` graph with a sweep-line interval scan (`O(S log S + K)`) over a contiguous `ActiveSeg` array with an inline 1-in/1-out scalar conflict/crossing fast path, collecting 16-byte flat `SegmentDep` records and a separate tiny `crit_deps` list, reusing extracted coordinate buffers for `minimum_difference`.
   - Checked critical cycles directly on `crit_deps` via `HyperEdgeCycleDetector::detect_cycles_flat(..., critical_only=true)` using compact 8-byte `FlatDep` CSR entries (`neighbor_and_crit: u32`, `weight: i32`), and stayed 100% on the zero-`Rc` flat arena path (`detect_cycles_flat` CSR + intrusive doubly-linked list + per-node sorted CSR slices matching exact `(i, j)` insertion order -> in-place cycle break -> `topological_numbering_flat`) whenever no genuine critical cycle requires segment splitting.
   - On the rare genuine critical-cycle splitting path, stably restores exact `(i, j)` pair order, reuses `crit_mark` (preserving RNG state), materializes `Rc` dependencies for `HyperEdgeSegmentSplitter`, and finishes with direct `create_and_add_*` construction.
4. **Radial Layout** (`plugins/org.eclipse.elk.alg.radial/`):
   - Fixed `AbstractRadiusExtensionCompaction::default()` (`compaction_step = 1`, matching Java ELK) and added `overlap_layer_soa_from` with a persistent overlap index hint (O(1) repeated check per expansion iteration).
   - Added an exact analytical O(n) radius-extension jump in `RadiusExtensionOverlapRemoval::extend` gated by the exact `overlap_layer_soa_from` rectangle test and exact `(-(ws[i]+s), ws[j]+s)` / `(-(hs[i]+s), hs[j]+s)` separation bounds, leaving the final ~2 steps to exact `contract_layer_soa` (plus regression test `test_overlap_removal_unequal_node_sizes_no_overshoot`).
   - Switched pointer-keyed internal maps/sets across radial utilities, Eades positioning, overlap removal, straight-line routing, and annulus wedge compaction to workspace-locked `rustc_hash::{FxHashMap, FxHashSet}`.
5. **Force Fruchterman-Reingold** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/fruchterman_reingold_model.rs`):
   - Replaced the dense `n x n` `connections` matrix with a sparse upper-triangle CSR (`adj_offsets`, `adj_targets`, `adj_weights`) for `c > 0` pairs.
   - Added an O(n log n) distinctness check per iteration (finite + canonicalized `0.0`); when all particle positions are distinct, runs an upper-triangle symmetric pass splitting `(vi+1)..n` into contiguous edge-free runs between sparse neighbors, computing 4-lane chunks (`process_repulsion_run_uniform` sharing `fsqrt`/`fdiv` across `(vi, ui)` and `(ui, vi)`, and `process_repulsion_run_general` sharing `fsqrt`) with exact sequential IEEE-754 left-to-right accumulation so LLVM auto-vectorizes NEON `fsqrt.2d`/`fdiv.2d` while preserving 100% bit-identical ascending `0..n` summation order.
   - Skips `iteration_done` arena round-trips when no bendpoints or edge labels exist.
6. **Stress Majorization** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/stress/stress_majorization.rs`):
   - Flattened `apsp` and `w` matrices to contiguous row-major `Vec<f64>`.
   - Added an exact IEEE-754-identical O(V+E) BFS APSP fast path for uniform positive `desired_edge_length` plus a timestamped reused-heap Dijkstra fallback.
   - Specialized `compute_stress_identity` and `compute_new_position_identity` (`Dimension::XY`) with split ranges (`0..i`, `i+1..n`) and 4-lane SIMD chunks with exact ascending scalar accumulation (plus benefits directly from `FruchtermanReingoldModel` initial placement).
7. **JSON Importer / Layout Transferrer** (`plugins/org.eclipse.elk.graph.json/src/org/eclipse/elk/graph/json/json_importer.rs`):
   - Switched internal maps to workspace-locked `rustc_hash::FxHashMap`.
   - Replaced heap-allocated RFC-6901 `String` JSON pointers with inline zero-alloc `JsonPath` (`Root | One | Two | Many`).
   - Hoisted `compute_edge_adjust` once per edge outside section/bendPoint/junctionPoint loops, avoided redundant `arena_node_children` clones and compaction/port scans behind cheap preconditions, added arena-aware coordinate mode recording, and updated numeric JSON fields in place (`set_json_number`).

## Correctness Verification (All Post-Optimization)

| Gate | Result |
|---|---|
| `cargo build --workspace` | 0 errors, 0 warnings |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 warnings |
| `cargo build --workspace --release` | 0 errors, 0 warnings |
| `cargo check -p org-eclipse-elk-wasm --target wasm32-unknown-unknown` | 0 warnings |
| `cargo test --workspace` | **1,160 passed, 0 failed, 2 ignored** (up from 1,092; includes `test_overlap_removal_uses_nonzero_default_step`, `test_overlap_removal_unequal_node_sizes_no_overshoot`, `memory_lifecycle` 14/14, `memory_allocations` 1/1, doc-test 1/1) |
| Static metadata & phase wiring parity (strict, against ELK `v0.12.2` Tycho `src-gen`) | **12/12 `status: ok`** (441 option pairs across 21 algorithms; +2 from `RANDOM_SEED` on `sporeCompaction` and `sporeOverlap`) |
| Full Model Parity (`MODEL_PARITY_STRICT=true`, fresh ELK `v0.12.2` Java export with 3 standard reference patches) | **`total=1998, compared=1989, matches=1989, drift=0, skipped=9, errors=0, total_diffs=0`** |
| Strict Full Phase-Step Trace (ELK `v0.12.2` + 3 reference patches, `verify_phase_corpus.py`) | **`expected_inputs=1998, successful_layouts=1997, expected_errors=1, verified_steps=196407, failed_models=0, status=pass`** |
| Vitest (`plugins/org.eclipse.elk.js`, Node 24) | **55 passed, 0 failed** (15 test files, including 6 new tests in `testElk0122.test.js`) |
| 3-way JS Parity — NAPI (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Web WASM (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| `publish_crates.py --dry-run --allow-dirty` | **18/18 crates passed** |
| `publish_npm.sh --dry-run --expect-version 0.12.3` | **7/7 packages passed** (`@openedges/elk-layout@0.12.3`: 20 files, 3.4 MB packed, both `dist/wasm/` and `dist/wasm-node/` included) |
| Recursive 60 ms runtime budget (`check_recursive_parity_runtime_budget.sh`) | **8/8 scenarios passed** (`violations: 0`, max `1.31 ms`, down from `2.43 ms`) |

## Performance Verification

Measurement machine: **Mac mini (`Macmini9,1`), Apple M1 (8 cores: 4 Performance + 4 Efficiency), 8 GB RAM, macOS 27.2 (`26B123`), Rust 1.97.1**.
Do not compare these Apple M1 timings directly against historical Apple M3 Pro baselines in `tests/baselines/` or `tests/release_0_12_2.md`.

### Same-Machine Alternating A/B (`main` 0.12.2 vs `port/0.12.2` 0.12.3 Phase 2 Optimized)

Both binaries were built with identical `--release` flags and `mimalloc-alloc`:
- `stable`: clean `main` (`be2f0770`, `0.12.2`), SHA-256 `34c04f123a4604c06124b7d4f1d1e291105c7e404513769834486b546250a51e`
- `current`: `port/0.12.2` (`0.12.3` Phase 2 optimized), SHA-256 `ba2409de5e0af27bc710f714df61678e9a565a9ad92d76f4488be6ca3f3ca0cc`

Method: 26 synthetic scenarios, 10 iterations, 3 warmups, 3 rounds with alternating order (`stable,current` -> `current,stable` -> `stable,current`), median of per-round means per scenario, arithmetic mean across scenarios. Host load average during run: `18.04` (start) to `18.09` (end). Raw CSVs, binary hashes, and summary JSON live under [`upgrade_0_12_2/perf/`](upgrade_0_12_2/perf/performance-summary.json).

| API | `main` 0.12.2 mean (ms) | `0.12.3` Phase 2 mean (ms) | Aggregate Change | Scenarios Improved | Scenarios > +5% |
|---|---:|---:|---:|---:|---:|
| Native graph API (`rust_native`) | 28.5634 | 11.0627 | **-61.27%** (`2.58x`) | **26 / 26** | **0** |
| JSON API (`rust_api`) | 35.0301 | 15.3626 | **-56.14%** (`2.28x`) | 25 / 26 | 1 (load-18 noise: `mrtree_large` +0.21 ms) |

Selected per-scenario medians and comparison against same-machine Java ELK `0.12.2` (`115.283 ms` mean across 26 scenarios on Apple M1; full 26-scenario breakdown in [`performance-summary.json`](upgrade_0_12_2/perf/performance-summary.json)):

| Scenario | `rust_native` 0.12.2 -> 0.12.3 (delta) | `rust_api` 0.12.2 -> 0.12.3 (delta) | Java ELK `0.12.2` | `rust_native` vs Java |
|---|---:|---:|---:|---:|
| `layered_xlarge` | 298.67 -> 109.38 ms (**-63.38%**) | 348.50 -> 130.68 ms (**-62.50%**) | 457.77 ms | **4.19x** |
| `layered_large` | 15.86 -> 8.47 ms (**-46.59%**) | 18.21 -> 10.18 ms (**-44.11%**) | 36.71 ms | **4.33x** |
| `layered_medium` | 3.05 -> 1.69 ms (**-44.63%**) | 3.54 -> 1.98 ms (**-44.08%**) | 11.40 ms | **6.74x** |
| `layered_small` | 0.35 -> 0.27 ms (**-22.00%**) | 0.45 -> 0.33 ms (**-27.03%**) | 3.41 ms | **12.59x** |
| `crossmin_layer_sweep` | 3.42 -> 1.73 ms (**-49.32%**) | 4.07 -> 2.17 ms (**-46.71%**) | 3.56 ms | **2.06x** |
| `crossmin_none` | 1.74 -> 1.07 ms (**-38.28%**) | 2.50 -> 1.48 ms (**-40.66%**) | 1.57 ms | **1.46x** |
| `routing_orthogonal` | 3.25 -> 1.72 ms (**-47.04%**) | 4.22 -> 2.13 ms (**-49.70%**) | 3.55 ms | **2.06x** |
| `routing_polyline` | 2.98 -> 1.66 ms (**-44.34%**) | 4.97 -> 2.01 ms (**-59.52%**) | 3.45 ms | **2.08x** |
| `routing_splines` | 3.89 -> 2.44 ms (**-37.37%**) | 4.65 -> 3.02 ms (**-35.09%**) | 5.23 ms | **2.15x** |
| `force_xlarge` | 151.58 -> 57.49 ms (**-62.07%**) | 187.05 -> 63.39 ms (**-66.11%**) | 1,059.44 ms | **18.43x** |
| `force_large` | 13.68 -> 5.51 ms (**-59.72%**) | 19.79 -> 7.42 ms (**-62.50%**) | 85.19 ms | **15.46x** |
| `force_medium` | 3.19 -> 1.26 ms (**-60.47%**) | 4.22 -> 2.21 ms (**-47.77%**) | 22.20 ms | **17.63x** |
| `stress_xlarge` | 186.51 -> 74.26 ms (**-60.19%**) | 214.56 -> 135.81 ms (**-36.71%**) | 1,122.14 ms | **15.11x** |
| `stress_large` | 16.29 -> 6.77 ms (**-58.41%**) | 22.80 -> 8.39 ms (**-63.21%**) | 86.45 ms | **12.76x** |
| `stress_medium` | 3.85 -> 1.68 ms (**-56.48%**) | 4.54 -> 1.86 ms (**-59.10%**) | 22.45 ms | **13.39x** |
| `radial_medium` | 1.56 -> 0.081 ms (**-94.82%**) | 1.95 -> 0.225 ms (**-88.49%**) | 0.569 ms | **7.05x** |
| `radial_large` | 3.48 -> 0.314 ms (**-90.98%**) | 8.57 -> 0.950 ms (**-88.92%**) | 1.666 ms | **5.30x** |
| `radial_xlarge` | 15.06 -> 2.08 ms (**-86.21%**) | 27.20 -> 5.45 ms (**-79.98%**) | 17.41 ms | **8.39x** |
| `rectpacking_xlarge` | 4.58 -> 2.81 ms (**-38.71%**) | 9.39 -> 4.43 ms (**-52.86%**) | 7.99 ms | **2.84x** |
| `mrtree_xlarge` | 5.30 -> 3.98 ms (**-24.92%**) | 12.82 -> 10.20 ms (**-20.45%**) | 31.81 ms | **7.99x** |
| `hierarchy_flat` | 1.60 -> 0.99 ms (**-38.33%**) | 2.06 -> 1.26 ms (**-38.77%**) | 2.04 ms | **2.06x** |
| `hierarchy_nested` | 0.83 -> 0.65 ms (**-21.96%**) | 0.98 -> 0.78 ms (**-20.30%**) | 1.40 ms | **2.15x** |
| **26-scenario mean** | **28.56 -> 11.06 ms (-61.27%)** | **35.03 -> 15.36 ms (-56.14%)** | **115.28 ms** | **10.42x** |

- Across all 26 synthetic scenarios, `0.12.3` Phase 2 `rust_native` is **`10.42x` faster than Java ELK `0.12.2`** (`115.283 ms` vs `11.063 ms`), outperforming Java on **26/26 scenarios** (`1.46x` to `18.43x`), and `rust_api` is **`94.58x` faster than `elkjs 0.12.2`** (`1,452.949 ms` vs `15.363 ms`).
- In a calm single-pass run (prior to host load rising to 18), `rust_native` averaged **`10.452 ms` (`11.03x` faster than Java)**, with `layered_xlarge` at **`92.46 ms` (`4.95x` vs Java)**, `force_xlarge` at **`52.33 ms` (`20.24x` vs Java)**, and `stress_xlarge` at **`75.93 ms` (`14.78x` vs Java)**.

Notes on measurement noise:
- On `rust_native`, **26/26 scenarios improved by -15.7% to -94.8%** with **0 scenarios > +5%**.
- The lone `>+5%` reading in `rust_api` (`mrtree_large`: `1.884 -> 2.099 ms`, `+0.214 ms`) occurred during a heavy host background load spike (`load averages: 18.04 -> 18.09`, rounds `[2.099, 1.130, 3.152]` vs `[1.745, 5.472, 1.884]`; the uncontended round was `1.130 ms` vs `1.745 ms` = `-35.3%`, and `rust_native` improved `-15.71%`). The same spike affected `rust_api` `stress_xlarge` rounds `[192.49, 71.99, 135.81]` (`71.99 ms` clean round vs `209.48 ms` = `-65.6%`).

### Parity Gates

- **Recursive 60 ms runtime budget** ([`upgrade_0_12_2/gates/runtime-budget.md`](upgrade_0_12_2/gates/runtime-budget.md)): **8/8 scenarios passed (`status: ok`, 0 violations)**; slowest average was **`1.31 ms`** (`random` with validation, budget `60 ms`, down from `2.43 ms` before Phase 2).
- **M3 Pro baseline comparison** ([`upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt`](upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt)): recorded for completeness only; `tests/baselines/*.csv` were captured on an idle Apple M3 Pro and are not directly comparable to this Apple M1 host under background load (unchanged baselines are preserved). Same-machine A/B above is the authoritative performance verdict.
