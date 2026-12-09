<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: resize-zero-size-nan-unsized-root, resize-zero-size-nan-sized-root, resize-zero-size-nan-north-port, resize-zero-size-nan-fixed
priority: medium
-->
# Ports of a graph without a size get `NaN` coordinates (`ElkUtil.resizeNode` divides by the old size 0)

**Version:** ELK 0.12.2 (also elkjs 0.12.2; the code is the same on master `7bdd5a3`) · **Area:** core, `ElkUtil.resizeNode` (also `LGraphUtil.resizeNode` in layered)

## Summary

When a layout algorithm gives a node its new size, `ElkUtil.resizeNode` scales the port positions
by `newSize / oldSize`. If the old width or height is 0, the ratio is `Infinity`, and a port at
coordinate 0 gets `0 * Infinity = NaN`. In the JSON format a graph without `width` and `height`
has size 0, so every root graph with a port and no size is affected. elkjs writes the `NaN` as
`null`. There is no exception.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "ports": [{ "id": "p", "width": 5, "height": 5 }],
  "children": [{ "id": "a", "width": 60, "height": 40 }]
}
```

The same happens:

- with `"elk.portConstraints": "FIXED_SIDE"` and `"elk.port.side": "NORTH"` on `p`: the `x` of the
  port is `NaN` (case `resize-zero-size-nan-north-port`);
- with `"elk.algorithm": "fixed"`, `"elk.port.side": "WEST"` on `p` and `a` at (10, 10): the `y` of
  the port is `NaN` (case `resize-zero-size-nan-fixed`).

## Actual result

- ELK Java: the root gets size 84 × 64 and `a` is at (12, 12), but port `p` is at (0, `NaN`).
- elkjs: the same, with `"y": null` for the port.

## Expected result

Finite port coordinates. With `"width": 10, "height": 10` on the root (case
`resize-zero-size-nan-sized-root`), Java and elkjs put `p` at (0, 0) and the rest of the layout
is the same.

## Cause

[`ElkUtil.resizeNode`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/ElkUtil.java#L266-L267)
divides by the old size without a check:

```java
double widthRatio = newSize.x / oldSize.x;    // L266: Infinity if the old width is 0
double heightRatio = newSize.y / oldSize.y;   // L267
```

The port positions are then multiplied by these ratios
([L287-L307](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/ElkUtil.java#L287-L307);
for example `port.setY(port.getY() * heightRatio)` for a `WEST` port at
[L306](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/ElkUtil.java#L306)).

In the example, the layered importer gives `p` the side `WEST`
([`ElkGraphImporter.ensureDefinedPortSide`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L148-L177):
free port constraints and no edges). After the layout,
[`ElkGraphLayoutTransferrer.applyParentNodeLayout`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphLayoutTransferrer.java#L376-L385)
calls `ElkUtil.resizeNode(root, 84, 64, true, true)` with the old size 0 × 0, so
`heightRatio = 64 / 0 = Infinity` and `y = 0 * Infinity = NaN`. The `fixed` algorithm does the
same call in
[`FixedLayoutProvider`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/FixedLayoutProvider.java#L146).

[`LGraphUtil.resizeNode`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L95-L96)
has the same division (called by `HierarchicalNodeResizingProcessor` for compound nodes with
`INCLUDE_CHILDREN`). In our tests with unsized compound nodes that have ports, a later step
placed the ports again, so the final output was finite.

The label code of `ElkUtil.resizeNode`
([L317-L335](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/ElkUtil.java#L317-L335))
also divides by the old size. In our tests the comparisons with `NaN` and `Infinity` were false,
so labels did not move and stayed finite (a root label and a port label were checked).

## Possible fix

Keep the ports where they are when the old size is 0, in both methods:

```java
// ElkUtil.resizeNode
double widthRatio = oldSize.x == 0 ? 1 : newSize.x / oldSize.x;
double heightRatio = oldSize.y == 0 ? 1 : newSize.y / oldSize.y;
...
if (moveLabels && oldSize.x != 0 && oldSize.y != 0) {

// LGraphUtil.resizeNode
float widthRatio = oldSize.x == 0 ? 1 : (float) (newSize.x / oldSize.x);
float heightRatio = oldSize.y == 0 ? 1 : (float) (newSize.y / oldSize.y);
...
if (moveLabels && oldSize.x != 0 && oldSize.y != 0) {
```

We built ELK 0.12.2 with this change (and two unrelated patches that these graphs do not reach).
The three graphs above then put `p` at (0, 0), and the sized control did not change. The label condition is not needed for the `NaN`; we added it
because the label code divides by the same size.

## Notes

- elk-rs (Rust port) puts `p` at (0, 0) in all three graphs.
- We did not find an existing issue for this (searched for "NaN", "port NaN", "resizeNode").
