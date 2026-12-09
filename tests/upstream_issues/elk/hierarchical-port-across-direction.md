<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: hierarchical-port-across-direction-polyline, hierarchical-port-across-direction-polyline-down, hierarchical-port-across-direction-splines, hierarchical-port-across-direction-polyline-one-edge, hierarchical-port-across-direction-polyline-greedy-switch-off, hierarchical-port-across-direction-orthogonal, hierarchical-port-across-direction-splines-east
priority: medium
-->
# Layered: `POLYLINE` and `SPLINES` fail with a `NullPointerException` for a hierarchical port on a side across the layout direction

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, external port dummies, greedy switch
(`BetweenLayerEdgeTwoNodeCrossingsCounter`), `SplineSegment`

## Summary

A compound node is laid out with `elk.edgeRouting: POLYLINE` or `SPLINES` and
`elk.portConstraints: FIXED_SIDE` (or stricter). One of its ports is on a side across the layout
direction (`NORTH`/`SOUTH` for `RIGHT`/`LEFT`, `EAST`/`WEST` for `DOWN`/`UP`) and has edges to
children of the node. The layout then fails:

- `POLYLINE`: when two nodes of one layer have an edge to the port, the greedy switch crossing
  counter fails.
- `SPLINES`: one incoming edge is enough; `SplineSegment.anchorY` fails.

With `ORTHOGONAL` routing, the same graphs are laid out.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

`POLYLINE` (case `hierarchical-port-across-direction-polyline`):

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "children": [{
    "id": "P",
    "layoutOptions": { "elk.direction": "RIGHT", "elk.edgeRouting": "POLYLINE", "elk.portConstraints": "FIXED_SIDE" },
    "ports": [{ "id": "p", "width": 5, "height": 5, "layoutOptions": { "elk.port.side": "NORTH" } }],
    "children": [{ "id": "a", "width": 30, "height": 30 }, { "id": "b", "width": 30, "height": 30 }],
    "edges": [{ "id": "ap", "sources": ["a"], "targets": ["p"] }, { "id": "bp", "sources": ["b"], "targets": ["p"] }]
  }]
}
```

The same with `elk.direction: DOWN` and the port on `EAST` fails in the same way
(`hierarchical-port-across-direction-polyline-down`).

`SPLINES` (case `hierarchical-port-across-direction-splines`): the same graph with
`"elk.edgeRouting": "SPLINES"`, without node `b` and edge `bp`.

## Actual result

ELK Java, `POLYLINE`:

```
java.lang.NullPointerException: Cannot invoke "java.lang.Integer.intValue()" because the return value of "java.util.Map.get(Object)" is null
  at org.eclipse.elk.alg.layered.intermediate.greedyswitch.BetweenLayerEdgeTwoNodeCrossingsCounter$AdjacencyList.addAdjacencyOf(BetweenLayerEdgeTwoNodeCrossingsCounter.java:283)
  at org.eclipse.elk.alg.layered.intermediate.greedyswitch.BetweenLayerEdgeTwoNodeCrossingsCounter$AdjacencyList.iterateTroughEdgesCollectingAdjacencies(BetweenLayerEdgeTwoNodeCrossingsCounter.java:265)
  at org.eclipse.elk.alg.layered.intermediate.greedyswitch.BetweenLayerEdgeTwoNodeCrossingsCounter$AdjacencyList.getAdjacenciesSortedByPosition(BetweenLayerEdgeTwoNodeCrossingsCounter.java:254)
```

ELK Java, `SPLINES`:

```
java.lang.NullPointerException: Cannot invoke "java.lang.Double.doubleValue()" because the return value of "org.eclipse.elk.alg.layered.graph.LPort.getProperty(org.eclipse.elk.graph.properties.IProperty)" is null
  at org.eclipse.elk.alg.layered.p5edges.splines.SplineSegment.anchorY(SplineSegment.java:247)
  at org.eclipse.elk.alg.layered.p5edges.splines.SplineSegment.addEdge(SplineSegment.java:238)
  at org.eclipse.elk.alg.layered.p5edges.splines.SplineSegment.<init>(SplineSegment.java:222)
```

elkjs: `TypeError: Cannot read properties of null (reading 'a')` for `POLYLINE`, and
`java.lang.NullPointerException` for `SPLINES`.

## Expected result

A layout, as with `ORTHOGONAL` routing (case `hierarchical-port-across-direction-orthogonal`).

## Cause

Inside the compound node, the port becomes an external port dummy. For a `NORTH` port,
[`LGraphUtil.createExternalPortDummy`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L877-L891)
gives the dummy a single port on its `SOUTH` side (L883; `SOUTH` gets a `NORTH` port, L899). If
the port constraints are not side-fixed, the dummy is put on `EAST` or `WEST` instead
([L819-L828](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L819-L828)),
so the failure needs `FIXED_SIDE` or stricter.

The dummy then stays in a layer with an edge that ends at a `SOUTH` port:

- Only the orthogonal router schedules `HierarchicalPortConstraintProcessor` for graphs with
  external ports
  ([`OrthogonalEdgeRouter` L131-L138, L193-L195](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L131-L138)).
  That processor replaces the north and south external port dummies. `PolylineEdgeRouter`
  ([L153-L179](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/PolylineEdgeRouter.java#L153-L179))
  and `SplineEdgeRouter`
  ([L126](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/splines/SplineEdgeRouter.java#L126))
  do not add it.
- `NorthSouthPortPreprocessor` only handles nodes of type `NORMAL`
  ([L170-L175](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NorthSouthPortPreprocessor.java#L170-L175)),
  so it skips the external port dummy too.

Two consumers assume that this cannot happen:

- The greedy switch counter numbers only the ports on the side that faces the neighbouring layer
  ([`setPortPositionsForLayer`, L81-L89](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/BetweenLayerEdgeTwoNodeCrossingsCounter.java#L81-L89),
  which uses [`CrossMinUtil.inNorthSouthEastWestOrder`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/CrossMinUtil.java#L44-L54)).
  The `SOUTH` port of the dummy has no number, so `portPositions.get(adjacentPort)` returns `null`
  and the unboxing at
  [L283](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/greedyswitch/BetweenLayerEdgeTwoNodeCrossingsCounter.java#L281-L283)
  fails. The counter only runs when it compares two nodes, so one edge to the port is laid out
  (`hierarchical-port-across-direction-polyline-one-edge`).
- [`SplineSegment.anchorY`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/splines/SplineSegment.java#L245-L251)
  reads `SPLINE_NS_PORT_Y_COORD` for every north or south port. Only `NorthSouthPortPostprocessor`
  sets that property
  ([L244](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NorthSouthPortPostprocessor.java#L244),
  [L262](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NorthSouthPortPostprocessor.java#L262)),
  and it only handles ports that the preprocessor handled.

## Possible fix

There is no tested fix. Possible directions:

- Handle north and south external port dummies for `POLYLINE` and `SPLINES` as well. The
  orthogonal router does this with `HierarchicalPortConstraintProcessor`
  ([`processNorthernAndSouthernPortDummies`, L197](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/HierarchicalPortConstraintProcessor.java#L197)),
  but that processor works together with `HierarchicalPortOrthogonalEdgeRouter`.
- Or make the two consumers accept the `SOUTH`/`NORTH` port of an external port dummy. With
  `elk.layered.crossingMinimization.greedySwitch.type: OFF`, the `POLYLINE` graph is laid out, and
  both edges end at the port (`hierarchical-port-across-direction-polyline-greedy-switch-off`).

## Notes

- Controls that all three engines lay out:
  - `hierarchical-port-across-direction-orthogonal` (`ORTHOGONAL`);
  - `hierarchical-port-across-direction-splines-east` (`SPLINES`, port on `EAST`);
  - `hierarchical-port-across-direction-polyline-one-edge` (one edge);
  - `hierarchical-port-across-direction-polyline-greedy-switch-off` (greedy switch off).
- Related: #587 (closed) had the same NPE in `addAdjacencyOf`, caused by inverted ports. #458
  (closed without a graph) reported the same frame.
- elk-rs (Rust port) stops with `UnsupportedGraphException` at the same two places.
