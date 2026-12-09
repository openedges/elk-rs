<!--
upstream: kieler/elkjs
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: gwt-behaviour-differences_look_back, gwt-behaviour-differences_look_back_greedy, gwt-behaviour-differences_disco_single_node, gwt-behaviour-differences_model_order_port_sort, gwt-behaviour-differences_model_order_port_sort_legacy_sort, gwt-behaviour-differences_coffman_graham_queue, gwt-behaviour-differences_spore_hash_set, gwt-behaviour-differences_radial_trig, gwt-behaviour-differences_hex_double, gwt-behaviour-differences_hex_double_decimal, gwt-behaviour-differences_unicode_digit, gwt-behaviour-differences_unicode_digit_ascii, gwt-behaviour-differences_no_break_space, gwt-behaviour-differences_no_break_space_control, gwt-behaviour-differences_array_index, gwt-behaviour-differences_npe, gwt-behaviour-differences_stack_overflow
priority: low
-->
# Graphs that elkjs 0.12.2 lays out differently from ELK Java 0.12.2 because of GWT's Java emulation (`int` overflow, sort and heap order, `HashSet` order, `Math.cos`, option strings, errors)

**Version:** elkjs 0.12.2 (ELK 0.12.2) · **Area:** GWT translation of ELK; layered, disco, sporeOverlap, radial, option parsing

## Summary

Besides `float` rounding (separate draft `gwt-float-rounding`), small graphs show seven more
places where elkjs gives another result than ELK Java for the same JSON graph. In each place the
GWT translation behaves differently from the JVM. In most of them the ELK code depends on a Java
detail that is not specified or not intended (an `int` overflow, a comparator that is not
consistent, the iteration order of a `HashSet`, the last bit of `Math.cos`); fixing the ELK code
makes Java and elkjs agree. None of them needs a change of elkjs code. What elkjs could do is list
the remaining differences in its README; it has no such list now.

| # | Case | ELK Java 0.12.2 | elkjs 0.12.2 | GWT difference | Where to fix |
|---|---|---|---|---|---|
| 1 | `look_back` | no wrapping (`n7` below `n6`) | wraps like `GREEDY` | `int` subtraction does not overflow | ELK (Java is wrong) |
| 2 | `disco_single_node` | node at (-1.19e10, -1.19e10), graph 35.1 × 35.1 | same node position, graph -2.39e10 × -2.39e10 | `int` subtraction does not overflow | ELK (both wrong) |
| 3 | `model_order_port_sort` | `e3` straight, `e2` bent | `e2` straight, `e3` bent | `Collections.sort` is a merge sort, not TimSort | ELK (comparator) |
| 4 | `coffman_graham_queue` | `n1` at y 12, `n12` at y 62 | `n1` at y 62, `n12` at y 12 | `PriorityQueue` sifts down differently | ELK (comparator) |
| 5 | `spore_hash_set` | e.g. `n0` at (155.06, 33.82) | `n0` at (142, 52) | `HashSet` iteration order | ELK (`LinkedHashSet`) |
| 6 | `radial_trig` | `n0` at (12, 41.41), `n1` at (57.29, 12) | `n0` at (87.29, 12), `n1` at (12, 41.41) | `Math.cos`/`sin` of V8 (fdlibm) vs the JVM | ELK (`StrictMath`) |
| 7a | `hex_double` | `"0x1p4"` read as 16 (`b.y` 48) | ignored, default 20 (`b.y` 52) | `Double.parseDouble` | README |
| 7b | `unicode_digit` | `"\u0663"` read as ordinal 3, `DOWN` | ignored, default `RIGHT` | `Integer.parseInt`/`Character.digit` | README |
| 7c | `no_break_space` | `"1,\u00a02"` rejected, node at (0, 0) | read as (1, 2) | JavaScript `\s` matches U+00A0 | README |
| 8 | `array_index` | `ArrayIndexOutOfBoundsException` | lays the graph out | array indexes are not checked | ELK; README |
| 9 | `npe`, `stack_overflow` | `NullPointerException`, `StackOverflowError` | `TypeError: Cannot read properties of null (reading 'o')`, `RangeError: Maximum call stack size exceeded` | no NPE check, JS stack | README |

(Case names without the prefix `gwt-behaviour-differences_`.)

## Steps to reproduce

Lay out each graph with `new ELK().layout(graph)` of elkjs 0.12.2 (or the JSON editor of elk-live)
and with ELK Java (`ElkGraphJson.forGraph(json).toElk()`, `RecursiveGraphLayoutEngine`). The larger
inputs (3–6, 8, 9) are attached as `<case>.json`.

1 — `look_back` (`look_back_greedy` is the same graph with `"GREEDY"`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.wrapping.strategy": "MULTI_EDGE",
    "elk.direction": "DOWN",
    "elk.layered.wrapping.validify.strategy": "LOOK_BACK"
  },
  "children": [
    { "id": "n6", "width": 33, "height": 77 },
    { "id": "n7", "width": 37, "height": 40 }
  ],
  "edges": [ { "id": "e2", "sources": ["n6"], "targets": ["n7"] } ]
}
```

2 — `disco_single_node`:

```json
{ "id": "root", "layoutOptions": { "elk.algorithm": "disco" },
  "children": [ { "id": "a", "width": 30, "height": 30 } ] }
```

7 — two nodes `a`, `b` (20 × 20) with `"elk.spacing.componentComponent": "0x1p4"` (control
`"16"`); `a` (20 × 20) → `b` (30 × 30) with `"elk.direction": "\u0663"` (control `"3"`); a
`fixed` layout of one node with `"elk.position": "1,\u00a02"` (control without `elk.position`).

## Actual result

See the table. In the verification, ELK Java gives the same layout for each option string and its
control (7a–7c); elkjs gives a different one. `look_back` and `look_back_greedy` differ in Java and
are the same in elkjs.

## Expected result

The same layout in ELK Java and elkjs, where the ELK code does not depend on Java details; a
documented list of the differences that remain.

## Cause

1. `SingleEdgeGraphWrapper.validifyIndexesLookingBack` puts `Integer.MIN_VALUE` as "-inf" before the
   valid cuts
   ([L157](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L157))
   and computes `int distLower = current - validCuts.get(iIdx);`
   ([L197](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L197)).
   When the desired cut is at or before the first valid cut, `current - Integer.MIN_VALUE`
   overflows to a negative number in Java, so the sentinel is chosen as cut and no cut is made.
   Called by reflection, the method returns `[-2147483648]` for the desired cuts `[1]` and the
   valid cuts `[MIN_VALUE, 1, MAX_VALUE]`. GWT does not wrap the subtraction
   (`lib/elk-worker.js` line 48105), so elkjs picks cut 1, as intended.
2. `PlanarGrid.getFilledBounds` starts with `minX = Integer.MAX_VALUE`, `maxX = Integer.MIN_VALUE`
   and returns `maxX - minX + 1` as width
   ([L305-L325](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.common/src/org/eclipse/elk/alg/common/polyomino/structures/PlanarGrid.java#L305-L325)).
   For a grid without a blocked cell, Java wraps the width around to 2 and GWT gives -4294967294
   (`lib/elk-worker.js` line 25209). The graph sizes fit this: 2 × 50/9 + 24 = 35.11 in Java and
   -4294967294 × 50/9 + 24 = -23860929387.11 in elkjs. The node position (-11930464623.33) is wrong
   in both.
3. With `considerModelOrder.strategy`, ELK sorts ports and nodes with `Collections.sort` and the
   model order comparators (for example
   [SortByInputModelProcessor.java#L83](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SortByInputModelProcessor.java#L83)).
   Java's `Collections.sort` is TimSort; GWT's is a merge sort with insertion sort below 7 elements
   (`mergeSort_0`, `lib/elk-worker.js` line 14502), the algorithm of Java's legacy merge sort.
   With `-Djava.util.Arrays.useLegacyMergeSort=true`, ELK Java gives the elkjs layout for this case
   (`model_order_parallel_edges` in `tests/layered_java_parity` of elk-rs) and four more there
   (`include_children_model_order_merge_edges`, `model_order_enforced_group_include_children`,
   `one_sided_greedy_switch_model_order`, `sort_by_input_model_in_layer_edge`). Two correct stable
   sorts can only differ with a comparator that is not consistent; see the ELK draft
   `inconsistent-comparators`.
4. `CoffmanGrahamLayerer` keeps the sources in a `PriorityQueue` with `compareNodesInTopo`
   ([L110](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L110),
   [L233-L265](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L233-L265)).
   The comparator asks `hasNext()` of iterators it has moved backwards with `previous()`, so
   `hasNext()` is true after the first step: two nodes with equal, non-empty `inTopo` lists both
   compare as greater than the other. Java's heap stops sifting down at `compare(x, child) <= 0`,
   GWT's (`$mergeHeaps`, `lib/elk-worker.js` line 16884) at `< 0`. With GWT's heap copied into
   `CoffmanGrahamLayerer`, ELK Java gives the elkjs layout (also for `coffman_graham_layer_bound`).
5. `OverlapRemovalLayoutProvider` collects the overlap edges in `Sets.newHashSet()`
   ([L86](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.spore/src/org/eclipse/elk/alg/spore/OverlapRemovalLayoutProvider.java#L86));
   the layout depends on its iteration order (with `Sets.newLinkedHashSet()`, ELK Java gives a third
   layout). GWT's `HashSet` has another iteration order. Not checked: whether a `LinkedHashSet`
   makes elkjs give the Java result.
6. `EadesRadial` uses `Math.cos` and `Math.sin`
   ([L101-L102](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L101-L102)).
   With `optimizationCriteria: EDGE_LENGTH`, several rotations have the same edge length and the
   last bit of these functions decides. The JVM may differ from fdlibm by one ulp (this run:
   Temurin 21.0.13, macOS AArch64); V8 uses fdlibm. With `StrictMath.cos`/`StrictMath.sin` there,
   ELK Java gives the elkjs layout.
7. `LayoutOptionData.parseValue` uses `Integer.valueOf`, `Double.valueOf` and, for enumerations,
   `Integer.parseInt`
   ([L243-L254](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/data/LayoutOptionData.java#L243-L254),
   [L338](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/data/LayoutOptionData.java#L338));
   `KVector.parse` uses `Double.parseDouble` after `String.trim`
   ([L511-L535](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/math/KVector.java#L511-L535)).
   GWT's `Double.parseDouble` tests `^\s*[+-]?(NaN|Infinity|((\d+\.?\d*)|(\.\d+))([eE][+-]?\d+)?[dDfF]?)\s*$`
   (`lib/elk-worker.js` line 10941): no hexadecimal form, and JavaScript `\s` also matches U+00A0.
   GWT's `Character.digit` accepts only ASCII digits (line 11102).
8. Java fails in `BinaryIndexedTree.rank`
   ([L68](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/BinaryIndexedTree.java#L68))
   with `Index 4 out of bounds for length 2` (the graph has a port with an incoming and an outgoing
   edge, `n0p1`, on a node with free port constraints). GWT does not check the index of a Java
   array, so elkjs goes on with `undefined` and returns a layout (no NaN).
9. Java fails with `NullPointerException` in `ElkGraphImporter.transformExternalPort`
   ([L779](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L779),
   a port of the root graph with an edge to a child) and with `StackOverflowError` in
   `LongestPathLayerer.visit`
   ([L99](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/LongestPathLayerer.java#L99);
   edge `a → b` with `a` in partition 1 and `b` in partition 0, `LONGEST_PATH` layering and
   `MODEL_ORDER` cycle breaking). elkjs rejects
   with a JavaScript `TypeError` (with a minified property name) and a `RangeError`. Exceptions
   that ELK throws itself reach the caller with class and message (for example
   `Error: java.lang.IllegalArgumentException: Passed edge is not 'simple'.`), also through a real
   worker (checked with `worker_threads`).

## Possible fix

In ELK (these make Java and elkjs agree):

1. `long distLower = (long) current - validCuts.get(iIdx);` (and `distHigher` likewise), or treat
   the two sentinels separately.
2. Handle a grid without blocked cells in `PlanarGrid.getFilledBounds` and its callers (the node
   position is wrong in Java as well).
3. and 4. Consistent comparators (ELK draft `inconsistent-comparators`); in `compareNodesInTopo`
   `hasPrevious()` is probably meant where `hasNext()` is asked.
5. `Sets.newLinkedHashSet()` for the overlap edges.
6. `StrictMath.cos`/`StrictMath.sin` in `EadesRadial` (gives the same result on every JVM).
8. and 9. The underlying defects are in ELK (elk-rs reports `UnsupportedGraphException` for all
   three graphs).

In elkjs: a "Differences from ELK Java" section in the README with the option string forms of 7,
the error types of 9 (an internal error can be a `TypeError` or `RangeError`, and an index error
may not be reported at all), and the items not yet fixed in ELK.

## Notes

- Searched the issues of kieler/elkjs for "float", "overflow", "sort", "deterministic",
  "hexadecimal", "unicode", "Math.cos", "sporeOverlap", "coffman", "LOOK_BACK": no report of these
  differences. Open #228 shows the symptom of 9 (`TypeError: Cannot read properties of null
  (reading 'he')`) for another graph; #314 and #381 are `RangeError`s of large graphs.
- eclipse-elk/elk#558 (open; from kieler/elkjs#74) reports disco positions of about 1.9e10; it may
  have the cause of 2 (not checked with that graph).
- Not an elkjs difference: global `layoutOptions` (second argument of `layout`) give every node the
  same parsed `Integer`, so ELK's `Integer` identity comparisons see one group where per-node
  options with the same value outside -128..127 give separate groups. ELK Java with a
  `LayoutConfigurator`, the mechanism `ElkJs.layout` uses
  ([ElkJs.java#L174-L179](https://github.com/kieler/elkjs/blob/0.12.2/src/java/org/eclipse/elk/js/ElkJs.java#L174-L179),
  [L296-L300](https://github.com/kieler/elkjs/blob/0.12.2/src/java/org/eclipse/elk/js/ElkJs.java#L296-L300)),
  gives the same layout as elkjs; see the ELK draft `integer-identity-comparisons`.
- Line numbers of `lib/elk-worker.js` refer to the file in the elkjs 0.12.2 npm package (tag
  `0.12.2`).
- elk-rs follows ELK Java in 1–8 and reports `UnsupportedGraphException` where Java fails with an
  internal error.
