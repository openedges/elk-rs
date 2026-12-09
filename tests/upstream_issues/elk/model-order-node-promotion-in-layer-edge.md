<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: model-order-node-promotion-in-layer-edge, model-order-node-promotion-in-layer-edge_label, model-order-node-promotion-in-layer-edge_forward_edges
priority: medium
-->

# Layered: model order node promotion does not settle for an edge against the model order and puts both nodes into one layer

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, node promotion (`MODEL_ORDER_LEFT_TO_RIGHT`)

## Summary

With `elk.layered.layering.nodePromotion.strategy: MODEL_ORDER_LEFT_TO_RIGHT`, a node is promoted to the next
layer when that layer holds a node that comes earlier in the model order, and its successors in the same
layer are pushed one layer further. For an edge from a later node to an earlier node of the model order, each
pass promotes both nodes again, so the promotion never reaches a state without change. It stops only because
two layer indices are compared as `Integer` objects with `==`, which fails for values above 127. At that
point both nodes are in one layer, connected by an edge inside the layer. The layout then draws the edge
through a node, or fails in the crossing counter.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.nodePromotion.strategy": "MODEL_ORDER_LEFT_TO_RIGHT"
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
      "id": "e1",
      "sources": [
        "b"
      ],
      "targets": [
        "a"
      ]
    }
  ]
}
```

The edge `b -> a` runs against the model order (`a` comes first).

With an edge label (case `model-order-node-promotion-in-layer-edge_label`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.nodePromotion.strategy": "MODEL_ORDER_LEFT_TO_RIGHT"
  },
  "children": [
    {
      "id": "n1",
      "width": 30,
      "height": 30
    },
    {
      "id": "n3",
      "width": 30,
      "height": 30
    },
    {
      "id": "n7",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e3",
      "sources": [
        "n3"
      ],
      "targets": [
        "n7"
      ],
      "labels": [
        {
          "id": "e3l0",
          "text": "x",
          "width": 18,
          "height": 10,
          "layoutOptions": {
            "elk.edgeLabels.placement": "CENTER"
          }
        }
      ]
    },
    {
      "id": "e11",
      "sources": [
        "n7"
      ],
      "targets": [
        "n1"
      ]
    }
  ]
}
```

## Actual result

First graph, ELK Java 0.12.2 and elkjs 0.12.2 (same output): `a` and `b` are in one layer (`a` at (12, 12),
`b` at (12, 62)). `e1` runs from (42, 77) via (52, 77) and (52, 27) to (12, 27), the west side of `a`, so
its last segment crosses `a`. A trace of the layering shows `b` in layer 0 and `a` in layer 1 after
`NetworkSimplexLayerer`, and one layer with index 128 that holds both nodes after `NodePromotion`.

Second graph, ELK Java 0.12.2:

```
java.lang.ArrayIndexOutOfBoundsException: Index 2 out of bounds for length 2
    at org.eclipse.elk.alg.layered.p3order.counting.BinaryIndexedTree.rank(BinaryIndexedTree.java:72)
    at org.eclipse.elk.alg.layered.p3order.counting.CrossingsCounter.countInLayerCrossingsOnPorts(CrossingsCounter.java:397)
    at org.eclipse.elk.alg.layered.p3order.counting.CrossingsCounter.countInLayerCrossingsOnSide(CrossingsCounter.java:187)
    at org.eclipse.elk.alg.layered.p3order.counting.AllCrossingsCounter.countAllCrossings(AllCrossingsCounter.java:66)
```

elkjs 0.12.2 lays the second graph out without an error.

## Expected result

The promotion finishes after a few passes, and `b` and `a` stay in different layers, as without node
promotion. When all edges follow the model order (`model-order-node-promotion-in-layer-edge_forward_edges`,
`a -> b -> c`), all three engines lay the graph out normally.

## Cause

`modelOrderNodePromotion` repeats its passes while a pass changes something ([`NodePromotion.java` L385-L513](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L385-L513)). In the first
graph the layering puts `b` (model order 1) before `a` (model order 0). Each pass promotes `b` into the layer
of `a`, and `promoteNodeByModelOrder` then promotes `a` because it now shares the layer with its predecessor
([`NodePromotion.java` L522-L546](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L522-L546)). The next pass finds the same situation one layer further.

The check at [`NodePromotion.java` L541](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L541) is `biLayerMap.getKey(nextNode) == biLayerMap.getKey(node)`. `getKey` returns an
`Integer`, so `==` compares references, which are the same only for cached values from -128 to 127. At layer
128 the check fails, `a` is not promoted, and the loop stops with both nodes in one layer. With
`java.util.Objects.equals` at line 541 (a local patch), the layout of the first graph did not finish within
20 seconds.

## Possible fix

1. Compare the layer indices as values (`Objects.equals` or `intValue()`) at line 541.
2. Make the promotion settle for edges against the model order, for example by not promoting a node into the
   layer of one of its successors, or by promoting each node at most once per pass. I did not test a patch
   for this part.

## Notes

- Related: `model-order-node-promotion-no-edge` (a crash of the same strategy with label layers).
- The test fixture `node_promotion_in_layer_edge_crossing_counter` of elk-rs reduces to the second graph.
- elk-rs 0.12.7 gives the same layout as ELK Java for the first graph and stops with an
  `UnsupportedGraphException` from the crossing counter for the second graph.
