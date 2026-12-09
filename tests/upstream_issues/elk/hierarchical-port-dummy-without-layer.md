<!--
upstream: eclipse-elk/elk#1084 (comment on an open issue)
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: hierarchical-port-dummy-without-layer, hierarchical-port-dummy-without-layer-issue-813, hierarchical-port-dummy-without-layer-one-parent-port, hierarchical-port-dummy-without-layer-port-used-outside, hierarchical-port-dummy-without-layer-east-port
priority: medium
-->
# Layered: `NullPointerException` in `LayerSweepTypeDecider.nodeInfoFor` for a NORTH/SOUTH port of a compound node with `INCLUDE_CHILDREN`

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `LayerSweepTypeDecider`

This is a comment for #1084. It adds a small JSON graph, the cause in the source, and a fix that
was tested on the graphs below.

## Summary

The graph uses `INCLUDE_CHILDREN`. A compound node `P` with `FIXED_SIDE` port constraints has a
port on a side across the layout direction (`SOUTH` with the default direction `RIGHT`). That
port has edges only from inside `P`. `P` itself is a child of another compound node `Q`, which has
at least two ports. The crossing minimization of `Q`'s graph then fails with the NPE from #1084.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered", "elk.hierarchyHandling": "INCLUDE_CHILDREN" },
  "children": [{
    "id": "Q",
    "ports": [{ "id": "q1", "width": 5, "height": 5 }, { "id": "q2", "width": 5, "height": 5 }],
    "children": [{
      "id": "P",
      "layoutOptions": { "elk.portConstraints": "FIXED_SIDE" },
      "ports": [{ "id": "p", "width": 5, "height": 5, "layoutOptions": { "elk.port.side": "SOUTH" } }],
      "children": [{ "id": "a", "width": 30, "height": 30 }],
      "edges": [{ "id": "ap", "sources": ["a"], "targets": ["p"] }]
    }]
  }]
}
```

## Actual result

ELK Java:

```
java.lang.NullPointerException: Cannot read field "id" because the return value of "org.eclipse.elk.alg.layered.graph.LNode.getLayer()" is null
  at org.eclipse.elk.alg.layered.p3order.LayerSweepTypeDecider.nodeInfoFor(LayerSweepTypeDecider.java:221)
  at org.eclipse.elk.alg.layered.p3order.LayerSweepTypeDecider.transferInfoTo(LayerSweepTypeDecider.java:150)
  at org.eclipse.elk.alg.layered.p3order.LayerSweepTypeDecider.useBottomUp(LayerSweepTypeDecider.java:118)
  at org.eclipse.elk.alg.layered.p3order.GraphInfoHolder.<init>(GraphInfoHolder.java:123)
  at org.eclipse.elk.alg.layered.p3order.LayerSweepCrossingMinimizer.initialize(LayerSweepCrossingMinimizer.java:619)
```

elkjs: `TypeError: Cannot read properties of null (reading 'p')`. This is the message reported
in this issue for the attached `graph.json`.

## Expected result

A layout. The controls below show that small changes are laid out.

## Cause

The loop in
[`LayerSweepTypeDecider.useBottomUp`, L109-L120](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepTypeDecider.java#L109-L120)
is meant for the north/south port dummies of the graph that is processed. For every `NORTH` and
`SOUTH` port of a node, it follows `PORT_DUMMY` and calls `transferInfoTo` →
[`nodeInfoFor`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepTypeDecider.java#L220-L222),
which reads `n.getLayer().id`.

With `INCLUDE_CHILDREN`, `PORT_DUMMY` of a compound node's port points to something else.
[`CompoundGraphPreprocessor.setSidesOfPortsToSidesOfDummyNodes`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L128-L135)
sets it to the external port dummy in the nested graph of `P` (L133). For a `SOUTH` port,
`HierarchicalPortConstraintProcessor` of the nested graph removes that original dummy from its
layer
([L329-L333](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/HierarchicalPortConstraintProcessor.java#L329-L333),
`originalDummy.setLayer(null)`). When `Q`'s graph is processed, `getLayer()` of that dummy is
`null`.

If `p` also has an edge in `Q`'s graph, `NorthSouthPortPreprocessor` overwrites `PORT_DUMMY` with
a north/south dummy of `Q`'s graph
([L579](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NorthSouthPortPreprocessor.java#L579),
[L602](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NorthSouthPortPreprocessor.java#L602)).
Then there is no failure.

The loop is only reached if none of the early returns at
[L68](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepTypeDecider.java#L66-L70)
applies:

- the graph is not the root graph;
- its parent (`Q`) has two or more ports on `EAST` or on `WEST`
  ([`fewerThanTwoInOutEdges`, L177-L180](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepTypeDecider.java#L177-L180));
- the port order is not fixed.

That is why the compound node with the port must be two levels deep.

## Possible fix

Follow only real north/south port dummies, as the comment at L109-L110 says:

```java
LNode nsDummy = port.getProperty(InternalProperties.PORT_DUMMY);
if (nsDummy != null && nsDummy.getType() == NodeType.NORTH_SOUTH_PORT) {
```

We compiled `LayerSweepTypeDecider` with this change and put it before the ELK 0.12.2 jars on the
classpath. Both failing graphs below were then laid out. The three controls gave the same output
as before.

## Notes

- Failing cases:
  - `hierarchical-port-dummy-without-layer` (the graph above);
  - `hierarchical-port-dummy-without-layer-issue-813`: the graph from #813, which ELK 0.12.2
    and elkjs 0.12.2 now reject with this NPE instead of the `createExternalPortDummy` error
    reported there.
- Controls that all three engines lay out:
  - `hierarchical-port-dummy-without-layer-one-parent-port` (`Q` with one port);
  - `hierarchical-port-dummy-without-layer-port-used-outside` (an extra edge from `p` to a node
    `b` in `Q`);
  - `hierarchical-port-dummy-without-layer-east-port` (`p` on `EAST`).
- elk-rs (Rust port) stops with `UnsupportedGraphException` in the same place.
