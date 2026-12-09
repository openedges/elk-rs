<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: assertion-failures-bk-threshold, assertion-failures-bk-threshold_above, assertion-failures-bk-threshold_no_ea, assertion-failures-bk-threshold_node_spacing_10
priority: low
-->

# Layered: BKNodePlacer threshold assertions fail when spacing.nodeNode is smaller than spacing.edgeNode

**Version:** ELK 0.12.2 · **Area:** layered, node placement (`BRANDES_KOEPF`)

## Summary

With Java assertions enabled (`-ea`), `BKNodePlacer` fails with an `AssertionError` in
`ThresholdStrategy$SimpleThresholdStrategy.process` for some graphs whose `elk.spacing.nodeNode` is smaller
than `elk.spacing.edgeNode` (10 by default). The compactor separates blocks of different classes by the node
spacing, while the threshold step expects the spacing for the node types (the edge-node spacing between a
node and a long edge dummy). Without `-ea` the same graphs lay out.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`. Run the JVM with `-ea`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.spacing.nodeNode": 0
  },
  "children": [
    {
      "id": "n0",
      "width": 30,
      "height": 30
    },
    {
      "id": "n1",
      "width": 30,
      "height": 30
    },
    {
      "id": "n2",
      "width": 30,
      "height": 30
    },
    {
      "id": "n3",
      "width": 30,
      "height": 30
    },
    {
      "id": "n5",
      "width": 30,
      "height": 30
    },
    {
      "id": "n6",
      "width": 30,
      "height": 30
    },
    {
      "id": "n8",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e2",
      "sources": [
        "n3"
      ],
      "targets": [
        "n5"
      ]
    },
    {
      "id": "e4",
      "sources": [
        "n5"
      ],
      "targets": [
        "n1"
      ]
    },
    {
      "id": "e5",
      "sources": [
        "n0"
      ],
      "targets": [
        "n6"
      ]
    },
    {
      "id": "e6",
      "sources": [
        "n5"
      ],
      "targets": [
        "n2"
      ]
    },
    {
      "id": "e8",
      "sources": [
        "n5"
      ],
      "targets": [
        "n0"
      ]
    },
    {
      "id": "e9",
      "sources": [
        "n5"
      ],
      "targets": [
        "n8"
      ]
    },
    {
      "id": "e12",
      "sources": [
        "n0"
      ],
      "targets": [
        "n3"
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2 with `-ea`:

```
java.lang.AssertionError
    at org.eclipse.elk.alg.layered.p4nodes.bk.ThresholdStrategy$SimpleThresholdStrategy.process(ThresholdStrategy.java:403)
```

The graph of case `assertion-failures-bk-threshold_above` (`spacing.nodeNode: 1`, two edge labels) fails the
same way at line 395. Without `-ea` (`assertion-failures-bk-threshold_no_ea`) the layout succeeds, and in the
output no node or edge is closer to a node than the configured spacings. elkjs 0.12.2 has no assertions and
lays the graphs out. A random search over 5,500 small graphs found 19 such failures, all with
`spacing.nodeNode` of 0, 0.5, 1 or 5.

## Expected result

The layout succeeds with `-ea`. With `spacing.nodeNode: 10`
(`assertion-failures-bk-threshold_node_spacing_10`) it does.

## Cause

`ThresholdStrategy.process` asks how far a block can move up or down (`checkSpaceAbove`/`checkSpaceBelow`) and
asserts that the answer is not negative ([`ThresholdStrategy.java` L372-L409](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/bk/ThresholdStrategy.java#L372-L409), lines 395 and 403). Both checks require the
spacing for the two node types between a block node and its neighbor ([`BKAlignedLayout.java` L202](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/bk/BKAlignedLayout.java#L202), [`BKAlignedLayout.java` L240](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/bk/BKAlignedLayout.java#L240)); between a
normal node and a long edge dummy that is `spacing.edgeNode`.

`BKCompactor.placeBlock` uses the same type spacing for two blocks of one class ([`BKCompactor.java` L226](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/bk/BKCompactor.java#L226)) but
`spacing.nodeNode` for two blocks of different classes ([`BKCompactor.java` L273](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/bk/BKCompactor.java#L273)). When `spacing.nodeNode` is smaller than
`spacing.edgeNode`, a node and a long edge dummy of different classes can end up closer than the checks
require. A debug print in a local copy of `ThresholdStrategy` shows this for the graph above: in the
alignment DOWN/LEFT, the block of `n6` (bottom at y 40) lies directly on a long edge dummy (top at y 40), and
`checkSpaceBelow` returns -10. Without `-ea`, `shiftBlock` then moves the block 10 away from the dummy.

## Possible fix

Use the type spacing for blocks of different classes as well, at `BKCompactor.java` line 273:

```java
double spacing = spacings.getVerticalSpacing(currentNode, neighbor);
```

With this change (a local patch), the graph above, the second case and three more graphs from the random
search lay out with `-ea`. It also changes the spacing between classes in other graphs (for example between
two long edge dummies, which get `spacing.edgeEdge` instead of `spacing.nodeNode`), so layouts change. If that
is not wanted, the assertions at lines 395 and 403 do not hold for these inputs and could be removed.

## Notes

- I found no final layout where this leaves a node too close to an edge; the threshold step moves the block
  back. The defect shows only as the failing assertions.
- elk-rs 0.12.7 lays these graphs out (its release build has no such assertion).
