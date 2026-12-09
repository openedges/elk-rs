# Defects of ELK Java and elkjs (Upstream Issue Register)

This register lists the defects of ELK Java and elkjs that elk-rs found while porting and
verifying, with the evidence for each, the way elk-rs handles it, and the issue draft for the
upstream project. Nothing in it has been filed upstream yet: every draft has the status
`draft, not filed` until someone files it and records the link here.

- Reference versions: ELK Java `v0.12.2` (`external/elk`, `cd287dc2`), elkjs `0.12.2`
  (`external/elkjs`, `4ef2a1de`), elk-rs `0.12.7`.
- Last verification: 2026-12-09, `183 cases, 544 checks, 0 problems` (`verify.py`, all three engines)
- Drafts: `tests/upstream_issues/elk/` (for [eclipse-elk/elk](https://github.com/eclipse-elk/elk/issues))
  and `tests/upstream_issues/elkjs/` (for [kieler/elkjs](https://github.com/kieler/elkjs/issues)).
- Reproductions: `tests/upstream_issues/repro/`, expected results per engine in
  `tests/upstream_issues/cases.json`, last observed results in `tests/upstream_issues/results.json`.

## Summary

| | Drafts | Priority high / medium / low | Comments on open issues | Closed issues that still fail |
|---|---|---|---|---|
| ELK Java (§ 2) | 37 | 3 / 19 / 15 | 5 (#254, #542, #558, #874, #1084) | 2 (#298, #372) |
| elkjs (§ 3) | 3 | 0 / 0 / 3 | 0 | 0 |

The three high-priority drafts are crashes or endless runs on small, valid graphs with options
that users set: E01 (a free port with an incoming and an outgoing edge), E02 (an SCC cycle
breaker on more than 128 nodes) and E03 (partitioning with `MODEL_ORDER` cycle breaking). They
are the first candidates to file. § 4 lists the defects of elk-rs that this verification found
(all three fixed after `0.12.7`), the findings that were checked and not drafted, and the
corrections of elk-rs records.

## 1. How a defect is verified

Every result that a draft states for a graph is reproduced with a case in `cases.json` on three
engines: unmodified ELK Java `0.12.2`, elkjs `0.12.2`, and the local elk-rs build. The verifier
lays each graph out in a new JVM or Node process, so that a layout that does not finish can be
stopped, and fails if a result differs from the expected one. A new JVM with default flags
repeats the same identity hash codes, so the cases that show a dependence on them pass
`-XX:+UnlockExperimentalVMOptions -XX:hashCode=0`. The results of the "tested fix" of some drafts
come from patched scratch copies of single classes and are not part of the verifier.

```sh
# 1. Unmodified ELK Java 0.12.2 classpath from the local Maven cache (see the script header).
CP=$(sh tests/upstream_issues/java/build_classpath.sh)

# 2. elkjs: the exact devDependency; elk-rs: the local package with a current native addon.
(cd plugins/org.eclipse.elk.js && npm install --ignore-scripts && sh build.sh)

# 3. Run every case, or some, and record what was observed.
python3 -B tests/upstream_issues/verify.py --classpath "$CP"
python3 -B tests/upstream_issues/verify.py --classpath "$CP" --only <case> ...
python3 -B tests/upstream_issues/verify.py --classpath "$CP" --engine elk-rs  # after an elk-rs change
python3 -B tests/upstream_issues/verify.py --classpath "$CP" --write-results
```

`build_classpath.sh` takes the ELK `0.12.2` jars that the Java parity export puts into the
Maven cache. Those jars carry the reference patches of `scripts/java/patches` (0001–0003). The
script checks that the sources of the jars differ from `external/elk` only in the files of these
patches, compiles the unmodified files from `external/elk` and puts them first on the classpath,
so the result behaves like unmodified ELK `0.12.2`. The parity gates of `TESTING.md` use the
patched reference; this register always uses the unmodified one.

The expectation kinds of `cases.json` (`layout`, `error`, `timeout`, `no_result`, `nonfinite`,
`varies`, `stable`, `differs`, `same`, and the `values` and `engines` checks of a layout) are described in
the docstring of `verify.py`. Every number that a draft gives for an output is either checked
with `values` or follows from a `same`/`differs` check; when a draft says that elkjs or elk-rs
gives the result of ELK Java, an `engines` check compares the outputs (elkjs writes GWT hash
codes `$H`, which the comparison ignores).

## 2. ELK Java (eclipse-elk/elk)

Results are those of `cases.json` and `results.json`. "Comment on #n" means that an open issue
already covers the defect and the draft adds a cause, a smaller graph or a tested fix. A closed
issue that a draft names "still fails" was closed with a fix that does not cover the graph of the
draft. UGE and UCE are `UnsupportedGraphException` and `UnsupportedConfigurationException`.

### 2.1 Layered: layouts that fail or do not finish

| # | Draft | Defect | Priority | ELK Java 0.12.2 | elkjs 0.12.2 | elk-rs 0.12.7 | Upstream |
|---|---|---|---|---|---|---|---|
| E01 | [free-port-crossing-counter](tests/upstream_issues/elk/free-port-crossing-counter.md) | A free port with an incoming and an outgoing edge goes to the WEST side and the crossing counter reads a position it did not compute | high | `ArrayIndexOutOfBoundsException` in `BinaryIndexedTree.add` | layout, the edge runs through the port's node | UGE | new (#463 closed, other cause) |
| E02 | [tarjan-integer-identity](tests/upstream_issues/elk/tarjan-integer-identity.md) | `SCC_CONNECTIVITY`/`SCC_NODE_TYPE` compare `Integer` objects with `==` in `Tarjan`: a chain of 129 nodes never finishes, other graphs get an edge of an acyclic graph reversed | high | no result after 30 s; reversed edge | same | layout (compares values) | new |
| E03 | [layerer-cycle-stack-overflow](tests/upstream_issues/elk/layerer-cycle-stack-overflow.md) | With partitioning, `MODEL_ORDER`/`INTERACTIVE` cycle breaking undo the partition edge reversal; two nodes are enough | high | `StackOverflowError`, `OutOfMemoryError`, or partitions ignored | stack overflow, no result, or partitions ignored | UGE (`MIN_WIDTH` and `INTERACTIVE` since the fix of § 4.1) | new (related #872, #755 open; #993 closed) |
| E04 | [hierarchical-port-across-direction](tests/upstream_issues/elk/hierarchical-port-across-direction.md) | `POLYLINE`/`SPLINES` with a hierarchical port on a side across the layout direction | medium | `NullPointerException` (greedy switch counter, `SplineSegment.anchorY`) | `TypeError` / NPE | UGE | new (#587 closed, other cause; #458) |
| E05 | [hierarchical-port-dummy-without-layer](tests/upstream_issues/elk/hierarchical-port-dummy-without-layer.md) | NORTH/SOUTH port of an `INCLUDE_CHILDREN` compound node: its dummy has no layer | medium | NPE in `LayerSweepTypeDecider.nodeInfoFor` | `TypeError` | UGE | comment on #1084 (open; the #813 graph fails the same way) |
| E06 | [include-children-fixed-ratio-compound](tests/upstream_issues/elk/include-children-fixed-ratio-compound.md) | `INCLUDE_CHILDREN` + `FIXED_RATIO` compound node with an edge across its border: `portNodeSize` is null | medium | NPE in `LGraphUtil.createExternalPortDummy` | `TypeError` | UGE | new (pattern of #160/#272, closed) |
| E07 | [inside-self-loop-across-direction](tests/upstream_issues/elk/inside-self-loop-across-direction.md) | Inside self loop between two NORTH ports of a node with children leaves one layer empty | medium | `ArrayIndexOutOfBoundsException` in `LayerSweepTypeDecider.initAtLayerLevel` | `TypeError` | UGE | #298 (closed, still fails) |
| E08 | [network-simplex-self-loop-ports](tests/upstream_issues/elk/network-simplex-self-loop-ports.md) | `NETWORK_SIMPLEX` node placement reads a stale port side cache after `SelfLoopPortRestorer` | medium | `IllegalStateException: NEdge must have…` or NPE | same / `TypeError` | UCE / UGE | new |
| E09 | [post-compaction-equal-hitbox-centres](tests/upstream_issues/elk/post-compaction-equal-hitbox-centres.md) | Post-compaction with a self loop segment that has the centre x of its node | medium | `IllegalStateException: Invalid hitboxes for scanline constraint calculation.` | same message | UCE (same message) | comment on #542 (open) |
| E10 | [model-order-layerer-label-dummy](tests/upstream_issues/elk/model-order-layerer-label-dummy.md) | `BF_MODEL_ORDER`/`DF_MODEL_ORDER` layering loses edge label dummies | medium | `NoSuchElementException`, NPE, or no result | same | UGE | new (related #1218, closed) |
| E11 | [model-order-node-promotion-no-edge](tests/upstream_issues/elk/model-order-node-promotion-no-edge.md) | Model order node promotion with a label layer after a node without outgoing edges | medium | `NoSuchElementException` in `NodePromotion` | same | UGE | new |
| E12 | [single-edge-wrapping-long-edge-joiner](tests/upstream_issues/elk/single-edge-wrapping-long-edge-joiner.md) | `SINGLE_EDGE` wrapping cuts at a long edge dummy | medium | `IndexOutOfBoundsException` in `LongEdgeJoiner` | same | UGE | comment on #874 (open) |
| E13 | [stretch-width-zero-height-node](tests/upstream_issues/elk/stretch-width-zero-height-node.md) | `STRETCH_WIDTH` layering with a node of height 0 | medium | no result after 30 s | same | UGE | new |
| E14 | [median-heuristic-include-children](tests/upstream_issues/elk/median-heuristic-include-children.md) | `MEDIAN_LAYER_SWEEP` with `INCLUDE_CHILDREN` | low | NPE in `MedianHeuristic.calculateMedians` | same | UGE | new |
| E15 | [root-port-connected-to-child](tests/upstream_issues/elk/root-port-connected-to-child.md) | A port of the root graph with an edge to a child, or with an inside label | low | NPE in `ElkGraphImporter.transformExternalPort` | `TypeError` | UGE | #372 (closed, still fails) |
| E16 | [inside-self-loop-compound-port](tests/upstream_issues/elk/inside-self-loop-compound-port.md) | Inside self loop from a port to the same port | low | `ConcurrentModificationException` or NPE in `LayerConstraintPreprocessor` | `TypeError` | UGE | new |
| E17 | [self-loop-port-without-side](tests/upstream_issues/elk/self-loop-port-without-side.md) | Ports without a side on a `FIXED_SIDE`/`FIXED_ORDER` node without a size (input invalid per the docs) | low | `Port sides must not contain UNDEFINED`, `Port side is undefined`, … | same messages | UCE (same messages) | new |
| E18 | [assertion-failures-end-label](tests/upstream_issues/elk/assertion-failures-end-label.md) | End label without a size in a vertical layout | low | `AssertionError` with `-ea` only | layout | layout | new |
| E19 | [assertion-failures-bk-threshold](tests/upstream_issues/elk/assertion-failures-bk-threshold.md) | BK threshold assertions when `spacing.nodeNode` < `spacing.edgeNode` | low | `AssertionError` with `-ea` only | layout | layout | new |

### 2.2 Layered: wrong, NaN or unstable layouts

| # | Draft | Defect | Priority | ELK Java 0.12.2 | elkjs 0.12.2 | elk-rs 0.12.7 | Upstream |
|---|---|---|---|---|---|---|---|
| E20 | [zero-height-scanline-nan](tests/upstream_issues/elk/zero-height-scanline-nan.md) | Connected components compaction with a node of height 0: the end event comes before the start event | medium | `NaN` x of every node and graph width | `null` | finite layout | new; related #1249 (open, other trigger; its graph is case `zero-height-scanline-nan_issue1249`) |
| E21 | [model-order-node-promotion-in-layer-edge](tests/upstream_issues/elk/model-order-node-promotion-in-layer-edge.md) | Model order node promotion does not settle for an edge against the model order; both nodes end in one layer | medium | wrong layout (one layer); `ArrayIndexOutOfBoundsException` with a label | same; layout with a label | same as Java; UGE with a label | new |
| E22 | [integer-identity-comparisons](tests/upstream_issues/elk/integer-identity-comparisons.md) | Group model order ids above 127 compared with `==`/`!=`; `SCCNodeTypeCycleBreaker` also tests the source instead of the target | medium | layout changes from id 127 to 128 | same | same as Java | new (#1179 is about option labels only) |
| E23 | [graph-wrapping-look-back-overflow](tests/upstream_issues/elk/graph-wrapping-look-back-overflow.md) | `wrapping.validify.strategy: LOOK_BACK` drops a cut (`int` overflow at the −∞ sentinel) | low | no wrapping | wraps like `GREEDY` (no overflow) | same as Java | new |
| E24 | [second-try-property-id](tests/upstream_issues/elk/second-try-property-id.md) | `SECOND_TRY_WITH_INITIAL_ORDER` has the id of `FIRST_TRY_WITH_INITIAL_ORDER` | low | second crossing minimization run does not start from the initial order | same | same as Java | new |
| E25 | [partition-midprocessor-nondeterministic](tests/upstream_issues/elk/partition-midprocessor-nondeterministic.md) | `PartitionMidprocessor` keeps nodes in a `HashMultimap` | low | result depends on identity hash codes | stable | stable (insertion order) | new (open PR #1189 keeps the hash order) |
| E26 | [inconsistent-comparators](tests/upstream_issues/elk/inconsistent-comparators.md) | Port model order and Coffman-Graham comparators break the `Comparator` contract | low | result depends on the sort algorithm (TimSort) | differs from Java (merge sort) | same as Java | new (related #918, closed) |

### 2.3 Core and other algorithms

| # | Draft | Defect | Priority | ELK Java 0.12.2 | elkjs 0.12.2 | elk-rs 0.12.7 | Upstream |
|---|---|---|---|---|---|---|---|
| E27 | [resize-zero-size-nan](tests/upstream_issues/elk/resize-zero-size-nan.md) | `ElkUtil.resizeNode` divides by the old size 0: ports of a graph without a size | medium | `NaN` port coordinates | `null` | finite (reference patch 0002) | new |
| E28 | [mrtree-multiple-parents](tests/upstream_issues/elk/mrtree-multiple-parents.md) | Mr. Tree `searchOrder: BFS` does not compute a spanning tree | medium | `StackOverflowError`, `StringIndexOutOfBoundsException`, or no result | same | UGE | new |
| E29 | [radial-overlap-removal-no-termination](tests/upstream_issues/elk/radial-overlap-removal-no-termination.md) | Radial overlap removal never ends when two overlapping nodes lie on one ray | medium | no result after 30 s | same | UGE (the DAG case since the fix of § 4.1) | new |
| E30 | [radial-compaction-no-termination](tests/upstream_issues/elk/radial-compaction-no-termination.md) | `WEDGE_COMPACTION` loop of #254 still does not end; `compactionStepSize: 0` hangs both compactors | medium | no result after 30 s | same | UGE for #254 (since § 4.1), UCE for step ≤ 0 or negative spacing | comment on #254 (open) |
| E31 | [radial-cycle-stack-overflow](tests/upstream_issues/elk/radial-cycle-stack-overflow.md) | A cycle or self loop below the root of a radial layout | medium | `StackOverflowError` instead of "The given graph is not a tree!" | stack overflow | UGE | new |
| E32 | [disco-single-node-empty-grid-bounds](tests/upstream_issues/elk/disco-single-node-empty-grid-bounds.md) | DisCo places a single square node at about (−1.19e10, −1.19e10) | medium | wrong layout | wrong layout, negative graph size | same as Java | comment on #558 (open) |
| E33 | [fixed-and-random-edge-sections](tests/upstream_issues/elk/fixed-and-random-edge-sections.md) | `fixed` and `random` layouts with no or several edge sections (`ElkUtil` checks the wrong edge) | low | EMF `IndexOutOfBoundsException`; `IllegalStateException` | same | UGE | new |
| E34 | [random-layout-edge-endpoints](tests/upstream_issues/elk/random-layout-edge-endpoints.md) | `random` routes every edge back to its source (reads `getSources()` for the target) | low | wrong layout | same | same as Java | new |
| E35 | [out-of-range-options](tests/upstream_issues/elk/out-of-range-options.md) | `RecursiveGraphLayoutEngine` does not check option bounds | low | `NegativeArraySizeException`, no result | same | UGE / UCE | new (related #254, #565) |
| E36 | [radial-edge-length-math-trig](tests/upstream_issues/elk/radial-edge-length-math-trig.md) | `optimizationCriteria: EDGE_LENGTH` depends on the last bits of `Math.cos`/`Math.sin` | low | layout depends on JVM intrinsics (AArch64 tested) | the layout of Java without intrinsics | same as Java on AArch64 | new |
| E37 | [radial-next-level-set-nondeterministic](tests/upstream_issues/elk/radial-next-level-set-nondeterministic.md) | Radial overlap removal takes the next ring from a `HashSet` | low | result depends on identity hash codes | stable | stable (parent order) | new |

## 3. elkjs (kieler/elkjs)

| # | Draft | Defect | Priority | ELK Java 0.12.2 | elkjs 0.12.2 | elk-rs 0.12.7 | Upstream |
|---|---|---|---|---|---|---|---|
| J01 | [gwt-float-rounding](tests/upstream_issues/elkjs/gwt-float-rounding.md) | GWT does not round ELK's `float` values: layer positions, graph widths and component rows differ from ELK Java (the 3 `ELKJS_DRIFT` corpus models) | low | `b.x` 62.099998474121094 | `b.x` 62.1; another component row | same as Java | new; the proposed fix is in ELK (`double` instead of `float`), so it could also go to eclipse-elk/elk |
| J02 | [gwt-behaviour-differences](tests/upstream_issues/elkjs/gwt-behaviour-differences.md) | Eleven graphs that GWT's Java emulation lays out differently (`int` overflow, sort and heap order, `HashSet`, `Math.cos`, option strings, unchecked arrays, errors) | low | reference | differs from Java | same as Java | new (related #74, #228, #314, #381, #558) |
| J03 | [missing-algorithms](tests/upstream_issues/elkjs/missing-algorithms.md) | `topdownpacking` and `vertiflex` are not in elkjs 0.12.2; the README lists outdated default algorithms | low | layout | `UnsupportedConfigurationException` | layout | new (related #291, #379, #843, #960) |

## 4. Not drafted, found in elk-rs, and corrections

### 4.1 Defects of elk-rs found by this verification

These were defects of elk-rs, not of upstream, found when the register was written (2026-12-09).
All three are fixed on `fix/upstream-register-defects` (after `0.12.7`; `HISTORY.md`), and the
cases expect the fixed results.

| Case | elk-rs 0.12.7 | Now |
|---|---|---|
| `layerer-cycle-stack-overflow_min_width`, `_interactive_layerer` (two nodes, partitions, `MODEL_ORDER` cycle breaking) | no result after 30 s | `UnsupportedGraphException`, as for the other layerers: `MinWidthLayerer` stops when no node can be placed into an empty layer, `InteractiveLayerer` when a node would move beyond the initial layers plus the number of nodes (fixtures `min_width_layerer_partition_cycle`, `interactive_layerer_partition_cycle`) |
| `radial-overlap-removal-no-termination_shortcut` (a DAG with a shortcut edge) | layout with y ≈ 4.78e18 | `UnsupportedGraphException` ("…because they move outwards together."): the estimate of the rounds left counts a share of a step below the rounding of a coordinate as no move, as Java's steps do, and a jump stops a coordinate where its share starts to be lost; the estimate then finds that the pair never separates |
| `radial-compaction-no-termination_issue254` (default step and spacing) | `UnsupportedConfigurationException` whose message names only a step size ≤ 0 or a negative spacing | `UnsupportedGraphException` that names the node passing the nodes it is compared with; step size ≤ 0 and negative spacing keep the configuration error |

### 4.2 Checked and not drafted

| Finding | Reason |
|---|---|
| Opposing two-side self loops in a `HashMultimap` (reference patch 0001) | fixed upstream in ELK 0.12.1 (#1188, `2228710c`); on 0.12.2 the patch changes no result |
| Deep recursion (`StackOverflowError` on deep graphs) | covered by open #755 (and #872) |
| SPOrE `HashSet` order | the same in every JVM run; only elkjs differs (J02) |
| `randomSeed: 0` gives a time-based seed | documented behaviour of the option |
| TimSort "Comparison method violates its general contract" | not reproduced on 0.12.2 (1,200 random graphs) since the answer cache of #918; the remaining comparator problem is E26 |
| `VerticalSegment` fuzzy comparison | no graph found; named from the source in E26 |
| Common `ScanlineConstraintCalculator` (alg.common) with the same event comparator as E20 | no graph found |
| Partitions with `MODEL_ORDER_LEFT_TO_RIGHT` node promotion (all nodes in one layer, an `ArrayIndexOutOfBoundsException` in `BinaryIndexedTree.rank`, a run without result) | probably E21; no minimal graph yet |
| Labels dummies touching nodes with `spacing.nodeNode: 0` | by design (the spacing table uses `nodeNode` between a node and a label dummy) |

### 4.3 Corrections of elk-rs records found while verifying

- Seven fixtures of `tests/layered_java_parity/` that the docs called "unmodified Java"
  (root ports and graphs without a size) were recorded with the patched `ElkUtil` of reference
  patch 0002. Unmodified Java writes `NaN` there (E27). `check_reference.py` now names them
  (`ZERO_SIZE_RESIZE_CASES`), keeps their expected files and fails if Java ever writes them.
- `TESTING.md` § 4.5: the self-loop entry named a `PortListSorter` failure for `FIXED_ORDER`
  and `FIXED_POS` self loops, which are laid out; the across-direction inside self loop fails only
  with `separateConnectedComponents: false` or `INCLUDE_CHILDREN`; the SCC entry missed the
  reversed edge; the partition and radial entries said "from run to run", but a new JVM with
  default flags repeats the result (it changes within one JVM and between identical parts of one
  graph).
- Reference patch 0001 no longer changes a result on 0.12.2 (`scripts/java/patches/README.md`,
  `TESTING.md` § 1, `tests/PARITY.md`).
- `tests/upgrade_0_12_2.md` dated the return of DisCo to elkjs 0.12.2; it was 0.12.1 (#379).

## 5. Maintenance

**Adding a defect.** When a comparison with ELK Java or elkjs shows a behaviour that is wrong
in the upstream project (not only different from elk-rs):

1. Put the smallest graph that shows it into `tests/upstream_issues/repro/<case>.json` and add
   the case to `cases.json` with the result of each engine; add a control case when it makes
   the trigger clear. `verify.py --only <case>` must pass.
2. Search the upstream issues for a report of the same defect
   (`gh search issues --repo eclipse-elk/elk "<keywords>"`). If an open issue covers it, the
   draft becomes a comment for that issue.
3. Write the draft from the template of an existing draft (header comment with `upstream`,
   `status`, `verified`, `cases`, `priority`; then Summary, Steps to reproduce, Actual result,
   Expected result, Cause, Possible fix, Notes), with links to the sources at the tag of the
   reference version.
4. Add a row to the table above and an entry to `HISTORY.md`. If elk-rs deliberately differs
   from Java because of the defect, record it as `[java-bug]` (`VERSIONING.md` § 5).

**Filing.** File the draft as it is (the text below the header comment), then set its
`status` to `filed <date>`, add the issue link to the header and to the table, and record it
in `HISTORY.md`. Filing is a decision of the maintainers of elk-rs, one issue at a time.

**When upstream changes.** When an issue is answered or fixed, update its status (`fixed in
<version>`, `won't fix`, `duplicate of #n`). At every port of a new ELK or elkjs version
(`VERSIONING.md` § 4), point `cases.json` and the verifier at the new version, run every case,
and update the expected results and the table. A defect that is fixed upstream may change the
parity of elk-rs: if elk-rs differs from Java because of it, follow the new Java behaviour and
mark the `HISTORY.md` entry `[upstream-merged]`.
