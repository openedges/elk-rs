<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: model-order-node-promotion-no-edge_ltr, model-order-node-promotion-no-edge_ltr_no_label, model-order-node-promotion-no-edge_rtl, model-order-node-promotion-no-edge_rtl_no_label
priority: medium
-->

# Layered: model order node promotion fails with NoSuchElementException when a label layer follows a node without outgoing edges

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, node promotion (`MODEL_ORDER_LEFT_TO_RIGHT`, `MODEL_ORDER_RIGHT_TO_LEFT`)

## Summary

With `elk.layered.layering.nodePromotion.strategy: MODEL_ORDER_LEFT_TO_RIGHT`, the node promotion checks
whether a node can be moved through a following layer that holds only edge label dummies. For this check it
takes the first outgoing edge of the node. A node without outgoing edges (a sink) has none, and the layout
fails with `java.util.NoSuchElementException`. `MODEL_ORDER_RIGHT_TO_LEFT` fails the same way for a node
without incoming edges.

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
    },
    {
      "id": "c",
      "width": 30,
      "height": 30
    },
    {
      "id": "x",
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
    },
    {
      "id": "e2",
      "sources": [
        "b"
      ],
      "targets": [
        "c"
      ],
      "labels": [
        {
          "id": "e2l",
          "text": "x",
          "width": 10,
          "height": 10,
          "layoutOptions": {
            "elk.edgeLabels.placement": "CENTER"
          }
        }
      ]
    },
    {
      "id": "e3",
      "sources": [
        "a"
      ],
      "targets": [
        "x"
      ]
    }
  ]
}
```

`b -> c` has a center label, so the layering has a layer with only the label dummy between `b` and `c`.
`x` is a sink in the layer of `b`.

For `MODEL_ORDER_RIGHT_TO_LEFT` (case `model-order-node-promotion-no-edge_rtl`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.nodePromotion.strategy": "MODEL_ORDER_RIGHT_TO_LEFT"
  },
  "children": [
    {
      "id": "x",
      "width": 30,
      "height": 30
    },
    {
      "id": "a",
      "width": 30,
      "height": 30
    },
    {
      "id": "b",
      "width": 30,
      "height": 30
    },
    {
      "id": "c",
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
      ],
      "labels": [
        {
          "id": "e1l",
          "text": "x",
          "width": 10,
          "height": 10,
          "layoutOptions": {
            "elk.edgeLabels.placement": "CENTER"
          }
        }
      ]
    },
    {
      "id": "e2",
      "sources": [
        "b"
      ],
      "targets": [
        "c"
      ]
    },
    {
      "id": "e3",
      "sources": [
        "x"
      ],
      "targets": [
        "c"
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2, left to right:

```
java.util.NoSuchElementException
    at com.google.common.collect.Iterators$ConcatenatedIterator.next(Iterators.java:1435)
    at org.eclipse.elk.alg.layered.intermediate.NodePromotion.modelOrderNodePromotion(NodePromotion.java:485)
    at org.eclipse.elk.alg.layered.intermediate.NodePromotion.process(NodePromotion.java:245)
```

Right to left: the same exception at `NodePromotion.java:487` (from `process` at line 248).

elkjs 0.12.2: the layout fails with `java.util.NoSuchElementException` in both cases.

## Expected result

The layout succeeds. Without the label (`model-order-node-promotion-no-edge_ltr_no_label`,
`model-order-node-promotion-no-edge_rtl_no_label`) all three engines lay the graphs out.

## Cause

`modelOrderNodePromotion` starts with `promoteThroughDummyLayer = true` ([`NodePromotion.java` L430](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L430)) and keeps it when the
next layer holds only label dummies that are not connected to the current node ([`NodePromotion.java` L443-L477](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L443-L477)). It then decides whether the node can move through the
label layer from the first outgoing edge of the node (left to right) or its first incoming edge (right to
left), with `node.getOutgoingEdges().iterator().next()` and `node.getIncomingEdges().iterator().next()`
([`NodePromotion.java` L480-L494](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L480-L494)). In the first graph `x` has no outgoing edge; in the second graph `x` has no incoming
edge.

## Possible fix

Do not promote a node through a label layer when it has no edge in the promotion direction, for example:

```java
Iterator<LEdge> edges = leftToRight ? node.getOutgoingEdges().iterator() : node.getIncomingEdges().iterator();
if (!edges.hasNext()) {
    promoteThroughDummyLayer = false;
} else {
    ... // the existing check with edges.next()
}
```

I did not test this patch.

## Notes

- The label dummy itself is read the same way at [`NodePromotion.java` L455](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L455), [`NodePromotion.java` L458](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L458), [`NodePromotion.java` L466](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L466) and [`NodePromotion.java` L469](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L469); I did not find a
  graph where those calls fail.
- Related: the model order node promotion also does not finish for an edge against the model order; see the
  separate draft `model-order-node-promotion-in-layer-edge`.
- elk-rs 0.12.7 stops with an `UnsupportedGraphException` ("The model order node promotion needs an edge that
  a node does not have.") instead of the `NoSuchElementException`.
