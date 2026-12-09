<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: median-heuristic-include-children, median-heuristic-include-children_no_port, median-heuristic-include-children_barycenter
priority: low
-->

# Layered: MEDIAN_LAYER_SWEEP with INCLUDE_CHILDREN fails with a NullPointerException in MedianHeuristic.calculateMedians

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, crossing minimization (`MEDIAN_LAYER_SWEEP`), hierarchy handling

## Summary

With `elk.hierarchyHandling: INCLUDE_CHILDREN` and `elk.layered.crossingMinimization.strategy:
MEDIAN_LAYER_SWEEP`, the layout of a compound node fails when the sweep in the nested graph starts at a layer
of external port dummies. That layer is sorted by port position and gets no weights; the median heuristic
then reads the missing weight of a dummy and fails with a `NullPointerException`.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.hierarchyHandling": "INCLUDE_CHILDREN",
    "elk.layered.crossingMinimization.strategy": "MEDIAN_LAYER_SWEEP"
  },
  "children": [
    {
      "id": "c",
      "children": [
        {
          "id": "a",
          "width": 30,
          "height": 30
        }
      ],
      "ports": [
        {
          "id": "p",
          "width": 5,
          "height": 5
        }
      ],
      "layoutOptions": {
        "elk.layered.crossingMinimization.strategy": "MEDIAN_LAYER_SWEEP"
      }
    },
    {
      "id": "b",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e1",
      "sources": [
        "a"
      ],
      "targets": [
        "b"
      ]
    }
  ]
}
```

The compound node `c` has a port `p` without edges; the edge `a -> b` leaves `c` through a hierarchical port.
The strategy is set on the root and on `c`, as the layer sweep requires for hierarchy-aware processing.

## Actual result

ELK Java 0.12.2:

```
java.lang.NullPointerException: Cannot invoke "java.lang.Double.doubleValue()" because the return value of "org.eclipse.elk.alg.layered.graph.LNode.getProperty(org.eclipse.elk.graph.properties.IProperty)" is null
    at org.eclipse.elk.alg.layered.p3order.MedianHeuristic.calculateMedians(MedianHeuristic.java:158)
    at org.eclipse.elk.alg.layered.p3order.MedianHeuristic.minimizeCrossings(MedianHeuristic.java:96)
    at org.eclipse.elk.alg.layered.p3order.LayerSweepCrossingMinimizer.sweepReducingCrossings(LayerSweepCrossingMinimizer.java:460)
    at org.eclipse.elk.alg.layered.p3order.LayerSweepCrossingMinimizer.sweepInHierarchicalNode(LayerSweepCrossingMinimizer.java:497)
```

elkjs 0.12.2: the layout fails with `java.lang.NullPointerException`.

## Expected result

The layout succeeds. Without the unused port (`median-heuristic-include-children_no_port`) or with the default
`LAYER_SWEEP` (`median-heuristic-include-children_barycenter`), all three engines lay the graph out.

## Cause

`sweepInHierarchicalNode` calls `setFirstLayerOrder`, which gives every node of the first layer a `WEIGHT`,
only when the first layer does not start with an external port dummy. Otherwise it sorts that layer by port
positions and gives no weights ([`LayerSweepCrossingMinimizer.java` L482-L502](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L482-L502), lines 490-494). `MedianHeuristic.minimizeCrossings` then
computes the medians of the next layer from the weights of the reference layer
([`MedianHeuristic.java` L93-L106](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/MedianHeuristic.java#L93-L106)), and `calculateMedians` unboxes the `WEIGHT` of a connected node without a check
([`MedianHeuristic.java` L158](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/MedianHeuristic.java#L158)). A debug print in a local copy of `calculateMedians` showed that the median node is
`n(external_port)_0`, a dummy of the first layer, and has no `WEIGHT`.

## Possible fix

Give the nodes of the reference layer a weight when they have none, for example at the start of
`MedianHeuristic.minimizeCrossings`:

```java
int referenceIndex = forwardSweep ? freeLayerIndex - 1 : freeLayerIndex + 1;
for (int i = 0; i < order[referenceIndex].length; i++) {
    LNode n = order[referenceIndex][i];
    if (!n.hasProperty(InternalProperties.WEIGHT)) {
        n.setProperty(InternalProperties.WEIGHT, (double) (i + 1));
    }
}
```

With this change (a local patch), the graph above and the elk-rs fixture `median_layer_sweep_include_children`
lay out. Weights from an earlier sweep stay on nodes that have one; a complete fix should set the weights of
the port dummy layer whenever `sweepInHierarchicalNode` sorts it by port positions.

## Notes

- Two more things in `MedianHeuristic` that I did not turn into a failing graph:
  `calculateMedians` starts with `minWeight = Double.MIN_VALUE` and `maxWeight = Double.MAX_VALUE`
  ([`MedianHeuristic.java` L118-L119](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/MedianHeuristic.java#L118-L119)), so `maxWeight` stays `Double.MAX_VALUE` and nodes without connections in the reference
  layer get the weight `Double.MAX_VALUE / 2`, not the average that the comment at line 165 describes.
  `weightComparator` returns 1 when the first node has no weight, also when the second has none
  ([`MedianHeuristic.java` L186-L208](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/MedianHeuristic.java#L186-L208)), so it is not antisymmetric for two nodes without weights.
- I did not find out why the graph without the unused port does not fail.
- elk-rs 0.12.7 stops with an `UnsupportedGraphException` ("The median heuristic found a node without a
  weight.").
