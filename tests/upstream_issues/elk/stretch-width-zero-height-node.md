<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: stretch-width-zero-height-node, stretch-width-zero-height-node_unsized, stretch-width-zero-height-node_no_edge
priority: medium
-->
# Layered: `STRETCH_WIDTH` layering never finishes when a node with an edge has height 0

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `StretchWidthLayerer`

## Summary

With `elk.layered.layering.strategy: STRETCH_WIDTH`, a graph that contains a node of height 0
(for `elk.direction: DOWN`/`UP`: width 0) and at least one edge can make the layout run forever.
A node in the JSON format without `width` and `height` has size 0, so a graph with one unsized
node is enough. `StretchWidthLayerer` divides the node sizes by the smallest node size before it
clamps that size to 1, so the normalized size of the other nodes becomes `Infinity`. Such a node
never fits into a layer, and the layerer restarts with a wider layer forever.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.strategy": "STRETCH_WIDTH"
  },
  "children": [
    { "id": "z", "width": 30, "height": 0 },
    { "id": "n", "width": 30, "height": 30 }
  ],
  "edges": [{ "id": "e", "sources": ["z"], "targets": ["n"] }]
}
```

The same happens when `z` has no `width` and `height` at all (case
`stretch-width-zero-height-node_unsized`) and when the edge goes the other way (`n` to `z`).

## Actual result

- ELK Java: no result after 30 s. A thread dump after 13 s shows the main thread in the reset
  branch of `StretchWidthLayerer.process` (`StretchWidthLayerer.java:194`).
- elkjs: no result after 30 s.

## Expected result

A layout, as for the same graph without the edge (case `stretch-width-zero-height-node_no_edge`,
which Java and elkjs lay out).

## Cause

[`StretchWidthLayerer.process`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L147-L152)
computes the normalized sizes before it makes the minimum size reasonable:

```java
minMaxNodeSize();                                    // L147: minimumNodeSize = 0
computeNormalizedSize();                             // L149: normSize = size.y / minimumNodeSize
// make sure the values are reasonable
minimumNodeSize = Math.max(1, minimumNodeSize);      // L151: too late for normSize
maximumNodeSize = Math.max(1, maximumNodeSize);
```

[`computeNormalizedSize`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L389)
divides by the unclamped minimum 0: `n` gets `Infinity` (and `z` gets `NaN`). The layerer is
bottom-up and selects `n` first. In
[`conditionGoUp`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L237),
`widthCurrent - ... + Infinity > maxWidth` is always true. Because the current layer is still
empty, the layerer takes the reset branch
([L191-L208](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L191-L208)):
it clears the layers, increments `maxWidth` and starts again, forever.

Without the edge, `z` is selected first, `widthCurrent` becomes `NaN` and every later comparison
is false, so the layout ends. That is why only graphs with edges hang.

## Possible fix

Clamp the minimum before the sizes are normalized, as the comment at
[L130](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L130)
intends:

```java
minMaxNodeSize();
// make sure the values are reasonable
minimumNodeSize = Math.max(1, minimumNodeSize);
maximumNodeSize = Math.max(1, maximumNodeSize);
computeNormalizedSize();
```

We compiled `StretchWidthLayerer` with this change, put it before the ELK 0.12.2 jars on the
classpath, and the three graphs above (edge `z → n`, edge `n → z`, unsized `z`) were laid out.

## Notes

- Control: `stretch-width-zero-height-node_no_edge` (same nodes, no edge) is laid out by Java
  and elkjs.
- elk-rs (Rust port) stops with `UnsupportedGraphException: The stretch width layerer cannot
  place the remaining nodes with any layer width.` for these graphs.
