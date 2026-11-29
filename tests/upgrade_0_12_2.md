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

Porting the upstream regression tests exposed four pre-existing Rust divergences that were fixed:

1. `SelfLoopPortRestorer::sl_port_net_flow`: fixed net-flow sign/accounting for restored self-loop ports.
2. `CompoundGraphPostprocessor`: fixed inside self-loop self-deadlock when locking source/target nodes on the same node.
3. `ensure_external_port_dummy`: prevented unintended port-constraints downgrade when adding external port dummies.
4. `LayerConstraintPostprocessor::graph_ref_for`: added hidden-nodes fallback when resolving the owning graph reference.
5. Test harness helpers: matched `ElkLayered::run_layout_test_until` against `type_name()` and added identifier fallback in `ensure_no_model_order_strategies`.

### elkjs 0.12.2 Compatibility

- Exported `module.exports.default = FakeWorker` in `plugins/org.eclipse.elk.js/js/elk-worker.js` (matching `elkjs` PR `#378`).
- Updated `devDependencies.elkjs` to `"0.12.2"` (which also restores DisCo via `elkjs` PR `#379`, reducing `ELKJS_DRIFT` in JS parity from 20 to 3).
- Added six regression tests in `plugins/org.eclipse.elk.js/test/testElk0122.test.js`.

## Performance Optimizations (100% Parity-Preserving)

Five hot-path areas were optimized while maintaining exact intermediate-step and final-output parity:

1. **Layered P3 Crossing Minimization** (`p3order/`, `l_node.rs`):
   - Precomputed per-node port immutability flags in `CrossMinSnapshot` (`node_ports_fixed_order`, `node_ports_sorted_by_side`, `node_ports_immutable_order`, `has_any_barycenter_associates`, `has_any_in_layer_constraints`).
   - Wired `ArenaSync` to port distributors; added O(1) fast-path skip for fixed-order (reading live `PORT_CONSTRAINTS` on compound parent nodes) and immutable-port-order nodes; used zero-lock `snap.node_ports(flat)` slices in `calculate_port_ranks_*` and `crossings_counter` when port order is immutable.
   - Rewrote `sort_ports_snap` to read live `node.lock().ports()` under a single lock, reuse `sort_port_ids_buf`, fast-skip already-sorted nodes without cloning `Arc`s or calling `cache_port_sides()`, and preserve Java's in-place stable tie-breaking across sweeps.
   - Reused scratch buffers in `BarycenterHeuristic` and added O(1) early returns in `ForsterConstraintResolver` when no layout units or in-layer successor constraints exist.
   - Eliminated `Box<dyn Iterator>` heap allocation in `CrossingsCounter::init_positions_snap`.
2. **Layered P5 Orthogonal Edge Routing** (`p5edges/orthogonal/`):
   - Constructed `HyperEdgeSegmentDependency` `Rc<RefCell<...>>` with `source`/`target` directly in `create_and_add_regular`/`create_and_add_critical`, removing four borrows and two weak upgrades per dependency.
   - Replaced `RefCell`/`Weak` churn and O(n) `Vec::remove` scans in `HyperEdgeCycleDetector` with flat indexed arrays, CSR dependency lists, and an intrusive doubly-linked list preserving exact mark-ascending removal order (`n-1..0`).
   - Pre-extracted flat segment extents/slices before the O(S^2) pair loop in `OrthogonalRoutingGenerator` and skipped strictly disjoint coordinate intervals (`he1_end < he2_start - max_thresh || he2_end < he1_start - max_thresh`).
3. **Stress Majorization** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/stress/stress_majorization.rs`):
   - Flattened `apsp` and `w` matrices to contiguous row-major `Vec<f64>`.
   - Added an exact IEEE-754-identical O(V+E) BFS APSP fast path for uniform positive `desired_edge_length` plus a timestamped reused-heap Dijkstra fallback.
   - Specialized `compute_stress_identity` and `compute_new_position_identity` with split ranges (`0..i`, `i+1..n`) and hoisted dimension dispatch.
4. **Force Fruchterman-Reingold** (`plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/fruchterman_reingold_model.rs`):
   - Transposed `connections` to row-major `[vi * n + ui]` to eliminate column-strided cache misses in the inner loop, flattened coordinate/priority arrays, hoisted register accumulators, split `0..vi`/`vi+1..n` ranges, and skipped `iteration_done` arena round-trips when no bendpoints or edge labels exist.
5. **JSON Importer / Layout Transferrer** (`plugins/org.eclipse.elk.graph.json/src/org/eclipse/elk/graph/json/json_importer.rs`):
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
| `cargo test --workspace` | **1,158 passed, 0 failed, 2 ignored** (up from 1,092; includes `memory_lifecycle` 14/14, `memory_allocations` 1/1, doc-test 1/1) |
| Static metadata & phase wiring parity (strict, against ELK `v0.12.2` Tycho `src-gen`) | **12/12 `status: ok`** (441 option pairs across 21 algorithms; +2 from `RANDOM_SEED` on `sporeCompaction` and `sporeOverlap`) |
| Full Model Parity (`MODEL_PARITY_STRICT=true`, fresh ELK `v0.12.2` Java export with 3 standard reference patches) | **`total=1998, compared=1989, matches=1989, drift=0, skipped=9, errors=0, total_diffs=0`** |
| Strict Full Phase-Step Trace (`run_full_trace_parity.sh`, ELK `v0.12.2` + 3 reference patches) | **`expected_inputs=1998, successful_layouts=1997, expected_errors=1, verified_steps=196407, failed_models=0, status=pass`** |
| Vitest (`plugins/org.eclipse.elk.js`, Node 24) | **55 passed, 0 failed** (15 test files, including 6 new tests in `testElk0122.test.js`) |
| 3-way JS Parity — NAPI (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| 3-way JS Parity — Web WASM (`--require-java`, `elkjs 0.12.2` + fresh Java `0.12.2`) | **`total=550, PASS=547, ELKJS_DRIFT=3, javaMatches=550/550, missingJava=0, failures=0`** |
| `publish_crates.py --dry-run --allow-dirty` | **18/18 crates passed** |
| `publish_npm.sh --dry-run --expect-version 0.12.3` | **7/7 packages passed** (`@openedges/elk-layout@0.12.3`: 20 files, 3.4 MB packed, both `dist/wasm/` and `dist/wasm-node/` included) |

## Performance Verification

Measurement machine: **Mac mini (`Macmini9,1`), Apple M1 (8 cores: 4 Performance + 4 Efficiency), 8 GB RAM, macOS 27.2 (`26B123`), Rust 1.97.1**.
Do not compare these Apple M1 timings directly against historical Apple M3 Pro baselines in `tests/baselines/` or `tests/release_0_12_2.md`.

### Same-Machine Alternating A/B (`main` 0.12.2 vs `port/0.12.2` 0.12.3 Optimized)

Both binaries were built with identical `--release` flags and `mimalloc-alloc`:
- `stable`: clean `main` (`be2f0770`, `0.12.2`), SHA-256 `34c04f123a4604c06124b7d4f1d1e291105c7e404513769834486b546250a51e`
- `current`: `port/0.12.2` (`0.12.3` optimized), SHA-256 `8af70fe6965c9d8d77c8e78aa878f230d6dcb8e3cacef48403e6fe1ffda893d5`

Method: 26 synthetic scenarios, 10 iterations, 3 warmups, 3 rounds with alternating order (`stable,current` -> `current,stable` -> `stable,current`), median of per-round means per scenario, arithmetic mean across scenarios. Host load average during run: `5.30` (start) to `5.14` (end). Raw CSVs, binary hashes, and summary JSON live under [`upgrade_0_12_2/perf/`](upgrade_0_12_2/perf/performance-summary.json).

| API | `main` 0.12.2 mean (ms) | `0.12.3` opt mean (ms) | Aggregate Change | Scenarios Improved | Scenarios > +5% |
|---|---:|---:|---:|---:|---:|
| Native graph API (`rust_native`) | 30.4791 | 23.4517 | **-23.06%** | 26 / 26 | 0 |
| JSON API (`rust_api`) | 28.6477 | 22.4512 | **-21.63%** | 26 / 26 | 0 |

Selected per-scenario medians (full 26-scenario breakdown in [`performance-summary.json`](upgrade_0_12_2/perf/performance-summary.json)):

| Scenario | `rust_native` 0.12.2 -> 0.12.3 (delta) | `rust_api` 0.12.2 -> 0.12.3 (delta) |
|---|---:|---:|
| `layered_xlarge` | 326.09 -> 242.05 ms (**-25.77%**) | 296.07 -> 217.57 ms (**-26.51%**) |
| `layered_large` | 15.81 -> 13.19 ms (**-16.59%**) | 17.26 -> 13.20 ms (**-23.50%**) |
| `layered_medium` | 3.03 -> 2.58 ms (**-14.99%**) | 3.40 -> 2.64 ms (**-22.37%**) |
| `crossmin_layer_sweep` | 3.40 -> 2.66 ms (**-21.88%**) | 3.21 -> 2.71 ms (**-15.53%**) |
| `routing_orthogonal` | 3.16 -> 2.60 ms (**-17.72%**) | 3.19 -> 2.65 ms (**-16.88%**) |
| `routing_polyline` | 2.99 -> 2.29 ms (**-23.30%**) | 2.93 -> 2.37 ms (**-19.07%**) |
| `routing_splines` | 3.73 -> 3.24 ms (**-13.09%**) | 3.72 -> 3.19 ms (**-14.36%**) |
| `force_xlarge` | 159.65 -> 130.34 ms (**-18.36%**) | 151.99 -> 124.93 ms (**-17.80%**) |
| `force_large` | 14.30 -> 11.35 ms (**-20.62%**) | 14.84 -> 11.69 ms (**-21.21%**) |
| `stress_xlarge` | 198.94 -> 146.63 ms (**-26.29%**) | 179.55 -> 143.79 ms (**-19.91%**) |
| `stress_large` | 17.84 -> 12.91 ms (**-27.63%**) | 16.93 -> 13.00 ms (**-23.20%**) |
| `mrtree_xlarge` | 5.19 -> 4.97 ms (-4.21%) | 8.36 -> 7.10 ms (**-15.05%**) |
| `rectpacking_xlarge` | 4.66 -> 4.33 ms (-7.09%) | 5.62 -> 4.95 ms (**-11.91%**) |
| `radial_xlarge` | 14.30 -> 14.01 ms (-2.01%) | 17.19 -> 15.98 ms (**-7.04%**) |

Notes on measurement noise:
- All targeted workloads (`layered_*`, `crossmin_layer_sweep`, `routing_*`, `force_*`, `stress_*`, and every `rust_api` scenario) show non-overlapping 3-round intervals where the slowest `0.12.3` round is faster than the fastest `0.12.2` round.
- On the untouched sub-1 ms `mrtree_medium` native scenario, `-45.31%` (`0.3792 -> 0.2074 ms`) reflects scheduling spikes in `stable` rounds 1 and 3 (`[0.5358, 0.2087, 0.3792]` vs `[0.2176, 0.2074, 0.2053]`) under background host load rather than a code-level speedup in `mrtree`.

### Parity Gates

- **Recursive 60 ms runtime budget** ([`upgrade_0_12_2/gates/runtime-budget.md`](upgrade_0_12_2/gates/runtime-budget.md)): **8/8 scenarios passed (`status: ok`, 0 violations)**; slowest average across 3 rounds was `2.74 ms` (`random_dense`, budget `60 ms`).
- **M3 Pro baseline comparison** ([`upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt`](upgrade_0_12_2/gates/regression-vs-m3pro-baseline.txt)): recorded for completeness only; `tests/baselines/*.csv` were captured on an idle Apple M3 Pro and are not directly comparable to this Apple M1 host under background load (unchanged baselines are preserved). Same-machine A/B above is the authoritative performance verdict.
