<!--
upstream: kieler/elkjs
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: gwt-float-rounding_layer_spacing, gwt-float-rounding_layer_spacing_plus_1e-7, gwt-float-rounding_layer_width, gwt-float-rounding_component_rows, gwt-float-rounding_corpus_adaptive_beam
priority: low
-->
# elkjs does not round ELK's `float` values: layer positions, graph widths and component rows differ from ELK Java

**Version:** elkjs 0.12.2 (ELK 0.12.2) · **Area:** layered `OrthogonalEdgeRouter`; component placement of layered, force and mrtree

## Summary

ELK computes a few coordinates in Java `float`. The GWT build of elkjs keeps them as JavaScript
numbers (doubles) without rounding them to `float`, so elkjs gives another layout than ELK Java
whenever such a value is not exactly a `float`:

1. The x position of every layer and the width of a layered graph (`float xpos` in
   `OrthogonalEdgeRouter`, the default edge routing). Coordinates differ in the last digits
   (up to 2.3e-5 in the model below).
2. The maximum row width of connected components (`(float) Math.sqrt(totalArea)`). When a component
   just fits into a row in Java, elkjs puts it into the next row: the layout changes completely.

This is the cause of the only 3 of the 550 `realworld` JSON models of elk-models where elkjs 0.12.2
differs from ELK Java 0.12.2 (the 3 files are copies of one graph). With these values computed as `double`, ELK
Java gives exactly the elkjs result for all graphs below.

## Steps to reproduce

Lay out with `new ELK().layout(graph)` of elkjs 0.12.2 (or the JSON editor of elk-live), and with ELK
Java (`ElkGraphJson.forGraph(json).toElk()`, `RecursiveGraphLayoutEngine`).

Layer positions (`gwt-float-rounding_layer_spacing`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.spacing.nodeNodeBetweenLayers": "20.1"
  },
  "children": [
    { "id": "a", "width": 30, "height": 30 },
    { "id": "b", "width": 30, "height": 30 }
  ],
  "edges": [ { "id": "e", "sources": ["a"], "targets": ["b"] } ]
}
```

`gwt-float-rounding_layer_spacing_plus_1e-7` is the same graph with the spacing `"20.1000001"`.

Component rows (`gwt-float-rounding_component_rows`):

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "children": [
    { "id": "a", "width": 200, "height": 200 },
    { "id": "b", "width": 200, "height": 200 },
    { "id": "c", "width": 206.6098127, "height": 200 },
    { "id": "d", "width": 200, "height": 210 }
  ],
  "edges": []
}
```

Model of elk-models (`gwt-float-rounding_corpus_adaptive_beam`, 15 nodes, 18 edges):
`realworld/ptolemy/flattened/pthales_AdaptiveBeamSyntactic.json`; the files
`pthales_adaptivebeamforming_AdaptiveBeamForming.json` and `syntactic_AdaptiveBeamSyntactic.json`
of the same directory have the same bytes.

## Actual result

| Graph | ELK Java 0.12.2 | elkjs 0.12.2 |
|---|---|---|
| layer spacing `20.1` | `b.x` = 62.099998474121094, graph width 104.0999984741211 | `b.x` = 62.1, width 104.1 |
| layer spacing `20.1000001` | same output as with `20.1` | `b.x` = 62.1000001, width 104.1000001 |
| component rows | one row: `a` (12, 12), `b` (232, 12), `c` (452, 12); `d` (12, 232); width 670.6098175048828 | `c` in the second row: `c` (12, 232), `d` (238.6098127, 232); width 450.6098127 |
| `pthales_AdaptiveBeamSyntactic.json` | e.g. `N1.x` = 926.4166259765625, width 1181.4166259765625 | `N1.x` = 926.4166030883789, width 1181.416603088379 (67 x values and widths differ, at most by 2.29e-5) |

In Java, a 1e-7 change of the spacing does not change the layout (the sum is rounded to `float`);
in elkjs it does. Java's layer distance is also not the spacing: in `gwt-float-rounding_layer_width`
(the first graph without the spacing option, so the default 20, and with `a.width` 1000.1), the
edge starts at x = 1012.1 and ends at `b.x` = 1032.0999755859375 (19.9999755859375 instead of 20), graph width
1074.0999755859375. elkjs gives 1032.1 and 1074.1.

Of the 550 JSON models in `realworld` of elk-models (commit ac5af2ba), elkjs 0.12.2 and ELK Java
0.12.2 lay out 547 the same (all coordinates within 1e-6, no errors); the other 3 are the copies
of the graph above.

## Expected result

elkjs gives the layout of ELK Java.

## Cause

- `OrthogonalEdgeRouter.process` accumulates the layer positions in a `float` and sets the graph
  width from it:
  https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L231
  (`float xpos = 0.0f;`; the compound assignments at
  [L252](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L252),
  [L281](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L281) and
  [L284](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L284)
  round each sum to `float`;
  [L292](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L292)
  sets the width).
- The row width of the components is rounded to `float` in
  [SimpleRowGraphPlacer.java#L77](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/components/SimpleRowGraphPlacer.java#L77),
  [ComponentGroupGraphPlacer.java#L376](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/components/ComponentGroupGraphPlacer.java#L376),
  [force ComponentsProcessor.java#L222](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/ComponentsProcessor.java#L222) and
  [mrtree ComponentsProcessor.java#L220](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/ComponentsProcessor.java#L220).
- GWT drops the rounding. In `lib/elk-worker.js` of elkjs 0.12.2 the router is
  `xpos = 0; ... xpos += leftLayer.size_0.x_0; ... layeredGraph.size_0.x_0 = xpos;` (lines
  58225–58255), and `SimpleRowGraphPlacer` is
  `maxRowWidth = $wnd.Math.max(maxRowWidth, $wnd.Math.sqrt(totalArea) * ...)` (line 31211), without
  a cast.
- Check: with `double xpos` in `OrthogonalEdgeRouter`, unmodified ELK Java gives the elkjs output
  for the layer spacing graphs and the elk-models graph (0 differences). With the cast in
  `SimpleRowGraphPlacer` removed as well, it also gives the elkjs output for the component rows.

## Possible fix

Compute these values as `double` in ELK; elkjs then gives the Java result without a change of its
own:

```java
// OrthogonalEdgeRouter.process
double xpos = 0.0;
```

and remove the `(float)` casts in the four component placers listed above. Java layouts in which
all layer widths and spacings are integers below 2^24 stay the same (such sums are exact in
`float`). With these five changes, ELK Java laid out the 550 `realworld` JSON models of
elk-models bit for bit as before except the 3 copies of the graph above. The alternative, rounding
with `Math.fround` in a patched copy of these files for the elkjs build, keeps two code bases.

ELK has more `float` values (the port ranks and barycenters of `AbstractBarycenterPortDistributor`,
`NodeRelativePortDistributor` and `LayerTotalPortDistributor`, `LGraphUtil.resizeNode`,
`HyperEdgeSegment.insertSorted`); no graph was searched for them.

## Notes

- Searched the issues of kieler/elkjs and eclipse-elk/elk for "float", "rounding" and "precision":
  no report. The layout comparison of the branch `uru/teavmWasm`
  (`test/smoke/compare-layouts.js`) uses an epsilon of 1e-4, which hides differences of this size.
- elk-rs rounds these values to `float` like ELK Java.
