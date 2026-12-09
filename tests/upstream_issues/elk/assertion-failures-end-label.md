<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: assertion-failures-end-label, assertion-failures-end-label_no_ea, assertion-failures-end-label_sized, assertion-failures-end-label_label_stacking
priority: low
-->

# Layered: assertion in EndLabelPreprocessor fails for end labels without a size (vertical layouts)

**Version:** ELK 0.12.2 · **Area:** layered, end label placement

## Summary

With Java assertions enabled (`-ea`), the layout of an edge with a head or tail label that has no size fails
with an `AssertionError` in `EndLabelPreprocessor.removeLabelOverlaps` when the layout direction is `DOWN` or
`UP` (or when the label is at a north/south port). A label without `width` and `height` is valid JSON input;
the importer gives it the size 0. Without `-ea` the same graph lays out. Eight models of `elk-models`
(`tests/layered/edge_label_placement/`) fail this way.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`. Run the JVM with `-ea`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.direction": "DOWN"
  },
  "children": [
    {
      "id": "a",
      "width": 30,
      "height": 30
    },
    {
      "id": "b",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e",
      "sources": [
        "a"
      ],
      "targets": [
        "b"
      ],
      "labels": [
        {
          "id": "h",
          "text": "h",
          "layoutOptions": {
            "elk.edgeLabels.placement": "HEAD"
          }
        }
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2 with `-ea`:

```
java.lang.AssertionError
    at org.eclipse.elk.alg.layered.intermediate.EndLabelPreprocessor.removeLabelOverlaps(EndLabelPreprocessor.java:377)
    at org.eclipse.elk.alg.layered.intermediate.EndLabelPreprocessor.placeLabels(EndLabelPreprocessor.java:259)
    at org.eclipse.elk.alg.layered.intermediate.EndLabelPreprocessor.processNode(EndLabelPreprocessor.java:107)
```

Without `-ea` (case `assertion-failures-end-label_no_ea`) the layout succeeds. elkjs 0.12.2 has no assertions
and lays the graph out.

These `elk-models` files (commit `ac5af2ba`) fail the same way with `-ea`, converted to JSON as they are
(labels without a size; case `assertion-failures-end-label_label_stacking` is the first one):
`labelStacking_down_down.elkt`, `labelStacking_down_up.elkt`, `labelStacking_up_down.elkt`,
`labelStacking_up_up.elkt`, `northSouthPorts_down_down_01.elkt`, `northSouthPorts_down_down_02.elkt`
(from `placeLabels` line 258), `northSouthPorts_right_down_01.elkt` and `northSouthPorts_right_down_02.elkt`
(from line 261). The `labelStacking` models with `left` and `right` pass.

## Expected result

The layout succeeds with and without `-ea`. With a label of 10 × 10 (`assertion-failures-end-label_sized`) it
succeeds with `-ea`.

## Cause

For vertical layouts, `placeLabels` removes overlaps between the end labels of EAST and WEST ports; for
horizontal layouts, between the end labels of NORTH and SOUTH ports ([`EndLabelPreprocessor.java` L256-L263](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/EndLabelPreprocessor.java#L256-L263)). `removeLabelOverlaps` asserts that every label cell has a positive width and height
before it adds the cell to the overlap remover ([`EndLabelPreprocessor.java` L374-L381](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/EndLabelPreprocessor.java#L374-L381), line 377). The assertion fails for a label
without a size and holds for the same label with a size of 10 × 10. Without `-ea` the overlap removal runs on
the same cells and the layout succeeds.

## Possible fix

Remove the assertion, or skip cells with an empty size:

```java
if (labelCellRect.width > 0 && labelCellRect.height > 0) {
    overlapRemover.addRectangle(labelCellRect);
}
```

I did not test which of the two gives the better layout.

## Notes

- Commit 305a5d44 ("Remove problematic assertion. #599") removed another assertion from this class.
- ELK's build enables assertions for test runs (`build/pom.xml`, `enableAssertions`). I did not check whether
  ELK's own tests load these models with label sizes.
- elk-rs 0.12.7 lays these graphs out.
