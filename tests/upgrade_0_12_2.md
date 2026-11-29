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

Six hot-path areas were optimized across two passes (initial port optimization + Phase 1 deep optimization guided by `sample` CPU profiling) while maintaining exact intermediate-step and final-output parity:

1. **Layered P3 Crossing Minimization** (`p3order/`, `l_node.rs`):
   - Precomputed per-node port immutability flags and graph-wide fast-path metadata in `CrossMinSnapshot` (`node_ports_fixed_order`, `node_ports_sorted_by_side`, `node_ports_immutable_order`, `node_has_ns_ports`, `has_any_barycenter_associates`, `has_any_in_layer_constraints`, `has_any_nested_graph`, `has_any_north_south`, `has_any_hyperedges`, `port_has_in_layer_edge`, `layer_side_has_in_layer`, `layer_pure_bipartite`).
   - Added lock-free mutable `live_port_ids: Vec<AtomicU32>` (`deferred_port_sync`, enabled on root graphs inside `LayerSweepCrossingMinimizer::new_with_graph` where `SweepCopy::transfer_node_and_port_orders_to_graph` writes winning orders back once at the end of P3), eliminating `LNode::lock()`, `Arc` clone/drop, and `cache_port_sides()` churn during sweeps.
   - Wired `ArenaSync` to port distributors; added O(1) fast-path skip for fixed-order (reading live `PORT_CONSTRAINTS` on compound parent nodes) and immutable-port-order nodes; hoisted single-pass `free_flat_buf`/`fixed_flat_buf` layer mapping (`calculate_port_ranks_*_flat`, `distribute_ports_flat`, `distribute_ports_for_iter_flat`, `sort_ports_flat`) with degree-1 fast-path and north/south skip.
   - Added exact pure-bipartite half-size Fenwick tree counting (`count_crossings_pure_bipartite_snap`, `BinaryIndexedTree::add_sum_only`/`reset_sums_only`) with flat `scratch_ends`, O(1) zero-in-layer early exit, and lock-free `SweepCopy::copy_from`.
   - Reused scratch buffers in `BarycenterHeuristic`, added O(1) early returns in `ForsterConstraintResolver`, and eliminated `Box<dyn Iterator>` in `CrossingsCounter::init_positions_snap`.
2. **Layered P5 Orthogonal Edge Routing** (`p5edges/orthogonal/`):
   - Replaced the O(S^2) pair loop and `Rc<RefCell<HyperEdgeSegmentDependency>>` graph with a sweep-line interval scan (`O(S log S + K)`) collecting 16-byte flat `SegmentDep` records and a separate tiny `crit_deps` list, reusing extracted coordinate buffers for `minimum_difference`.
   - Checked critical cycles directly on `crit_deps` via `HyperEdgeCycleDetector::detect_cycles_flat(..., critical_only=true)` and stayed 100% on the zero-`Rc` flat arena path (`detect_cycles_flat` CSR + intrusive doubly-linked list + per-node sorted CSR slices matching exact `(i, j)` insertion order -> in-place cycle break -> `topological_numbering_flat`) whenever no genuine critical cycle requires segment splitting, eliminating O(deg) `HyperEdgeSegmentDependency::remove()` / `reverse()` scans and `Rc` drop churn.
   - On the rare genuine critical-cycle splitting path, stably restores exact `(i, j)` pair order, reuses `crit_mark` (preserving RNG state), materializes `Rc` dependencies for `HyperEdgeSegmentSplitter`, and finishes with direct `create_and_add_*` construction.
3. **Radial Layout** (`plugins/org.eclipse.elk.alg.radial/`):
   - Fixed `AbstractRadiusExtensionCompaction::default()` (`compaction_step = 1`, matching Java ELK) and added `overlap_layer_soa_from` with a persistent overlap index hint (O(1) repeated check per expansion iteration).
   - Switched pointer-keyed internal maps/sets in `radial_util.rs`, `eades_radial.rs`, `radius_extension_overlap_removal.rs`, `straight_line_edge_router.rs`, and `annulus_wedge_compaction.rs` to workspace-locked `rustc_hash::{FxHashMap, FxHashSet}`.
4. **Stress Majorization** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/stress/stress_majorization.rs`):
   - Flattened `apsp` and `w` matrices to contiguous row-major `Vec<f64>`.
   - Added an exact IEEE-754-identical O(V+E) BFS APSP fast path for uniform positive `desired_edge_length` plus a timestamped reused-heap Dijkstra fallback.
   - Specialized `compute_stress_identity` and `compute_new_position_identity` with split ranges (`0..i`, `i+1..n`) and hoisted dimension dispatch.
5. **Force Fruchterman-Reingold** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/fruchterman_reingold_model.rs`):
   - Transposed `connections` to row-major `[vi * n + ui]` to eliminate column-strided cache misses in the inner loop, flattened coordinate/priority arrays, hoisted register accumulators, split `0..vi`/`vi+1..n` ranges, and skipped `iteration_done` arena round-trips when no bendpoints or edge labels exist.
6. **JSON Importer / Layout Transferrer** (`plugins/org.eclipse.elk.graph.json/src/org/eclipse/elk/graph/json/json_importer.rs`):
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
| `cargo test --workspace` | **1,159 passed, 0 failed, 2 ignored** (up from 1,092; includes `test_overlap_removal_uses_nonzero_default_step`, `memory_lifecycle` 14/14, `memory_allocations` 1/1, doc-test 1/1) |
| Static metadata & phase wiring parity (strict, against ELK `v0.12.2` Tycho `src-gen`) | **12/12 `status: ok`** (441 option pairs across 21 algorithms; +2 from `RANDOM_SEED` on `sporeCompaction` and `sporeOverlap`) |
| Full Model Parity (`MODEL_PARITY_STRICT=true`, fresh ELK `v0.12.2` Java export with 3 standard reference patches) | **`total=1998, compared=1989, matches=1989, drift=0, skipped=9, errors=0, total_diffs=0`** |
| Strict Full Phase-Step Trace (ELK `v0.12.2` + 3 reference patches, `verify_phase_corpus.py`) | **`expected_inputs=1998, successful_layouts=1997, expected_errors=1, verified_steps=196407, failed_models=0, status=pass`** |
| Vitest (`plugins/org.eclipse.elk.js`, Node 24) | **55 passed, 0 failed** (15 test files, including 6 new tests in `testElk0122.test.js`) |
| 3-way JS Parity — NAPI (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Web WASM (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| `publish_crates.py --dry-run --allow-dirty` | **18/18 crates passed** |
| `publish_npm.sh --dry-run --expect-version 0.12.3` | **7/7 packages passed** (`@openedges/elk-layout@0.12.3`: 20 files, 3.4 MB packed, both `dist/wasm/` and `dist/wasm-node/` included) |
| Recursive 60 ms runtime budget (`check_recursive_parity_runtime_budget.sh`) | **8/8 scenarios passed** (`violations: 0`, max 2.43 ms) |

## Performance Verification

Measurement machine: **Mac mini (`Macmini9,1`), Apple M1 (8 cores: 4 Performance + 4 Efficiency), 8 GB RAM, macOS 27.2 (`26B123`), Rust 1.97.1**.
Do not compare these Apple M1 timings directly against historical Apple M3 Pro baselines in `tests/baselines/` or `tests/release_0_12_2.md`.

### Same-Machine Alternating A/B (`main` 0.12.2 vs `port/0.12.2` 0.12.3 Phase 1 Optimized)

Both binaries were built with identical `--release` flags and `mimalloc-alloc`:
- `stable`: clean `main` (`be2f0770`, `0.12.2`), SHA-256 `34c04f123a4604c06124b7d4f1d1e291105c7e404513769834486b546250a51e`
- `current`: `port/0.12.2` (`0.12.3` Phase 1 optimized), SHA-256 `c2222d370293079aec7a7f1914f08fc2878489e613465baa7b5540e7d73ea6f9`

Method: 26 synthetic scenarios, 10 iterations, 3 warmups, 3 rounds with alternating order (`stable,current` -> `current,stable` -> `stable,current`), median of per-round means per scenario, arithmetic mean across scenarios. Host load average during run: `6.94` (start) to `10.87` (end). Raw CSVs, binary hashes, and summary JSON live under [`upgrade_0_12_2/perf/`](upgrade_0_12_2/perf/performance-summary.json).

| API | `main` 0.12.2 mean (ms) | `0.12.3` Phase 1 mean (ms) | Aggregate Change | Scenarios Improved | Scenarios > +5% |
|---|---:|---:|---:|---:|---:|
| Native graph API (`rust_native`) | 29.4354 | 18.7245 | **-36.39%** | 24 / 26 | 1 (noise: `mrtree_medium` +0.011 ms) |
| JSON API (`rust_api`) | 31.3101 | 19.6876 | **-37.12%** | 26 / 26 | 0 |

Selected per-scenario medians (full 26-scenario breakdown in [`performance-summary.json`](upgrade_0_12_2/perf/performance-summary.json)):

| Scenario | `rust_native` 0.12.2 -> 0.12.3 (delta) | `rust_api` 0.12.2 -> 0.12.3 (delta) |
|---|---:|---:|
| `layered_xlarge` | 307.75 -> 128.87 ms (**-58.13%**) | 327.32 -> 135.79 ms (**-58.51%**) |
| `layered_large` | 16.02 -> 10.45 ms (**-34.74%**) | 18.68 -> 12.01 ms (**-35.69%**) |
| `layered_medium` | 3.16 -> 2.02 ms (**-35.89%**) | 3.65 -> 2.54 ms (**-30.34%**) |
| `crossmin_layer_sweep` | 3.48 -> 2.06 ms (**-40.99%**) | 3.84 -> 2.50 ms (**-34.90%**) |
| `crossmin_none` | 1.79 -> 1.36 ms (**-24.30%**) | 2.33 -> 1.87 ms (**-19.68%**) |
| `routing_orthogonal` | 3.43 -> 2.04 ms (**-40.54%**) | 4.09 -> 2.43 ms (**-40.52%**) |
| `routing_polyline` | 2.99 -> 1.97 ms (**-33.96%**) | 3.57 -> 2.34 ms (**-34.61%**) |
| `routing_splines` | 3.95 -> 2.75 ms (**-30.19%**) | 4.51 -> 3.20 ms (**-28.99%**) |
| `radial_medium` | 1.51 -> 0.16 ms (**-89.32%**) | 1.76 -> 0.30 ms (**-83.06%**) |
| `radial_large` | 3.27 -> 0.87 ms (**-73.45%**) | 4.41 -> 1.51 ms (**-65.90%**) |
| `radial_xlarge` | 14.41 -> 10.11 ms (**-29.85%**) | 20.07 -> 15.42 ms (**-23.17%**) |
| `force_xlarge` | 158.50 -> 132.52 ms (**-16.39%**) | 157.79 -> 130.63 ms (**-17.21%**) |
| `force_large` | 14.00 -> 11.51 ms (**-17.81%**) | 18.49 -> 12.42 ms (**-32.83%**) |
| `stress_xlarge` | 190.48 -> 147.12 ms (**-22.76%**) | 193.58 -> 148.97 ms (**-23.04%**) |
| `stress_large` | 18.83 -> 13.12 ms (**-30.30%**) | 18.04 -> 13.91 ms (**-22.91%**) |
| `hierarchy_flat` | 1.64 -> 1.32 ms (**-19.79%**) | 2.01 -> 1.61 ms (**-19.92%**) |
| `mrtree_xlarge` | 5.02 -> 5.22 ms (+3.99%) | 10.22 -> 8.25 ms (**-19.32%**) |
| `rectpacking_xlarge` | 4.49 -> 4.37 ms (-2.54%) | 6.42 -> 5.53 ms (**-13.80%**) |

In a clean single-pass comparison against the same-machine Java ELK `0.12.2` reference (`115.283 ms` mean across 26 scenarios on Apple M1), `0.12.3` Phase 1 `rust_native` averages **`17.169 ms` (`6.71x` faster than Java)**, with `layered_xlarge` at **`112.312 ms` (`4.08x` faster than Java `457.768 ms`)**, `radial_medium` at **`0.152 ms` (`3.74x` faster than Java `0.569 ms`)**, and `radial_large` at **`0.827 ms` (`2.01x` faster than Java `1.666 ms`)**.

Notes on measurement noise:
- All targeted workloads (`layered_*`, `crossmin_*`, `routing_*`, `radial_*`, `force_*`, `stress_*`, `hierarchy_flat`, and every `rust_api` scenario) show large, consistent reductions across rounds.
- The lone `>+5%` reading in `rust_native` is the untouched sub-millisecond `mrtree_medium` (`0.2057 -> 0.2170 ms`, `+0.011 ms`, overlapping rounds `[0.204, 0.233, 0.206]` vs `[0.217, 0.203, 0.269]`) caused by background host load (`6.94 -> 10.87`) rather than a code-level regression; on `rust_api`, 26/26 scenarios improved with 0 scenarios > +5%.

### Parity Gates

- **Recursive 60 ms runtime budget** ([`upgrade_0_12_2/gates/runtime-budget.md`](upgrade_0_12_2/gates/runtime-budget.md)): **8/8 scenarios passed (`status: ok`, 0 violations)**; slowest average across 3 rounds was `2.74 ms` (`random_dense`, budget `60 ms`).
- **M3 Pro baseline comparison** ([`upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt`](upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt)): recorded for completeness only; `tests/baselines/*.csv` were captured on an idle Apple M3 Pro and are not directly comparable to this Apple M1 host under background load (unchanged baselines are preserved). Same-machine A/B above is the authoritative performance verdict.
