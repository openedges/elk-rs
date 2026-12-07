# Changelog

All notable changes to elk-rs are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).
Versions correspond to the target ELK Java version (see `VERSIONING.md`).

## [Unreleased]

### Fixed

- **Port of an edge that ends on a compound node (`INCLUDE_CHILDREN`)**: Removed a Rust-only y-compensation for edge-less EAST external port dummies in `HierarchicalNodeResizingProcessor::graph_layout_to_node`. With another edge crossing the same border of the compound, the port was moved away from the position ELK Java `0.12.2` and `elkjs 0.12.2` compute (76 to the left instead of 10 to the right in the reported `DOWN` graph).
- **Edges that leave their hierarchy level (`SEPARATE_CHILDREN` and the default)**: `ElkGraphImporter::import_flat_graph_edges` now applies the `connectsToGraph || connectsSiblings` condition of Java `importFlatGraph`. Such an edge is left unrouted and the rest of the graph is laid out, instead of the whole layout failing with `UnsupportedGraphException` (`RuntimeError: unreachable` on WASM). Edges in scope with an unresolvable endpoint (elkjs#8, ticket 588) still raise the exception.
- **`spacing.baseValue`**: `ElkGraphImporter` now calls `LayeredSpacings::with_base_value(...).apply(...)` for the top-level graph and for nested graphs of a hierarchical import, as Java does. The option was ignored before.
- **Edge from a port to the same port**: `ComponentsProcessor::split` locked a port and then locked the opposite port of each of its edges, which is the same port for such an edge. Every layered layout outside `INCLUDE_CHILDREN` blocked forever (a `RefCell` panic on WASM). The edge is now skipped while the adjacency list is built, and the self loop is laid out like in ELK Java `0.12.2` and `elkjs 0.12.2`. `CrossMinSnapshot::build_with_options` had the same lock order and no longer locks the port a second time.
- **Inside self loop from a compound port to the same port**: ELK Java fails for this graph in `LayerConstraintPreprocessor` (`ConcurrentModificationException` or `NullPointerException`, a `TypeError` in elkjs) when the port lies on a side along the layout direction. elk-rs blocked (`INCLUDE_CHILDREN`) or would have returned a layout Java never produces. `LayerConstraintPreprocessor` now reports `UnsupportedGraphException` for the same graphs.
- **Edge to a node that is excluded from layout (`SEPARATE_CHILDREN` and the default)**: `ElkGraphImporter::import_flat_graph_edges` skipped an edge whose source or target node has `elk.noLayout: true`. Java `importFlatGraph` only skips an edge that is excluded itself, so such an edge now raises `UnsupportedGraphException` as in Java and elkjs. A graph that was laid out with that edge left unrouted now fails; set `elk.noLayout` on the edge as well, or use `INCLUDE_CHILDREN`, where the edge is still skipped.
- **Post-compaction with hitboxes that share their centre**: `HorizontalGraphCompactor` now fails with `Invalid hitboxes for scanline constraint calculation.` when two active scanline intervals have the same centre x, as `ScanlineConstraintCalculator` does in ELK Java `0.12.2` and elkjs (for example a self loop from a port to the same port with `compaction.postCompaction.strategy`). elk-rs returned a layout before. The set of active scanline intervals finds its neighbours and removes an interval by the centre of the hitbox, as the `TreeSet` of Java does, so that a vertical segment of negative height does not leave an interval behind.
- **`NETWORK_SIMPLEX` node placement with self loop ports**: `NetworkSimplexPlacer` now works with the port side ranges that Java caches before the self loop ports are restored (`LNode::port_side_view_like_java`), and walks the open edges in `mark_crossing_edges` like the Java list iterator. Node positions match ELK Java; a flexible node with self loop ports fails with `NEdge must have a source and target NNode specified.` as in Java. A node with flexible port positions and the port of a self loop on a side along the layout direction, for which Java fails with a `NullPointerException` in `applyPositions`, fails with an `UnsupportedGraphException`; elk-rs skipped the port and returned a layout.
- **Default aspect ratio of graph wrapping and component rows**: The layered default is the `float` `1.6f` (`1.600000023841858`). Wrapping used `1.0` and wrapped graphs that Java leaves in one row; the component placers used `1.6` and did not round the square root of the total area to a `float`. The default that the layered algorithm registers for `aspectRatio` is the same `float` now.
- **Junction points after post-compaction**: Junction points on a vertical segment now move with the segment, as in `LGraphToCGraphTransformer.applyLayout`.
- **Last vertical segment of an edge in post-compaction**: The spacing check of the last vertical segment reads the bend point before the last one, as Java does. The graph size differed by `0.04`.
- **Edge that ends at a port with `elk.noLayout: true`**: The excluded port is left alone and the edge gets a new port on the node, as in Java `transformEdge`. elk-rs placed the excluded port.
- **Edge between two ports of the root graph (`layout_json`)**: `JsonImporter` dropped an edge that no node contains, so the root ports had no edges when their sides were computed. The ports now get the positions ELK Java computes; the binary NAPI/WASM path was not affected.
- **Inside self loop between two ports on a side across the layout direction**: For a compound node without an edge between a port and a child, ELK Java fails in `LayerSweepTypeDecider` (`ArrayIndexOutOfBoundsException`, a `TypeError` in elkjs). elk-rs returned a layout and now reports `UnsupportedGraphException`.
- **`MULTI_EDGE` wrapping with several cuts**: `BreakingPointInserter::apply_cuts` counted the layers it inserted, so every cut after the first was applied at the wrong layer.
- **Compaction of connected components (`compaction.connectedComponents`)**: The first compaction of each direction now runs with the group locks that the previous locked compaction left, as the layered `OneDimensionalCompactor` of ELK Java does. `ILockFunction` got `is_group_locked` with a default that keeps other lock functions unchanged.
- **Edge without a port that ends at a node with fixed port sides**: `ElkGraphImporter::transform_edge` now passes the start or end point of the edge's first input section to `LGraphUtil::create_port` when the port constraints of the node fix the port sides, as Java `transformEdge` does. The new port is on the side that the point is closest to; elk-rs always used the default side.
- **Hierarchical port on a side across the layout direction with `POLYLINE` or `SPLINES` routing**: For a compound node with `portConstraints` of `FIXED_SIDE` or stricter and a port on a side across the layout direction (NORTH or SOUTH with `RIGHT`/`LEFT`, EAST or WEST with `DOWN`/`UP`), ELK Java fails with a `NullPointerException`: in the greedy switch crossing counter (`BetweenLayerEdgeTwoNodeCrossingsCounter`) when two or more edges use the port, and in `SplineSegment.anchorY` with `SPLINES`; elkjs fails as well. elk-rs skipped the missing value at both places and returned a layout. It now reports `UnsupportedGraphException`. The crossing counter fails in the same way for the other graphs where Java fails there, which was seen for a port with free constraints that has an incoming and an outgoing edge. `ORTHOGONAL` routing, free port constraints and ports on a side along the layout direction are not affected.
- **Reversed edge with `mergeEdges` or `hypernode`**: `LEdge::reverse` kept the port locked while `LGraphUtil::provide_collector_port` locked every port of the node. The layout blocked forever (a `RefCell` panic on `wasm32`) for a graph with merged edges and an edge that is reversed: a cycle, an edge into a `layerConstraint: FIRST` node or out of a `LAST` node, or an edge to a port of the compound node. `0.12.2` has the same defect.
- **Centre edge label with post-compaction**: Removed a Rust-only position adjustment of centre label dummies in `LabelDummyRemover` (`adjust_horizontal_dummy_position_for_post_compaction`). With `compaction.postCompaction.strategy` and a source node that has a margin (a port that sticks out, a self loop), the label was closer to the source node than in ELK Java `0.12.2` and elkjs (x 80 instead of 85 in the reported graph).
- **`SPLINES` with post-compaction, spline segment shared by several edges**: `HorizontalGraphCompactor::apply_segment_positions` moved each bend point and each spline segment only once. Java `LGraphToCGraphTransformer.applyLayout` moves every entry of the lists of a vertical segment, and a segment that was joined from several holds a shared spline segment once for each edge. The control points were one compaction delta away from where Java puts them.
- **Order of the edges of a hierarchical import (`INCLUDE_CHILDREN`)**: `ElkGraphImporter` transformed the edges of a nested graph before the edges of the graph around it. Java `importHierarchicalGraph` transforms every node first and then the edges level by level from the top. The order is visible because an edge without a port gets a new port on its node: node positions and routes differed where a compound node is itself an end point of an edge, or where edges of several levels meet at one node. The edge model order now counts across the levels, as in Java. The expected values of `edge_coords_test.rs` are those of the upstream `EdgeCoordsTest` again.
- **Edge inside a compound node with `elk.noLayout` (`INCLUDE_CHILDREN`)**: The edges that such a node contains were not visited. Java transforms an edge whose end points are not excluded and fails with `UnsupportedGraphException` because the end points were not transformed, and so does elkjs. elk-rs returned a layout and now raises the exception. A graph that was laid out with that edge ignored now fails; set `elk.noLayout` on the edge as well.
- **Self loop with a port without a side**: `SelfHyperLoop::compute_ports_per_side` skipped a port without a side. Java fails in `SelfLoopType.fromPortSides` with `IllegalArgumentException: Port sides must not contain UNDEFINED`, and so does elkjs (for example a self loop between two ports without a side on a compound node that has fixed port sides and no size). elk-rs returned a layout with the edge left unrouted and now reports the same message.
- **Long edge dummy of a port on the side against the layout direction**: `InvertedPortProcessor` did not set `LONG_EDGE_SOURCE` and `LONG_EDGE_TARGET` on its dummy node (Java `setLongEdgeSourceAndTarget`), so `HyperedgeDummyMerger` did not merge the dummy with the long edge dummy of an edge that has a label. It also did not record the original edge of a head label that it moves (`END_LABEL_EDGE`).
- **Order of the ports with `considerModelOrder.strategy`**: `SortByInputModelProcessor` now sorts the ports of a node like `Collections.sort` does on a JVM (`java_tim_sort`, a port of `java.util.TimSort` of OpenJDK 21). `ModelOrderPortComparator` answers "less" for both orders of two ports that it cannot tell apart, so the result depends on the comparisons that the sort makes; the insertion sort that elk-rs used kept such ports (two parallel edges between two nodes, for example) where Java swaps them. `elkjs` sorts differently from Java here, and elk-rs follows Java. A node with 32 or more ports can now fail with `Comparison method violates its general contract!`, as it can in Java.
- **Node that is not in a layer when the sweep direction is chosen**: `LayerSweepTypeDecider` counted such a node (the dummy node of a hierarchical port on a side across the layout direction) in the first layer. ELK Java fails with a `NullPointerException`, and elk-rs now reports `UnsupportedGraphException`.
- **Node model order of a hierarchical import (`INCLUDE_CHILDREN`)**: The nodes of all levels are counted with one model order index in the breadth-first order of Java, a node that is excluded from layout takes an index, and `MAX_MODEL_ORDER_NODES` and `CB_NUM_MODEL_ORDER_GROUPS` are set on the top-level graph only. An edge that belongs inside a node without a graph of its own (a node that is laid out apart from its parent) fails as in Java instead of being put into another graph; JSON input does not reach this.
- **Crossing minimization with `considerModelOrder.strategy` after the first try**: ELK Java declares `SECOND_TRY_WITH_INITIAL_ORDER` with the property id of `FIRST_TRY_WITH_INITIAL_ORDER`, so the two flags are one value and the second try starts from a random first layer like the later tries. elk-rs kept two flags and started the second try from the initial order, which gave another node and port order for graphs whose initial order has crossings. The two flags are one value now. This is the most visible change for graphs that use this option.
- **First layer with `crossingMinimization.forceNodeModelOrder`**: `ModelOrderBarycenterHeuristic` ordered the first layer of a randomized sweep by the random barycenters alone. It now sorts with its own comparator, as Java does, so that nodes with a model order keep their order.
- **North and south ports with `considerModelOrder.strategy`**: `NorthSouthPortPreprocessor` read the option through a lock that the layout run already holds, so it always saw `NONE`. It sorted the port list of a node with fixed port sides where Java leaves the list as it is, and it never used the port order that Java builds for the dummy nodes of the ports. The option is now read from the graph that the processor gets, and that port order is what `Lists.reverse(incoming).addAll(outgoing)` yields in Java: the ports without incoming edges in reverse order, then the ports with incoming edges.
- **First layer of `SortByInputModelProcessor`**: The port comparators and the second node comparator of the first layer now see the order after the first node sort, as the comparators of Java do.
- **Post-compaction with a movement close to zero**: The movement of a vertical segment, a spline self loop and a self loop label is added without a check, as in Java. elk-rs skipped a movement below the fuzzy tolerance.
- **Node with fixed port sides and ports against the edge flow**: `BarycenterHeuristic` read the ports of a node in the order they had when crossing minimization started. ELK Java reads `node.getPorts()`, which the port distributor sorts during the sweeps, and the order decides which node of an in-layer edge gets which random perturbation. For a `FIXED_SIDE` node with two or more ports on the side against the edge flow, the nodes of a layer and the ports of the node could end in another order than in ELK Java and elkjs. The ports are now read in their current order.
- **`NETWORK_SIMPLEX` node placement, port position that is not an integer**: The port anchor and position are now rounded like Java `Math.round` (`-4.5` to `-4`, where `f64::round` gives `-5`), and the offset difference of an edge is cut off like the Java `(int)` cast.
- **`crossingMinimization.forceNodeModelOrder`, group id outside -128 to 127**: ELK Java compares the `considerModelOrder.groupModelOrder.crossingMinimizationId` of two nodes as `Integer` objects, so two nodes with the same id outside the range that the JVM caches count as two groups. elk-rs compared the values. It now gives the result of ELK Java.
- **Edge with two or more sources or targets**: ELK Java does not lay out a layered graph with such an edge (`IllegalArgumentException: Passed edge is not 'simple'.`, or `UnsupportedGraphException: Hyperedges are not supported.` with `INCLUDE_CHILDREN`). elk-rs used the first source and the first target. It now fails with the same messages.

### Removed

- **Rust-only fallback edge sections**: `ElkGraphLayoutTransferrer` no longer generates a center-to-center section for an edge without a route. Like in Java, an edge that was not part of the layout run is left untouched.

### Changed

- **Graphs that elk-rs now rejects like ELK Java**: Native and NAPI return the error. The WASM build reports it as a trap (`RuntimeError: unreachable`), as for every ELK exception; the instance lays out the next graph as before, which is now a test.
- **Regression coverage**: Added `hierarchy_parity_regressions_test.rs` (11 tests on the DOM and `layout_json` paths, expected values from ELK Java `0.12.2`), `binary_layout_covers_hierarchy_parity_regressions` in `binary_api.rs`, and `plugins/org.eclipse.elk.js/test/testHierarchyParity.test.js` (8 Vitest cases comparing `layout_json`, NAPI and WASM with `elkjs 0.12.2`). For the port self loop and `elk.noLayout` fixes: `port_self_loop_and_no_layout_test.rs` (13 tests, every layout under a 30 s limit), `binary_layout_covers_port_self_loop_and_no_layout_endpoint`, and `plugins/org.eclipse.elk.js/test/testPortSelfLoopAndNoLayout.test.js` (9 Vitest cases). For the last thirty-one fixes above (from post-compaction with hitboxes on): 78 Java reference cases in `tests/layered_java_parity/` (inputs, ELK Java `0.12.2` outputs, and a script that checks them against ELK Java), read by `layered_java_parity_fixtures_test.rs` (69 tests), `binary_layout_covers_layered_java_parity_fixtures`, and `plugins/org.eclipse.elk.js/test/testLayeredJavaParity.test.js` (81 Vitest cases). `java_tim_sort_test.rs` compares the port of the JVM sort with 180 results of `Collections.sort` on OpenJDK 21.

## [0.12.5] - 2026-12-05

ELK Java `v0.12.2` / `elkjs 0.12.2` parity bugfix release resolving four post-`0.12.4` parity regressions (`openedges/elk-lean#1`–`#4`), `JsonExporter` `PackingMode` / forward section-link export & `BoxLayouterOptions` metadata group preservation, and `elk.*` option-alias fallback guards across streaming JSON and binary NAPI/WASM paths, with 100% public API compatibility and zero parity drift.

### Fixed

- **Standalone `insideSelfLoops.yo` routing & JSON edge coordinates (`#1`)**: Removed non-standard `INSIDE_SELF_LOOPS_YO`-only early exits in `SelfLoopRouter` and `ElkGraphLayoutTransferrer`, removed the `INSIDE_SELF_LOOPS_YO` bypass in `JsonImporter::compute_edge_adjust_with` (`EdgeCoords::Root`/`Parent`), and aligned `ElkGraphImporter::import_flat_graph_edges` (`!is_hierarchical` gating and `INSIDE_CONNECTIONS` parity with `ElkGraphAdapters::has_compound_connections`) with ELK Java `0.12.2`.
- **Layered `LongEdgeJoiner`, `NetworkSimplexPlacer`, and port-side caching (`#2`)**: Read live edge lists per iteration in `LongEdgeJoiner::join_at` (with `None` break) under alternating layer unzipping, aligned `NetworkSimplexPlacer::is_flexible_node` to node-local `SPACING_PORTS_SURROUNDING` and signed `(count as isize - 1)` span, restricted unconditional `cache_port_sides()` to `PortListSorter` and `SweepCopy::update_port_order`, and added `LNode` port-side cache invalidation/bounds safety.
- **Core layouters (`Box`/`Fixed`/`Random`), `Double` parsing, and 1-ULP FP sum order (`#3`)**: Replaced `Box` `GROUP_MIXED` tie-breaking heap with OpenJDK-identical `JavaGroupPriorityQueue`, trimmed ASCII whitespace (`<= 0x20`) on `Double` option parsing (`parse_value` and `parse_property_value`), used `ElkUtil::java_signum` in `determine_junction_points`, applied Java `.floatValue()` `f32` rounding in `BoxLayoutProvider` and `RandomLayoutProvider`, restored algorithm-specific `Property::from_property` defaults on `BoxLayouterOptions`/`FixedLayouterOptions`/`RandomLayouterOptions` (`PADDING=15`, `SPACING_NODE_NODE=15`, `Box` `ASPECT_RATIO=1.3f`/`PRIORITY=0`, `Random` `ASPECT_RATIO=1.6f`/`RANDOM_SEED=0`), and matched Java horizontal/vertical padding/margin summation order across Layered, Radial, RectPacking, SPOrE, and Random.
- **`JsonExporter` short keys, JDK 21 `Double.toString`, `PackingMode`, `BoxLayouterOptions` metadata, and bidirectional section links (`#4`)**: Aligned `short_option_key` with `JsonExporter.getShortOptionKey` (preserving option groups), implemented `format_java_double` matching JDK 21 `Double.toString` (including `[-3, 7)` bounds and the 8 tiny subnormal magnitudes), added `PackingMode` handling in `JsonExporter::any_value_to_string`, prevented `BoxLayouterOptions::apply` from overwriting `CoreOptions::BOX_PACKING_MODE`'s `"box"` group/name/description metadata, pre-registered all `edge.sections()` IDs in `JsonExporter::transform_edge` so forward `outgoingSections` links export valid IDs while preserving `s0, s1, ...` numbering, and added `ElkEdgeSection::{add_incoming_section, add_outgoing_section}` inverse-link synchronization matching EMF `ManyInverse`.
- **`elk.*` option-alias pre-layout fallback guards**: Evaluated pre-layout fallback guards on resolved `canonical_id` after suffix lookup in `stream_json.rs` and `binary_api.rs` (`INSIDE_SELF_LOOPS_ACTIVATE`, `INSIDE_SELF_LOOPS_YO`, `NODE_SIZE_CONSTRAINTS`, `HIERARCHY_HANDLING`, adding `OptionScope::Edge` to `binary_api.rs`) and added `'elk.*'` aliases plus edge `insideSelfLoops.yo` handling in `plugins/org.eclipse.elk.js/js/binary-codec.js`.

### Changed

- **Toolchain & CI parity pins**: Pinned `java = "temurin-21.0.13+9.0.LTS"` and `maven = "3.9.16"` in `mise.toml`, and updated `.github/workflows/parity.yml` from Java 17 to Java 21 to match JDK 21 parity verification.
- **Regression coverage & verification**: Added Rust regression tests across `org-eclipse-elk-core`, `org-eclipse-elk-alg-layered`, and `org-eclipse-elk-graph-json` (DOM, `stream_json`, `binary_api`, `JsonExporter`) plus `plugins/org.eclipse.elk.js/test/testElk0125.test.js` (+4 Vitest cases covering #1–#4 and `elk.*` binary fallback on NAPI and WASM). Verified warning-free `cargo build --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, and `wasm32-unknown-unknown` (default & `+simd128`); **1,255 passed / 0 failed / 2 ignored** workspace Rust tests; **12/12** strict metadata/wiring parity; **1,989/1,989** model parity (`0` drift); **196,407/196,407** strict phase-step trace across all **1,998** inputs (`byte_certified=1,997`, `1` expected error, `status: pass`); **1,998/1,998** full-corpus release `memory_allocations` (**0 B / 0 retained**); recursive 60 ms runtime budget **8/8**; Vitest suite expanded to **74** tests (`70` verified on `0.12.4` + `4` new `0.12.5` cases in `testElk0125.test.js`, executed during JS package build/CI) and **550/550** 3-way JS parity against ELK `v0.12.2`.

## [0.12.4] - 2026-12-02

Major performance release on ELK Java `v0.12.2` / `elkjs 0.12.2` delivering 9 phases of single-thread kernel, zero-copy arena, streaming JSON, and binary NAPI/WASM optimizations with 100% public API (`elk-layout` facade, `layout_json`/`layout_value`, and `@openedges/elk-layout` npm) compatibility and zero parity drift.
Takes package version `0.12.4` on `releases/0.12.0` per `VERSIONING.md` § 1 so `0.12.x` stays aligned with ELK Java `0.12.2` (reserving `0.13.0` for the future ELK Java `0.13.0` port). See [optimization report](tests/optimization_0_13_0.md).

### Added

- Added the ELKB v1 compact binary JS↔NAPI/WASM graph protocol (`binary_api.rs`, `binary-codec.js`, NAPI `layout_binary`, WASM `layout_binary_io`) with pre-resolved endpoint indices and lossless fallback to `layout_json`, plus reused WASM linear-memory I/O (`wasm_memory`, `io_input_ptr`, `io_output_ptr`, `layout_json_io`, `layout_json_into`).
- Added a 100% safe zero-DOM single-pass RFC 8259 streaming JSON importer and sorted serializer (`stream_json.rs`) with automatic fallback to the DOM path for custom/override options.
- Added a bounded persistent worker pool (`OnceLock<PersistentPool>`) for independent hierarchical subgraphs (`independent_hierarchy.rs`) with deterministic request teardown (`SessionGuard` / `WorkerExitGuard`) and expanded safe single-plane option allowlist (including `org.eclipse.elk.randomSeed` and 14 canonical layered options).

### Changed

- **Layered pipeline & arenas**: Extended `deferred_port_sync` to self-contained hyperedges and complete North/South metadata, added static `HyperedgeLayerCache` CSR + 1-indexed Fenwick BIT crossing counter, single-side fused port distribution, 12B `SegmentDep` / 32B `CycleNode` / 64B `ActiveSeg` P5 orthogonal routing, flat SoA `FlatNetworkSimplex` and single-pass CSR `NetworkSimplexLayerer` / `GreedyCycleBreaker`, inline `8×8` `Spacings`, native flat SoA Brandes & Koepf (`p4nodes/bk/*`), direct fast paths in `LabelAndNodeSizeProcessor` and `InnermostNodeMarginCalculator`, and a flat zero-lock/zero-hash `ForsterConstraintResolver` that unlocks `GraphInfoHolder::indexed_order` for constrained graphs.
- **Properties, metadata, and `ElkGraph` boundary**: Introduced lightweight 16B/8B `PropertyId`, unboxed scalar + 16B `UnsafeCell` inline `PropertyValue`, 4-tier `MapPropertyHolder` (`Empty`/`One`/`Small`/`Map`), 8B `Copy` `u64` bitset `EnumSet<T>`, `Arc<Inner>` Copy-on-Write `LayoutAlgorithmData`/`LayoutOptionData`, pre-normalized enum parser tables + 64B stack token normalizer, zero-clone fused `apply_default_pre_visitors`, dense `OriginStore`, and single-lock `ElkGraphLayoutTransferrer`.
- **Cross-algorithm & WASM/NAPI optimizations**: Upgraded Force/Stress with sparse upper-triangle CSR + 4× unrolled NEON/WASM `simd128` / 2× SSE2 + hop-table BFS + single-division Stress kernel; RectPacking with 16-leaf bottom-up segment max-tree (`O(log N)`) and redundant 2nd `NodeMicroLayout` skip for unchanged plain rectangles; MRTree with `Weak` `direct_children` and single-pass `O(E)` component splitting; Radial with RAII `SuccessorCacheGuard` reusing P1 successor caches; single-thread `wasm32` lock-free `RefCell` `elk_mutex` and separated `align == 16` `WasmSmallBinAlloc` free-list bins (shrinking fat-LTO `.wasm` to `5.4 MB` and `darwin-arm64` `.node` to `6.8 MB`).
- **Low-level Rust crate internal API note**: The public JSON API (`layout_json`, `layout_value`), `elk-layout` facade re-exports, and `@openedges/elk-layout` npm package remain 100% compatible. Callers depending directly on internal low-level crates should note `MapPropertyHolder::get_all_properties()` was replaced by zero-allocation `MapPropertyHolder::iter()`, `PropertyValue` added unboxed/inline variants, `EnumSet::iter()` now yields values `T`, and `p4nodes::bk` internal structs (`NeighborhoodInformation`/`BKNodePlacer`) moved to flat SoA layouts.
- **Same-machine alternating A/B performance on Apple M1** (Mac mini `Macmini9,1`, 8 GB RAM, macOS 27.2, Rust 1.97.1, `mimalloc-alloc`, Node 24):
  - **1,447 realworld models** (`rust_api`, 3R vs `c7279b48`): **`2,183.574 → 1,052.676 ms` (-51.79%, 2.07×, `1,426/1,447` improved)**; Phase 8→9 low-load pass reached **`926.219 ms`** (`InverseKinematics` -72.59%, `PrintingPress-Validation` -72.33%, `Trilateration` -71.75%, `Starmac` -70.66%).
  - **26 synthetic scenarios** (5R vs `c7279b48`): `rust_native` **`7.691 → 5.889 ms` (-23.43%, 1.31×, 26/26 improved)**, `rust_api` **`7.142 → 5.530 ms` (-22.58%, 1.29×, 26/26 improved; `layered_xlarge` -23.94%, `stress_xlarge` -16.48%, `force_xlarge` -7.65%, `rectpacking_xlarge` -75.34%, `mrtree_xlarge` -62.50%, `radial_xlarge` -57.82%)**.
  - **JS bindings** (5R vs Phase 3 bundle `dist_p3`, Phases 4–9 cumulative): `elk_napi` **`7.237 → 5.715 ms` (-21.03%, 1.27×, 26/26)**, `raw_napi` **`6.447 → 5.507 ms` (-14.58%, 1.17×, 26/26)**, `elk_wasm` **`12.125 → 9.477 ms` (-21.84%, 1.28×, 24/26)**, `raw_wasm` **`13.769 → 11.136 ms` (-19.12%, 1.24×, 22/26)**.
- **Verification**: Warning-free build, Clippy (`-D warnings`), and WASM (`wasm32-unknown-unknown` default & `+simd128`); **1,224 passed / 0 failed / 2 ignored** workspace tests; **1,989/1,989** model parity (`0` drift); **196,407/196,407** strict phase-step trace across all **1,998** inputs (`status: pass`); **1,998/1,998** full-corpus release `memory_allocations` (**0 B / 0 retained**, `60.45s`); recursive 60 ms runtime budget **8/8** (max `0.71 ms`); **70/70** Vitest (0 B steady-state WASM growth); **550/550** Java matches across NAPI, Web WASM, and Node CJS WASM (`547 PASS + 3 ELKJS_DRIFT`, `0` failures).

### Fixed

- Fixed detached `LabelDummy` port owner lifetime in `SplineSegment` (`source_port_owner`/`target_port_owner`), cleared `SPLINE_SURVIVING_EDGE` self-cycles in `FinalSplineBendpointsCalculator`, and added zero-cost `SplineCleanupGuard` in `ElkLayered` for cancellation/unwind cleanup.
- Eliminated strong `TNode::direct_children` reference cycles in MRTree by switching to `Weak` references with dirty tracking.
- Aligned Java algorithm defaults and geometry edge cases across Force (coincident bendpoint sync, `Inf` comparisons), Stress (`Integer.MAX_VALUE` unreachable distance, inline edge label defaults), MRTree (level calculator ordering), and Radial (`wedgeCriteria`/`sorter` parsing and angle/overlap order).

## [0.12.3] - 2026-11-30

ELK Java `v0.12.1` + `v0.12.2` and `elkjs 0.12.2` port plus API-compatible, parity-preserving performance optimizations across Rust, NAPI, and WASM.
Takes package version `0.12.3` per `VERSIONING.md` § 1 because `0.12.1` and `0.12.2` were already published for elk-rs patches on ELK `0.12.0`. See [port validation](tests/upgrade_0_12_2.md).

### ELK Porting

- Pinned Java ELK `v0.12.2` (`cd287dc28adc79628ebaaee93d4e47b9e54f4622`) and elkjs `0.12.2` (`4ef2a1def157aab8a5ba6ae0807f888c982f8f7d`); bumped Cargo workspace crates and npm packages to `0.12.3` and updated the JS test dependency to exact `elkjs@0.12.2`.
- Ported all ELK `v0.12.1` and `v0.12.2` layered, rectpacking, SPOrE, core, and common fixes:
  - Self-loops: deterministic opposing side ordering (`#1188`), four-sided self-loop label placement using rightmost port side (`#1225`), splitting self-loop ports at the first non-negative flow (`#1227`), preserving inside self-loop port constraints (`#1230`), and translating inside self-loop labels with their node (`#1232`).
  - Layered: port influence in model-order crossing counter selection (`#1210`), `InteractiveLayeredGraphVisitor` ignoring out-of-layer in-layer constraint targets (`#1221`), refusing BF/DF model-order layerers on non-forward edges (`#1219`), refusing model-order strategies in nested `INCLUDE_CHILDREN` graphs (`#1241`), forbidden cut index & graph-wrapping fixes (`#1223`, `#1245`), deterministic `EndLabelSorter` label grouping (`#1216`, `#1217`), deterministic spline hyperedge segment edge order (`#1229`), and output option metadata (`positionId`, `layerId`) updates (`#1234`).
  - Rectpacking: handling >2 equal area-approximation candidates (`#1215`), consistent interactive tie-break ordering (`#1237`), and updating parent row when compaction places a block beside another (`#1239`).
  - SPOrE: `RANDOM_SEED` option support on `sporeCompaction` and `sporeOverlap` with seeded coincident-center shifting (`#1242`), unique node centers across overlap removal iterations (`#1244`), and reporting all overlaps of a newly inserted scanline node (`#1247`).
- Exported `module.exports.default = FakeWorker` (with `__esModule: true` interop) in `plugins/org.eclipse.elk.js/js/elk-worker.js` (matching `elkjs` PR `#378`), added browser-safe `js/elk-worker.browser.js` with lazy retryable WASM initialization, exported `./js/elk-worker.js` and dual ESM/CJS TypeScript declarations (`typings/elk-api.d.{ts,mts,cts}`, `typings/elk-worker.d.{ts,mts,cts}`) in `plugins/org.eclipse.elk.js/package.json`, added Linux musl NAPI detection in `js/index.js` & `js/elk-worker.js` plus `"libc"` fields in Linux platform manifests, and added JS regression tests in `testElk0122.test.js` and `testEntryPoints.test.js`.
- Verified **1,167 passed / 0 failed / 2 ignored** workspace tests, multi-target Clippy (`aarch64` & `x86_64` `-D warnings`) + `x86_64-apple-darwin` NAPI `fat LTO` cross-build, **1,998/1,998** full-corpus release `memory_allocations` (0 retained bytes/allocations including panic-unwind paths), **12/12** strict metadata/wiring parity (441 option pairs), **1,989/1,989** full model parity (0 drift), **196,407/196,407** strict full phase-step trace (`status: pass`), **64/64** Vitest tests, packed tarball smoke tests on Node `v24.22.1` and `v18.15.0` (NAPI + isolated WASM, direct/fakeWorker/`worker_threads`, CJS/ESM root & `elk-worker.js`), and **550/550** Java matches across NAPI, web WASM, and Node CJS WASM (547 `PASS` + 3 `ELKJS_DRIFT` after `elkjs 0.12.2` restored DisCo).

### Fixed

- Fixed latent Rust divergences uncovered by upstream `v0.12.2` regression tests and profiling: `SelfLoopPortRestorer::sl_port_net_flow` accounting, inside self-loop self-deadlock in `CompoundGraphPostprocessor`, unintended port-constraints downgrade in `ensure_external_port_dummy`, hidden-nodes fallback in `LayerConstraintPostprocessor::graph_ref_for`, and `AbstractRadiusExtensionCompaction::default()` zero-initializing `compaction_step = 0` instead of `1` (causing `RadiusExtensionOverlapRemoval::default()` to spin 10,000 no-op iterations without separating overlapping radial rings).

### Changed

- Optimized nine hot paths with zero breaking public API changes and zero parity drift:
  - Global `Property::get_default()`, core `ElkGraph`, and lazy layout arena: cached `clone_verified: AtomicBool` on `Property<T>`, guarded empty `MapPropertyHolder::get_property()`, `FxHashMap` registries in `ElkReflect`, O(1) containment/endpoint insertions in `org-eclipse-elk-graph` (`NodeChildList`, `NodeEdgeList`, `NodePortList`, `LabelList`, `EdgeSectionList`, `ConnectableEdgeList`), and lazy `Box<ElkGraphArenaSync>` materialization in `LayoutArenaGuard` with direct `RefCell` reads in `RecursiveGraphLayoutEngine` (note: downstream Rust callers invoking `with_layout_arena` must not hold an active `ElkGraph` `RefCell` borrow during the first lazy materialization call).
  - Layered P3 crossing minimization: precomputed port immutability, input counts, East/West port sub-ranges, 1-byte `port_io_flags`, and single-edge fast-path tables in `CrossMinSnapshot`, lock-free `live_port_ids` (`deferred_port_sync`) and flat `SweepCopy::flat_live_ports`, branchless Barth-Junger-Mutzel power-of-2 crossing counter (`bjm_tree`) with rolling flat node indices in `AllCrossingsCounter`, packed `(side_u8, u64)` register insertion sort (`len <= 16`) and hoisted `calculate_port_ranks_flat_layer` in `AbstractBarycenterPortDistributor`, register-accumulated `BarycenterHeuristic`, conditional `ArenaSync` skip in `GraphInfoHolder`, and O(1) `ForsterConstraintResolver` early return.
  - Layered P5 orthogonal routing: sweep-line `O(S log S + K)` over contiguous `ActiveSeg` with swap-free 1-to-1 scalar conflict/crossing fast path and `crit_le_conf` gating, 16-byte flat `SegmentDep` arena + tiny `crit_deps` critical-cycle pre-check, compact 8-byte `FlatDep` CSR `HyperEdgeCycleDetector`, and reusable `RoutingScratch`/`FlatCycleScratch` buffers (including `topological_numbering_flat_into` with immediate `Rc` cleanup).
  - `ArenaSync` & `NetworkSimplex`: `LArenaBuilder::with_capacity`, selective `ArenaSyncOptions` (`from_lgraph_geometry_only`, `from_graph_for_p3`, `from_lgraph_nodes_only`) for P3/P4/P5, direct single-pass loops in `ConstraintsPostprocessor` and `LayerSizeAndGraphHeightCalculator`, and `NetworkSimplex` `(opp_nid, eid)` parent-edge DFS, single-interval `tree_edge_head_interval`, and reused `head_buf`.
  - Force & Stress explicit SIMD: sparse upper-triangle CSR, inline SIMD coincident detection (eliminating per-iteration O(n log n) sort), explicit `aarch64` NEON, `x86_64` SSE2, and `wasm32` `simd128` repulsion/stress kernels (no FMA, exact ascending IEEE-754 accumulation), flat row-major `apsp`/`w`, and exact O(V+E) BFS APSP.
  - Radial layout: exact analytical O(n) overlap-removal jump (`RadiusExtensionOverlapRemoval::extend`), `overlap_layer_soa_from` persistent index hint, and `FxHashMap`/`FxHashSet`.
  - JSON API (`layout_api.rs`, `json_importer.rs`): added direct zero-allocation JSON output streaming (`try_transfer_and_serialize`, guarded for `serde_json/preserve_order` and rare compaction/coordinate overrides, cutting mean JSON overhead by -34.7%), dropped redundant `ElkGraphArenaSync::from_root` during `transfer_layout` and dead `edge_id_map` writes, split string/int `IdMap`, combined `RefCell` borrows, sparse coordinate maps + lazy memoized `resolve_global_xy`, `"{}"` global-options fast path, inline `JsonPath`, and `FxHashMap`/`FxHashSet`.
  - Release build, NAPI, WASM, and JS wrappers: enabled workspace `[profile.release] lto = "thin"`, configured NAPI/WASM distribution builds with `fat` LTO + `codegen-units = 1` + `strip = "symbols"` (switched `org-eclipse-elk-wasm` to `crate-type = ["cdylib"]` so Cargo executes fat LTO on WASM; shrank `darwin-arm64` `.node` from `12.3 MiB` to `6.9 MiB`), enabled `mimalloc` (`local_dynamic_tls`) on Unix non-musl NAPI builds, added bounded L2-sized `WasmSmallBinAlloc` free-list cache (`<= 2.38 MiB` cap, 0-byte growth across 30× `layered_xlarge`) and `layout_json_bytes` UTF-8 fast path on WASM, enabled WebAssembly `simd128` + `wasm-opt -O3 --enable-simd` (requires Chrome 96+, Firefox 89+, Safari 16.4+, or Node 18+), and optimized JS wrappers (`elk-api.js` empty-options & sync-return fast paths, `index.js` explicit `{ backend }` fix, `load-wasm.js`/`index.browser.js`/`elk-worker.js` `layout_json_bytes` dispatch, browser-safe `elk-worker.browser.js`, and dual ESM/CJS TypeScript declarations).
- Same-machine alternating 3-round A/B vs `main` `0.12.2` on Apple M1 (26 synthetic scenarios, `mimalloc-alloc`): **`rust_native`** **`-73.85%`** (`27.47 -> 7.18 ms`, **`3.82x`**, **26/26 improved, 0 regressions**, **`16.05x`** vs Java ELK `0.12.2`), **`rust_api`** **`-73.42%`** (`28.87 -> 7.67 ms`, **`3.76x`**, **26/26 improved**, **`189.36x`** vs `elkjs 0.12.2`), **NAPI** **`-73.86%`** (`30.14 -> 7.88 ms`, **`3.83x`**, **26/26 improved**, **`14.64x`** vs Java, **`184.5x`** vs `elkjs`), **WASM `layout_json`** **`-75.58%`** (`43.06 -> 10.51 ms`, **`4.10x`**, **26/26 improved**, **`10.97x`** vs Java across all 26/26 scenarios, **`138.2x`** vs `elkjs`), and **WASM `layout_json_bytes`** **`-75.98%`** (`43.06 -> 10.34 ms`, **`4.16x`**, **`11.15x`** vs Java, **`140.5x`** vs `elkjs`). See [port validation](tests/upgrade_0_12_2.md).

## [0.12.2] - 2026-11-03

Rust fix on Java ELK 0.12.0; upstream Java and elkjs references are unchanged.
Release tag: `v0.12.2` on `releases/0.12.0`. See [release validation](tests/release_0_12_2.md).

### Fixed

- Fixed children of a compound node with a minimum size and a content alignment being placed outside their parent under `INCLUDE_CHILDREN` with direction `DOWN` or `UP` ([#3](https://github.com/openedges/elk-rs/issues/3)). A Rust-only alignment offset in the layout transferrer, absent from Java ELK, was removed; ten reference cases match Java ELK 0.12.0 and elkjs 0.12.0. See [the reference cases](tests/content_alignment_hierarchy.md).

## [0.12.1] - 2026-10-23

Rust fixes on Java ELK 0.12.0; upstream Java and elkjs references are unchanged.
Release tag: `v0.12.1` on `releases/0.12.0`.

### Added

- Added the consuming `layout_value` JSON API and facade export for callers that already hold a `serde_json::Value`.
- Added a reproducible strict full-corpus gate covering final layouts, raw intermediate geometry/topology, complete input accounting, and matching exception behavior.

### Fixed

- Fixed interactive external-port lock re-entry, including north/south traversal.
- Implemented connected-component hull/1D compaction and corrected zero-height scanline ordering and external-port single-component placement.
- Fixed zero-size resize division while preserving normal-size and fixed-port behavior.
- Returned an error for unsupported cross-hierarchy edges instead of silently discarding them.
- Removed trace-only coordinate correction, Java-zero comparison exceptions, and non-finite comparison gaps; restored trace state after errors with thread-local RAII guards.

### Changed

- Reduced JSON option/default allocation and network-simplex/order-relation work while preserving input order and fallback behavior.
- Verified all 1,998 corpus cases: 1,997 matching layouts and one matching-exception test; all 196,407 intermediate states matched. The reference is Java 0.12.0 with three explicit fixes, not unmodified upstream Java. See [strict validation](tests/phase_trace_audit.md).
- Measured 26 synthetic scenarios per API against stable 0.12.0: native mean -1.54%, JSON API mean +0.02%; targeted defaults/simplex workloads improved 23.3–62.0%. See [conditions, raw results, and limits](tests/release_0_12_1.md).

## [0.12.0] - 2026-10-20

ELK Java 0.12.0 port. Initial release: [`v0.12.0`](https://github.com/openedges/elk-rs/releases/tag/v0.12.0).
The original `v0.12.0+rs.7` label was corrected without changing the released source
commit, binary assets or registry package versions.

### ELK Porting

- Ported layered node-flexibility repetition (`NodePlacementRepeater`) and corrected alternating layer unzipping for the upstream 0.12.0 behavior; added nine feature fixtures.
- Pinned Java ELK `v0.12.0` (`323312916048544e4e594eab3303cdb0d01e2929`) and elkjs `0.12.0` (`ff5771d7165445c42c408bb8a090c8035272218c`); aligned Cargo/npm versions and pinned the test dependency to exact elkjs `0.12.0`.
- Verified 1,032 Rust tests passed, zero failed, two ignored, with warning-free workspace build and Clippy. Fresh 0.12.0 NAPI and browser WASM each matched Java on 550/550 JSON models (530 `PASS`, 20 `ELKJS_DRIFT`). Full model and phase-step trace verification status is recorded in [the upgrade report](tests/upgrade_0_12_0.md).

### Fixed

- Initialized browser direct WASM lazily through the existing Promise API; verified concurrent first requests and browser worker layouts in Chrome.
- Compared Java baselines for every JS parity model, even when the two JS engines agree; matched exact manifest paths and made `--require-java` fail on missing baselines.
- Added a Node.js CommonJS WASM bundle in `dist/wasm-node/` for the Node.js 18+ fallback, alongside browser ESM WASM in `dist/wasm/`; included both bundles in npm packaging and release checks.

### Changed

- Corrected tag numbering: the first release of each base version has no suffix (`v0.12.0`); subsequent Rust revisions start at `+rs.1`, independently for each base version.
- Raised the npm package minimum from Node.js 16 to Node.js 18: the generated WASM requires reference types, unavailable on Node.js 16 without experimental flags. Verified the isolated CommonJS fallback on Node.js 18.0.0 and 20.20.2; development remains on pinned Node.js 24.
- Matched upstream's `EPL-2.0 OR GPL-3.0-or-later` metadata while preserving the conditional EPL secondary-license notice and attribution; included applicable license notices in Cargo and npm packages.

## [0.11.0] - 2026-03-06

First stable release. Full port of ELK Java 0.11.0 with layout-identical output.

### elk-rs Internal Changes (v0.11.0+rs.3 ~ v0.11.0+rs.6)

Cargo and npm package versions remained `0.11.0`. Tags through `+rs.5` were
build-only; `v0.11.0+rs.6` first published the packages on 2026-10-19.

#### v0.11.0+rs.6 and subsequent release infrastructure maintenance

- Fixed CI: `ci.yml` now checks out submodules so tests can read `external/elk-models` and `external/elk` resources; every run had failed since 2026-03. The first run after the fix passed (1,022 tests, 0 warnings).
- Fixed the `parity.yml` workflow, which exceeded GitHub's 25-input `workflow_dispatch` limit (57 inputs) and was rejected on every push. 20 inputs remain, 37 parameters moved to `PARITY_*` env defaults, and an `env_overrides` input keeps them overridable.
- Recalibrated the performance regression thresholds in `scripts/check_perf_regression.py` to about 2x the GitHub-hosted runner measurement; the previous local-baseline values failed `radial_xlarge` on the first real `perf.yml` run, and the rerun passed all eight scenarios.
- Fixed the `parity.yml` Java compare pipeline, which had never run end to end: pin Temurin 17 and Maven 3.9.16 (the Tycho 4.0.12 build in `external/elk` does not start under the runner's Maven 3.10.0), install ripgrep for the algorithm parity checks, restore the `issue_405`..`issue_905` scenarios and the 7-column CSV in `LayeredIssueParityBenchTest` (dropped by the 6-way benchmark rework), default `java_compare_mode` to `results`, measure the Rust perf scenarios with release builds (the debug build lost the 0% Java gate on two scenarios), read ELK's generated `src-gen` option sources from the persistent Tycho worktree, and upload the parity artifacts even when a step fails. The first fully green run is 39229265896 (about 10 minutes); on the runner the Rust release build is 86-91% faster than Java on the five issue scenarios, and five of the twelve static parity reports still show pre-existing informational drift (two algorithm metadata entries missing in Rust, one option-count and two feature-pair differences).
- Refreshed `tests/baselines/*.csv` with release-build Rust measurements and JDK 17 Java measurements; the previous Rust rows were debug builds.
- Fixed `scripts/check_core_option_dependency_parity.sh`, which missed rustfmt-wrapped declarations and reported the two `topdown.sizeApproximator` dependencies as Java-only (now 10/10).
- Fixed six `scripts/check_algorithm_*_parity.sh` parsers (name, description, metadata, feature, option support, option default) that missed rustfmt-wrapped declarations: a shared pre-pass `scripts/lib/join_wrapped_rust_lines.awk` re-joins wrapped `let x =` / method-chain lines, and the Rust scan now skips `**/tests/**`. The five long-standing informational drift reports (`mrtree`/`Draw2D` missing from name/description/metadata/feature, `random` option support 4 vs 3) were parser false positives; all twelve static parity reports are `ok` on `main` (`parity.yml` run 39242090738). On `custom/0.11.0` the option-support and option-default reports keep one expected extension-only delta (`org.eclipse.elk.layered.layering.ignoreEdgeInLayer`).
- The Java parity scripts now pass `-Ddash.skip=true` to every Maven invocation of the ELK Tycho build (`ejc_mvn_dash_args` in `scripts/java/elk_java_common.sh`; `JAVA_PARITY_DASH_LICENSE_CHECK=true` re-enables it). ELK's Eclipse Dash license-check queries the Eclipse Foundation API and aborted a `parity.yml` run with HTTP 504; the parity pipeline does not use its output.
- Changed the release/version policy so that `+rs.N` tags are the published releases and `-ext.N` extension tags are never published (`VERSIONING.md` § 1, § 3, § 6). Registries cannot carry `+rs.N` (npm strips build metadata, crates.io treats `0.11.0+rs.5` and `0.11.0+rs.6` as the same version), so published fixes bump the patch version (`0.11.0` -> `0.11.1`, the way elkjs does); a `+rs.N` tag that does not bump the version is build-only because both publish scripts skip versions already on the registry.
- Prepared the 17 library crates for crates.io: `description`, `repository`, `keywords` and `categories` in every manifest, intra-workspace dependencies moved to `[workspace.dependencies]` with exact `=0.11.0` pins (dev-dependencies stay path-only so the test-only cycles publish), `publish = false` on the `napi`/`wasm` cdylib bindings, and `"private": true` on the `elk-rs-napi` helper manifest. `cargo publish --workspace --dry-run` packages all 17 crates (largest `org-eclipse-elk-graph-json`, 1.1 MiB).
- Added `scripts/bump_version.py` (sets the version in `Cargo.toml`, `Cargo.lock`, the npm manifests, lockfiles and the six platform packages; `--check` verifies they agree), `scripts/publish_crates.py` (publishes the crates missing on crates.io in one dependency-ordered `cargo publish`, retrying after the new-crate rate limit) and `scripts/publish_npm.sh` (platform packages then `elk-rs`, skipping versions already on npm and refusing to publish a platform package without its binary).
- Changed `napi.yml` to publish on `v*` tags that are not `-ext.` tags (previously `+rs.` tags were excluded) through `scripts/publish_npm.sh` with dist-tag `latest`, and to build the WASM bundle in the publish job: `files` lists `dist/wasm/`, but the `main` workflow never built it, so the package would have shipped without its WASM fallback. Added `.github/workflows/cargo-publish.yml` (same trigger, `scripts/publish_crates.py`; `workflow_dispatch` runs a dry run). Both workflows check that every manifest carries the tag's base version.
- Fixed the stale root version (`0.1.0`) in `plugins/org.eclipse.elk.js/package-lock.json`.
- Renamed the npm packages to `@openedges/elk-layout` and `@openedges/elk-layout-<platform>` (binary `elk-layout.<triple>.node`): `elk-rs` is taken on crates.io by an unrelated crate, so the Rust facade is `elk-layout` and the npm packages use the same name under the `@openedges` scope. The loader order (platform package -> local `.node` -> WASM) and the elkjs-compatible API are unchanged; only the package name in `require()`/`import` changes.
- Added the `elk-layout` crate (`crates/elk-layout`): re-exports the 17 `org-eclipse-elk-*` crates as `elk_layout::graph`, `core`, `graph_json`, `conn_gmf` and `alg::*`, and exposes `layout_json`/`known_layout_*` at the top level; `cargo add elk-layout` is the one-line Rust dependency. 18 crates are published to crates.io.
- Published elk-rs `0.11.0` to crates.io (the `elk-layout` facade and the 17 `org-eclipse-elk-*` crates) and npm (`@openedges/elk-layout` and the six platform packages) on 2026-10-19 from tag `v0.11.0+rs.6`, with the token-based workflows (five crates from a local `cargo login`, the other 13 through the tag run's rate-limit retry loop).
- Replaced `napi.yml` and `cargo-publish.yml` with one `release.yml` (the decl-lang layout): a `preflight` job checks that every manifest carries the tag's version and that `mise.toml` and `rust-toolchain.toml` agree; every `v*` tag builds the six NAPI binaries and the WASM bundle; release tags (no `-ext.`) publish the missing npm packages and crates through Trusted Publishing (GitHub Actions OIDC, environments `npm` and `crates-io`, `rust-lang/crates-io-auth-action`) with the old secrets as the transition fallback, and, once both publishes succeeded, attach the `.node` binaries and a WASM tarball to a GitHub Release. A manual run (from a branch or a tag) builds everything and dry-runs both publish scripts; `-ext.` tags are build-only.
- Pinned the toolchains in `rust-toolchain.toml` and `mise.toml` (Rust 1.97.1, Node 24); `ci.yml`, `parity.yml` and `perf.yml` install that Rust channel instead of `stable`.

#### v0.11.0+rs.5 (2026-10-19)

- Fixed the NAPI workflow's `aarch64-unknown-linux-gnu` job to link with `aarch64-linux-gnu-gcc` instead of the host `cc`, which failed with `rust-lld: --fix-cortex-a53-843419 is only supported on AArch64` under rustc 1.98+. A manual workflow run built all six targets.
- Moved the `x86_64-apple-darwin` NAPI build to the arm64 `macos-latest` runner as a `--target` cross build. The retired `macos-13` label had left that job queued until GitHub cancelled it 24 hours later, and GitHub ends Intel macOS runners in fall 2027; the cross-built binding is verified as x86_64 Mach-O.
- No Rust source changes since `v0.11.0+rs.4`; its quality gate results apply (1,022 tests, model parity `1,988/1,989`, phase-step trace `1,997/1,997`).

#### v0.11.0+rs.4 (2026-10-19)

- Fixed `MinWidthLayerer` to keep the input order of nodes with equal out-degree, matching Java ELK's stable `Collections.reverseOrder` sort. Previously ties were reversed, so `MIN_WIDTH` layering could differ from Java ELK and elkjs ([#1](https://github.com/openedges/elk-rs/pull/1), contributed by @simon-gd).
- Added the regression test `min_width_keeps_input_order_of_out_degree_ties` with expected layers taken from elkjs 0.11.0. No `external/elk-models` model uses `MIN_WIDTH`, so model parity and phase-step trace results are unchanged.

#### v0.11.0+rs.3 (2026-10-14)

- Fixed graph ownership cycles in ElkGraph, layered properties, crossing minimization, self-loops, splines, and network simplex; released temporary layout arenas and rectpacking rows on completion, cancellation, and panic.
- Added 16 memory regression tests; verified zero retained allocation growth across all 1,998 model inputs and repeated calls with a reused layered engine.
- Changed low-level Rust endpoint/property APIs to non-owning references: `EdgeEndpointList::iter()` now yields owned live handles, so callers must remove `.cloned()` and retain graph/node ownership. See `HISTORY.md` for the complete migration notes.
- Preserved all 1,998 pre-fix JSON results and 1,997/1,997 phase-step trace matches; retained the existing Java model-parity exception.
- Prevented npm publishing for internal `+rs.N` tags while retaining NAPI cross-platform builds.
- Recorded a 2.04% increase in mean native benchmark time and a 5.66% increase for the separately measured large Stress case; further profiling remains necessary. See `HISTORY.md` for the measurement environment and scope.

### ELK Porting

- Complete port of ELK Java 0.11.0 to Rust (~333 commits, 19 crates, ~204,500 lines)
- 13 layout algorithms: Layered (Sugiyama), Force (Fruchterman-Reingold), Stress (Stress Majorization), MrTree, Radial (Eades), Rectpacking, Disco, Spore, Vertiflex, TopdownPacking, Graphviz/Libavoid (stubs)
- Model parity: 1,988/1,989 models match Java ELK (one accepted Java bug), 1,998 total coverage
- Phase-step trace parity: 1,997/1,997 models match at all 50+ processor steps (100%)
- Tickets parity: 108/109 match (drift=1, same Java NaN bug)
- JS parity: 550/550 models match Java ELK via WASM/NAPI bindings

### Added

- elkjs-compatible npm package (`@openedges/elk-layout@0.11.0`, named `elk-rs` until 2026-10-19) with WASM + NAPI backends
- NAPI native addons for 6 platforms: `@openedges/elk-layout-darwin-arm64`, `@openedges/elk-layout-darwin-x64`, `@openedges/elk-layout-linux-x64-gnu`, `@openedges/elk-layout-linux-x64-musl`, `@openedges/elk-layout-linux-arm64-gnu`, `@openedges/elk-layout-win32-x64-msvc`
- Automatic loading priority: platform NAPI package -> local `.node` -> WASM fallback
- Browser and Node.js support via `layout()`, `knownLayoutAlgorithms()`, `knownLayoutOptions()`, `knownLayoutCategories()` API
- Web Worker support (`workerUrl` / `workerFactory` options)
- TypeScript type definitions
- 712 unit tests across 19 Rust crates + 35 Vitest tests for JS API
- 2-level parity verification: final output (Model Parity) + intermediate state (Phase-Step Trace)
- 6-way performance benchmark framework (rust_native, rust_api, java, elkjs, napi, wasm)
- Phase-step trace infrastructure for debugging divergence at each processor
- Java determinism patch for opposing self-loop routing (`ArrayListMultimap` -> `MultimapBuilder.enumKeys()`)
- CI workflows: fast checks (`ci.yml`), full parity (`parity.yml`), NAPI cross-build (`napi.yml`)

### Performance

- Rust native: **3.90x faster** than Java (26 synthetic scenario average)
- Key results (rust_native vs java):
  - `force_xlarge`: 157ms vs 947ms (**6.03x** faster)
  - `stress_xlarge`: 173ms vs 981ms (**5.67x** faster)
  - `mrtree_xlarge`: 5.82ms vs 26.6ms (**4.56x** faster)
  - `layered_xlarge`: 245ms vs 360ms (**1.47x** faster)
  - `radial_xlarge`: 11.8ms vs 17.4ms (**1.47x** faster)
- Rust wins 24/26 scenarios, Java wins 2/26 (radial_medium, radial_large)
- rust_api: 3.73x faster than Java (including JSON parse + serialize overhead)
- 28 optimization phases applied: SoA (Struct-of-Arrays) for Force/Stress/MrTree/Radial, CSR snapshot for Layered P3/P5, FxHashMap, Cow<'static, str> property keys, mimalloc allocator, EdgeRouter adjacency maps, borrow batching, lock elimination

### Fixed

- Deterministic opposing self-loop routing matching Java enum-ordinal order
- Negative graph size clamp in `ComponentGroupGraphPlacer` (`.max(0.0)` removed)
- Inside self-loop node compaction guard for nodes with children
- Greedy switch activation threshold (`>=` -> `>` matching Java)
- Port label y-cursor using `label_gap_vertical` instead of hardcoded `1.0`
- External port boundary early return in crossing minimizer
- In-layer ports integer arithmetic for crossing counting
- Stress layout `SPACING_NODE_NODE=80` default injection
- Layer constraint postprocessor node ordering (same-layer re-assignment)
- Cross-hierarchy edge graceful skip with 30s timeout (`elk_live_examples_test`)
- Various label/node size processor parity fixes

### Known Issues

- 9 models skipped (Java exceptions/timeouts/NaN output)
- `213_componentsCompaction.elkt`: Java `ComponentsCompactor` produces NaN y-coordinates (73 cases) and incorrect x-offsets (12 cases); Rust output is mathematically more accurate. See `HISTORY.md` for detailed analysis.
- `radial_medium` and `radial_large`: Java is faster due to Rc/RefCell architecture constraints in PolarCoordinateSorter per-node calls
- 20 ELKJS_DRIFT models are GWT transpilation artifacts, not elk-rs bugs
