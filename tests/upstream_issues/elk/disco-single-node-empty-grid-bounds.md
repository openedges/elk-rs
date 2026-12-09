<!--
upstream: eclipse-elk/elk#558 (comment on an open issue)
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: disco-single-node-empty-grid-bounds, disco-single-node-empty-grid-bounds_java_result, disco-single-node-empty-grid-bounds_elkjs_result, disco-single-node-empty-grid-bounds_non_square, disco-single-node-empty-grid-bounds_compound, disco-single-node-empty-grid-bounds_compound_java_result
priority: medium
-->
# DisCo: a single square node is placed at about (−1.19e10, −1.19e10) (empty polyomino, `PlanarGrid.getFilledBounds` sentinels)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** disco, `DCPolyomino.fillCells`, `PlanarGrid.getFilledBounds`

This is a comment for #558 ("Combining disco and force yields invalid positions"). It adds a
small reproduction without edges and without `force`, and the cause of the extreme coordinates.

## Summary

When DisCo lays out a graph with a single component whose bounding box is a whole number of grid
cells, the polyomino of that component has no filled cell. A single square node is such a
component: DisCo chooses a cell size of exactly 1/9 of its side. `PlanarGrid.getFilledBounds()`
then finds no filled cell and returns its start values (`Integer.MAX_VALUE` as minimum, width
`MIN_VALUE - MAX_VALUE + 1`, which wraps to 2). `applyToDCGraph` uses them as the crop of the
grid, so the node is moved by about `-2^31` cells. In elkjs the width does not wrap and the graph
size becomes negative too.

The graph from kieler/elkjs#74, which #558 links, shows the same numbers (see Notes).

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "disco" },
  "children": [{ "id": "a", "width": 30, "height": 30 }]
}
```

A compound node with one child of size 0 × 0 (case `disco-single-node-empty-grid-bounds_compound`)
shows the same inside the compound node:

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "disco" },
  "children": [
    {
      "id": "c",
      "layoutOptions": { "elk.algorithm": "disco" },
      "children": [{ "id": "c1", "width": 0, "height": 0 }]
    },
    { "id": "d", "width": 30, "height": 30 }
  ]
}
```

## Actual result

Single 30 × 30 node:

| Engine | `a` | Graph size |
|---|---|---|
| ELK Java 0.12.2 | (−11930464623.333332, −11930464623.333332) | 35.111111111111114 × 35.111111111111114 |
| elkjs 0.12.2 | (−11930464623.333332, −11930464623.333332) | −23860929387.11111 × −23860929387.11111 |
| elk-rs 0.12.7 | same as ELK Java | same as ELK Java |

(The cases `_java_result` and `_elkjs_result` are these numbers as `fixed` layouts; the
verification compares the outputs with them.)

Other single nodes that I tried in ELK Java: 1 × 1 is placed at −5010795136 and 0 × 0 at
−4772185843.333334; 30 × 50, 100 × 20, 7 × 13 and 37 × 41 are placed normally (for example
30 × 50 at (11.33, 11.21) in a 76.66 × 96.41 graph, case `_non_square`). Two unconnected
30 × 30 nodes are also placed normally.

Compound case, ELK Java: `c1` is at (−4772185843.333334, −4772185843.333334); `c` (28.44 × 28.44)
and `d` are placed normally. elkjs: `c` gets the size −9544371740.444445 and is placed at
x = 10582122396.365242, and `d` at x = 363121017.8839387; the negative size of `c` changes the
layout of the root too. elk-rs gives the same result as ELK Java.

## Expected result

A normal layout, as for a node of size 30 × 50: the node inside the padding and a graph size
of about the node size plus spacing and padding.

## Cause

Debug output of a scratch copy of `DisCoPolyominoCompactor` for the 30 × 30 node: the cell
size is 5.555555555555555 (= 50 / 9; the component is the node plus 10 spacing on each side, so
50 × 50), the polyomino has 9 × 9 cells and none of them is blocked, and `getFilledBounds()`
returns `(2147483647, 2147483647, 2, 2)`. For 30 × 50 the polyomino has 8 × 11 cells and all 88
are blocked.

1. [`DCPolyomino.fillCells`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.disco/src/org/eclipse/elk/alg/disco/structures/DCPolyomino.java#L179-L200)
   blocks a cell if
   [`DCElement.intersects`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.disco/src/org/eclipse/elk/alg/disco/graph/DCElement.java#L187-L189)
   is true, that is, if an outline segment of the element crosses a border of the cell or the
   cell contains the whole outline. When the component is a whole number of cells, the
   polyomino offset is 0 and the outline lies exactly on cell borders. `ElkMath.intersects`
   counts neither a segment that lies on a border nor a segment that only touches it
   ([L955-L958](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/math/ElkMath.java#L955-L958),
   [L1026-L1036](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/math/ElkMath.java#L1026-L1036)),
   so no cell is blocked.
2. [`PlanarGrid.getFilledBounds`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.common/src/org/eclipse/elk/alg/common/polyomino/structures/PlanarGrid.java#L305-L325)
   starts with `minX = Integer.MAX_VALUE` and `maxX = Integer.MIN_VALUE` and does not handle a
   grid without a filled cell. `width = maxX - minX + 1` wraps to 2 in Java.
3. [`DisCoPolyominoCompactor.applyToDCGraph`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.disco/src/org/eclipse/elk/alg/disco/DisCoPolyominoCompactor.java#L236-L262)
   computes the graph size from the width (2 × 5.5556 + 24 padding = 35.11) and the position as
   `poly.getX() - gridCrop.getFirst()` = 13 − 2147483647 cells, × 5.5556 = −11930464623.33.

In elkjs, [`$getFilledBounds`](https://github.com/kieler/elkjs/blob/0.12.2/lib/elk-worker.js#L25209-L25230)
does not wrap: the width is −4294967294 cells, so the graph size is negative as well.

## Possible fix

- Make `fillCells` count cells whose border lies on the outline. As a test only, I enlarged the
  cell rectangle in `fillCells` by 0.1 % of the cell size on each side (scratch copy of
  `DCPolyomino`): the 30 × 30 node is then placed at (10, 10) in a 74 × 74 graph, the 0 × 0 and
  1 × 1 nodes and the compound case are placed normally, and the outputs for 30 × 50, 37 × 41
  and two unconnected nodes do not change. A cleaner test could, for example, check whether the
  cell and the element bounds overlap with a positive area.
- Independently, `getFilledBounds()` (or `applyToDCGraph`) should handle a grid without a filled
  cell instead of returning the start values.

## Notes

- Relation to #558 and kieler/elkjs#74: the elkjs output attached to elkjs#74
  (`elkgraph.json` in crossecore/ecore-editor) has the child positions −4772185843.333334, the
  same number as a single 0 × 0 node above. I removed the positions from that graph and set
  `elk.algorithm: disco` and `elk.disco.componentCompaction.componentLayoutAlgorithm: force` on
  every compound node, as the global options of elkjs#74 do. ELK Java then places the only
  child of four compound nodes (all 0 × 0) at −4772185843.333334. With these four children set
  to 10 × 20 and nothing else changed, no coordinate is larger than 1e6. So the extreme values
  in elkjs#74 come from this cause; `force` is not needed. I did not check the remark in
  elkjs#74 that removing self-loops helps.
- Searched eclipse-elk/elk issues for `disco`, `polyomino` and `single node disco`: #558 (open)
  and #390 (closed, ordering of unconnected nodes, not related).
