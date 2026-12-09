<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: radial-overlap-removal-no-termination_shortcut, radial-overlap-removal-no-termination_shortcut_without_child, radial-overlap-removal-no-termination_huge_sibling, radial-overlap-removal-no-termination_large_sibling
priority: medium
-->
# Radial: overlap removal never ends when two overlapping nodes of a ring lie on one ray from the root

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** radial, `RadiusExtensionOverlapRemoval`

## Summary

`RadiusExtensionOverlapRemoval.extend` moves all nodes of a ring outwards, one step along the ray
from the root, until no two neighbouring nodes of the ring overlap. If two overlapping nodes lie on
the same ray, they move by the same vector in every step, keep overlapping, and the loop never
ends. The radial overlap removal always runs (it is not an option), so the layout does not finish.
This happens in a graph of four nodes in which one node has two parents (radial does not reject
such a graph), and in trees with an extremely large node.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "radial" },
  "children": [
    { "id": "r", "width": 30, "height": 30 },
    { "id": "a", "width": 30, "height": 30 },
    { "id": "x", "width": 30, "height": 30 },
    { "id": "w", "width": 30, "height": 30 }
  ],
  "edges": [
    { "id": "e0", "sources": ["r"], "targets": ["a"] },
    { "id": "e1", "sources": ["r"], "targets": ["x"] },
    { "id": "e2", "sources": ["a"], "targets": ["x"] },
    { "id": "e3", "sources": ["x"], "targets": ["w"] }
  ]
}
```

Two trees in the cases (both with `"elk.radial.radius": 100` and a root `r` with three children):

- `radial-overlap-removal-no-termination_huge_sibling`: children of 10×10, 20×20 and
  1e308×1e308.
- `radial-overlap-removal-no-termination_large_sibling`: children of 10×10, 20×20 and 1e17×1e17.

## Actual result

- ELK Java: no result after 30 s for all three graphs.
- elkjs: no result after 30 s for all three graphs.

With a copy of `RadiusExtensionOverlapRemoval` that prints the ring and stops after 10^6 steps,
the four-node graph shows the second ring `[x, w]` with centres (0, -42.4) and (0, -84.9) before
the loop and (0, -1000042.4) and (0, -1000084.9) after 10^6 steps: both nodes moved by the same
vector. In `huge_sibling`, `c0` and `c1` have the same centre (100, 0) before and (1000100, 0)
after.

## Expected result

A layout without overlaps, or an exception that says why the graph cannot be laid out.

## Cause

[`extend`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/overlaps/RadiusExtensionOverlapRemoval.java#L65-L67)
loops `while (overlapLayer(nodes)) contractLayer(nodes, false);`.
[`contractLayer`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/AbstractRadiusExtensionCompaction.java#L42-L74)
moves each node by `compactionStep` (1) along the unit vector from the root centre to the node
centre. Two nodes on the same ray get the same vector, so their relative position never changes,
and the loop has no other exit.

How two overlapping nodes of a ring get onto one ray:

- **Node with two parents.** `x` is a child of `r` and of `a`. `EadesRadial.positionNodes` places
  `x` (and its child `w`) under `a` first and then again under `r`, so `x` ends on the first ring
  and `w` on the second ring, on the ray of `x`. The second ring of the overlap removal is the
  set of successors of the first ring
  ([L79](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/overlaps/RadiusExtensionOverlapRemoval.java#L79)):
  `{x, w}`. Their centres are 42.4 apart (the default radius, the diagonal of the largest node)
  and [`overlap`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/AbstractRadiusExtensionCompaction.java#L129-L154)
  adds the node spacing (20) to each box, so they overlap.
- **Infinite size.** The diagonal of the 1e308 node is `Infinity`, so the wedge space of the root
  (the sum of the diagonals) is `Infinity` and `s = (maxAlpha - minAlpha) / numberOfLeafs` is 0
  ([`EadesRadial` L116](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L116)):
  `c0` and `c1` get the same angle and centre.
- **Huge size.** With a 1e17 sibling, the centres of `c0` and `c1` start at (100, 3.1e-14) and
  (100, 1.3e-13). Each step adds 1 to both x coordinates; because of rounding, `c1` gains about
  1.8e-15 in y per step and `c0` nothing. After 10^6 steps the centre of `c1` is at
  (1000100, 1.8e-9), so they would separate only after about 10^16 steps.

## Possible fix

`extend` needs an exit for overlaps that moving outwards cannot remove. For example, throw
`UnsupportedGraphException` when two overlapping nodes of the ring have parallel unit vectors (the
same ray), and when a step changes no coordinate. Separately, `RadialLayoutProvider` could reject
graphs that are not trees (see the issue about cycles: it only checks that some node has no
incoming edge), which would turn the first graph into a clear error, and non-finite node sizes.

## Notes

- Control: `radial-overlap-removal-no-termination_shortcut_without_child` (the four-node graph
  without `w`) is laid out by Java and elkjs.
- Related: #254 (open) is about `WEDGE_COMPACTION`, a different loop.
- elk-rs (Rust port) throws `UnsupportedGraphException` for all three graphs, when two
  overlapping nodes of a ring move by the same vector. It treats a share of a step that is below
  the rounding of a coordinate as no move, because Java's steps lose that share.
