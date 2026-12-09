<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: model-order-layerer-label-dummy_bf_first_separate, model-order-layerer-label-dummy_df_first_separate, model-order-layerer-label-dummy_bf_last_separate, model-order-layerer-label-dummy_bf_last_separate_no_label, model-order-layerer-label-dummy_bf_last_separate_model_order, model-order-layerer-label-dummy_bf_back_edge, model-order-layerer-label-dummy_bf_back_edge_no_label, model-order-layerer-label-dummy_bf_back_edge_promotion
priority: medium
-->

# Layered: BF/DF model order layering loses edge label dummies (FIRST_SEPARATE/LAST_SEPARATE nodes, edges against the model order)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, layering (`BF_MODEL_ORDER`, `DF_MODEL_ORDER`), edge labels

## Summary

`BF_MODEL_ORDER` and `DF_MODEL_ORDER` place the dummy node of a center edge label together with the node that
the labeled edge enters, and they expect the dummy to have an incoming edge. Both assumptions fail in three
situations, and the layout then fails in the layerer or in a later phase:

1. The labeled edge leaves a node with `layerConstraint: FIRST_SEPARATE`. `LayerConstraintPreprocessor` hides
   that node and disconnects its edges, so the label dummy has no incoming edge: `NoSuchElementException` in
   the layerer.
2. The labeled edge enters a node with `layerConstraint: LAST_SEPARATE`. The hidden node is not layered by the
   BF/DF layerer, so the label dummy never gets a layer and stays in the graph without one:
   `NullPointerException` in crossing minimization or in `SortByInputModelProcessor`.
3. The labeled edge runs against the model order under the default cycle breaker. This is the case of #1218,
   but the label dummy gets no layer, and the check that #1218 added skips edges into nodes without a layer,
   so the layout fails with a `NullPointerException` instead of the `UnsupportedGraphException` of #1218.
   With node promotion `NIKOLOV` it does not finish.

All graphs below lay out without the label.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

Case 1 (`model-order-layerer-label-dummy_bf_first_separate`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.strategy": "BF_MODEL_ORDER",
    "elk.layered.cycleBreaking.strategy": "MODEL_ORDER"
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
      "id": "f",
      "width": 30,
      "height": 30,
      "layoutOptions": {
        "elk.layered.layering.layerConstraint": "FIRST_SEPARATE"
      }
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
        "f"
      ],
      "targets": [
        "b"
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
    }
  ]
}
```

Case 2 (`model-order-layerer-label-dummy_bf_last_separate`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.strategy": "BF_MODEL_ORDER",
    "elk.layered.cycleBreaking.strategy": "MODEL_ORDER"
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
      "id": "l",
      "width": 30,
      "height": 30,
      "layoutOptions": {
        "elk.layered.layering.layerConstraint": "LAST_SEPARATE"
      }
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
        "a"
      ],
      "targets": [
        "l"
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
    }
  ]
}
```

Case 3 (`model-order-layerer-label-dummy_bf_back_edge`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.strategy": "BF_MODEL_ORDER"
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
    }
  ]
}
```

## Actual result

ELK Java 0.12.2:

| Case | Result |
|---|---|
| 1, BF | `java.util.NoSuchElementException` at `BreadthFirstModelOrderLayerer.process(BreadthFirstModelOrderLayerer.java:104)` |
| 1, DF (`..._df_first_separate`) | `java.util.NoSuchElementException` at `DepthFirstModelOrderLayerer.isConnectedToCurrentLayer(DepthFirstModelOrderLayerer.java:273)` |
| 2 | `NullPointerException` at `BetweenLayerEdgeTwoNodeCrossingsCounter$AdjacencyList.addAdjacencyOf(BetweenLayerEdgeTwoNodeCrossingsCounter.java:283)` |
| 2 with `considerModelOrder.strategy: NODES_AND_EDGES` (`..._bf_last_separate_model_order`) | `NullPointerException: Cannot read field "id" because the return value of "...LNode.getLayer()" is null` at `ModelOrderNodeComparator.compare(ModelOrderNodeComparator.java:149)` |
| 3 | `NullPointerException` at `BetweenLayerEdgeTwoNodeCrossingsCounter$AdjacencyList.addAdjacencyOf(BetweenLayerEdgeTwoNodeCrossingsCounter.java:283)` |
| 3 with `nodePromotion.strategy: NIKOLOV` (`..._bf_back_edge_promotion`) | no result after 30 seconds; a thread dump shows `NodePromotion.promotionMagic` |

elkjs 0.12.2: case 1 fails with `java.util.NoSuchElementException`; cases 2 and 3 fail with
`Cannot read properties of null (reading 'a')` (case 2 with model order: `Cannot read properties of undefined
(reading 'p')`); case 3 with `NIKOLOV` does not finish within 30 seconds.

A trace after `BreadthFirstModelOrderLayerer` shows the label dummy of cases 2 and 3 in no layer, while its
edge from `a` (case 2) or `b` (case 3) still exists.

## Expected result

The layout succeeds, or fails with a clear `UnsupportedGraphException` like the graph of case 3 without the
label (`model-order-layerer-label-dummy_bf_back_edge_no_label`), which gives "The BF model order layer
assigner placed the edge from n_root.b to n_root.a in the same or an earlier layer. ...". Without the label,
case 2 (`model-order-layerer-label-dummy_bf_last_separate_no_label`) lays out on all three engines.

## Cause

- `LayerConstraintPreprocessor.hide` removes nodes with `FIRST_SEPARATE`/`LAST_SEPARATE` before layering and
  sets the target (outgoing edge) or source (incoming edge) of their edges to `null`
  ([`LayerConstraintPreprocessor.java` L104-L129](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/LayerConstraintPreprocessor.java#L104-L129)). An edge from a hidden node into a label dummy loses its target, so the dummy has no
  incoming edge.
- BF reads the predecessor of a label dummy with `getIncomingEdges().iterator().next()` without a check
  ([`BreadthFirstModelOrderLayerer.java` L100-L110](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/BreadthFirstModelOrderLayerer.java#L100-L110)); DF does the same at [`DepthFirstModelOrderLayerer.java` L270-L274](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/DepthFirstModelOrderLayerer.java#L270-L274), while the branch above it checks `hasNext()`.
- BF assigns a label dummy to a layer only when it places the node that the labeled edge enters
  ([`BreadthFirstModelOrderLayerer.java` L111-L118](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/BreadthFirstModelOrderLayerer.java#L111-L118)); DF does the same at [`DepthFirstModelOrderLayerer.java` L152-L157](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/DepthFirstModelOrderLayerer.java#L152-L157). When that node is hidden (case 2) or was placed
  before the source of the edge (case 3), the dummy gets no layer. BF then clears the list of unlayered nodes
  ([`BreadthFirstModelOrderLayerer.java` L123-L124](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/BreadthFirstModelOrderLayerer.java#L123-L124)), so the dummy stays in the graph without a layer.
- `checkEdgesPointToLaterLayers`, added for #1218, skips targets without a layer ([`BreadthFirstModelOrderLayerer.java` L150-L165](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/BreadthFirstModelOrderLayerer.java#L150-L165)), so case 3
  is not reported.

## Possible fix

- Treat a label dummy without an incoming edge like the hidden edge it belongs to: place it next to the node
  that the edge enters (case 1), or skip it in the predecessor check.
- After layering, place every label dummy that has no layer: in the layer between its source and its target,
  or in a new layer next to its source when the target is hidden (case 2).
- In `checkEdgesPointToLaterLayers`, follow a label dummy to the node behind it, or report an edge into a node
  without a layer.

I did not test a patch.

## Notes

- Related: #1218 (closed; fixed the same back edge without a label). The labeled variant (case 3) still fails
  in 0.12.2. #1240 (closed) was another model order crash with a different cause.
- The elk-rs test fixtures `bf_model_order_layerer_label_dummy`, `df_model_order_layerer_label_dummy` and
  `model_order_node_comparator_first_separate_node` are larger graphs of the same kind: a labeled edge at a
  `FIRST_SEPARATE` or `LAST_SEPARATE` node (in two of them the edge enters the `FIRST_SEPARATE` node).
- elk-rs 0.12.7 stops each case with an `UnsupportedGraphException` that names the missing edge or layer
  (case 3 with `NIKOLOV` included).
