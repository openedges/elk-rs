<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: zero-height-scanline-nan, zero-height-scanline-nan-height-1
priority: medium
-->
# Layered: connected components compaction gives `NaN` coordinates when a node has height 0

**Version:** ELK 0.12.2 (also elkjs 0.12.2; the code is the same on master `7bdd5a3`) · **Area:** layered, `elk.layered.compaction.connectedComponents` (`ScanlineConstraintCalculator`)

## Summary

With `elk.layered.compaction.connectedComponents: true`, a component that contains a node of
height 0 can make every node x coordinate and the graph width `NaN`. The scanline in
`ScanlineConstraintCalculator` sorts the end event of an interval before its start event when
the two have the same coordinate. For a box of height 0, the box is removed before it is added,
so it stays in the active set until the end of the scan. The stale box produces constraints
between components that form a cycle. `LongestPathCompaction` never processes groups in a cycle,
their positions stay `-Infinity`, and later steps turn them into `NaN`. There is no exception.

This is related to #1249 (same class, same cycle and `NaN`), but it has a different trigger:
here all sizes are integers, and the fix proposed in #1249 does not change the result of this
graph (see Notes).

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.compaction.connectedComponents": "true"
  },
  "children": [
    { "id": "a", "width": 10, "height": 20 },
    { "id": "b", "width": 10, "height": 10 },
    { "id": "c", "width": 30, "height": 0 }
  ],
  "edges": [{ "id": "e", "sources": ["a"], "targets": ["b"] }]
}
```

## Actual result

- ELK Java: `x` of `a`, `b` and `c`, `x` of the start and end point of edge `e`, and the graph
  `width` are `NaN`. The `y` values are finite.
- elkjs: the same values are `null`.

## Expected result

A finite layout. With `"height": 1` for `c` (case `zero-height-scanline-nan-height-1`), Java and
elkjs place `c` at (12, 12), `a` at (12, 33) and `b` at (42, 38).

## Cause

The comparator of the scanline events
([`ScanlineConstraintCalculator.java#L163-L187`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compaction/oned/algs/ScanlineConstraintCalculator.java#L163-L187))
sorts a "high" event (end of an interval) before a "low" event (start) at the same coordinate:

```java
if (cmp == 0) {
    if (!p1.low && p2.low) {
        return -1;      // end before start
    } ...
}
```

For two different boxes this is intended (boxes that only touch get no constraint). For one box
of height 0, its own end and start have the same coordinate, so the end comes first.
[`delete`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compaction/oned/algs/ScanlineConstraintCalculator.java#L240-L260)
runs while the box is not in `intervals`, and
[`insert`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compaction/oned/algs/ScanlineConstraintCalculator.java#L229-L238)
then adds it for the rest of the scan.

We printed the events of the first compaction of the example (boxes relative to the
components): the end of `c` (`x=0, y=0, w=30, h=0`) is handled with an empty active set, then
its start, then the boxes of the other component (`x=0, y=20, w=10, h=20` and `x=10, y=25,
w=30, h=10`). `c` is never removed. When the two other boxes end, `c` is their neighbour in the
active set, so `delete` adds `c → box 2` and `box 1 → c`. Box 1 and box 2 are in the same group,
so the two groups constrain each other. In
[`LongestPathCompaction.compact`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compaction/oned/algs/LongestPathCompaction.java#L47-L53)
no group has out-degree 0, so no group is processed. Every node keeps
`startPos = Double.NEGATIVE_INFINITY`
([`CNode.java#L51`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compaction/oned/CNode.java#L51)),
`applyPosition` sets `hitbox.x = -Infinity`, and the following compaction passes turn these
values into `Infinity` and then `NaN`.

## Possible fix

At equal coordinates, end the boxes with a height, then start and end each box of height 0
together, then start the boxes with a height:

```java
if (cmp == 0) {
    int first = p1.node.hitbox.height == 0 ? 1 : (p1.low ? 2 : 0);
    int second = p2.node.hitbox.height == 0 ? 1 : (p2.low ? 2 : 0);
    cmp = Integer.compare(first, second);
    if (cmp == 0 && first == 1) {
        // same box or two boxes of height 0: start before end, then by id
        cmp = Integer.compare(p1.node.id, p2.node.id);
        if (cmp == 0) {
            cmp = Boolean.compare(p2.low, p1.low);
        }
    }
}
return cmp;
```

`CNode.id` is set in `ConstraintsScanlineHandler.reset()` before the scan. We built ELK 0.12.2
with this change (and two unrelated patches that this graph does not reach): the example gets
`c` at (12, 12), `a` at (12, 32), `b` at (42, 37) and width 64, and the `height: 1` control does
not change. The order of events with a height is the same as before.

## Notes

- #1249 has the same cycle and `NaN`, but it starts from two boxes with equal centres that the
  `TreeSet` of active boxes treats as one. We ran both graphs: the tie-break by `CNode.id`
  proposed in #1249 makes the #1249 graph finite but not this one, and the change above makes
  this graph finite but not the #1249 graph. #1249 also suggests a check in
  `LongestPathCompaction` for groups that it never processed; such a check would catch both
  cases.
- `org.eclipse.elk.alg.common.compaction.oned.ScanlineConstraintCalculator` (used by layered
  post-compaction through `EdgeAwareScanlineConstraintCalculation`) has the same comparator. We
  did not try to reach it with a box of height 0.
- elk-rs (Rust port) gives the finite layout above for the example.
- Ticket 213 of elk-models (`tickets/layered/213_componentsCompaction.elkt`) has ports and nodes
  of size 0. A JSON form of it gets 73 `NaN` values in Java (73 `null` in elkjs); with the change
  above it gets none. With the zero sizes changed to 20 it gets none in either version.
