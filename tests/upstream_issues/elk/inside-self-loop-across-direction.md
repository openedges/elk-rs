<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: inside-self-loop-across-direction, inside-self-loop-across-direction-include-children, inside-self-loop-across-direction-separate-components, inside-self-loop-across-direction-node-in-layer
priority: medium
-->
# Layered: inside self loop between two NORTH ports still fails with `ArrayIndexOutOfBoundsException` in `LayerSweepTypeDecider.initAtLayerLevel` (#298) when the node has children

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `HierarchicalPortConstraintProcessor`, `LayerSweepCrossingMinimizer`

## Summary

A compound node has `FIXED_SIDE` ports, and an inside self loop connects two of its ports that
are on a side across the layout direction (`NORTH` with `RIGHT`). The node has at least one child,
but no edge between a port and a child. The layout then fails with the exception of #298.

#298 was closed after a check for graphs in which every layer is empty (`emptyGraph` in
`LayerSweepCrossingMinimizer.process`). Here only one layer becomes empty, because the child stays
in another layer. This happens:

- with `elk.separateConnectedComponents: false`;
- with `INCLUDE_CHILDREN`, where `ElkLayered.doCompoundLayout` does not separate components;
- in the default flat mode, the child and the port dummies are separate components, and the graph
  is laid out.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "children": [{
    "id": "outer",
    "layoutOptions": {
      "elk.insideSelfLoops.activate": true,
      "elk.portConstraints": "FIXED_SIDE",
      "elk.separateConnectedComponents": false
    },
    "ports": [
      { "id": "op", "width": 5, "height": 5, "layoutOptions": { "elk.port.side": "NORTH" } },
      { "id": "oq", "width": 5, "height": 5, "layoutOptions": { "elk.port.side": "NORTH" } }
    ],
    "children": [{ "id": "x", "width": 30, "height": 30 }]
  }],
  "edges": [{ "id": "loop", "sources": ["op"], "targets": ["oq"], "layoutOptions": { "elk.insideSelfLoops.yo": true } }]
}
```

The same graph with `elk.hierarchyHandling: INCLUDE_CHILDREN` on the root, and without
`separateConnectedComponents`, fails in the same way
(`inside-self-loop-across-direction-include-children`).

## Actual result

ELK Java:

```
java.lang.ArrayIndexOutOfBoundsException: Index 0 out of bounds for length 0
  at org.eclipse.elk.alg.layered.p3order.LayerSweepTypeDecider.initAtLayerLevel(LayerSweepTypeDecider.java:226)
  at org.eclipse.elk.alg.layered.p3order.counting.IInitializable.init(IInitializable.java:39)
  at org.eclipse.elk.alg.layered.p3order.GraphInfoHolder.<init>(GraphInfoHolder.java:120)
  at org.eclipse.elk.alg.layered.p3order.LayerSweepCrossingMinimizer.initialize(LayerSweepCrossingMinimizer.java:619)
```

elkjs: `TypeError: Cannot read properties of undefined (reading 'c')`.

## Expected result

A layout with the loop routed inside `outer`. The two controls below show such a layout.

## Cause

The inside self loop becomes an edge between the external port dummies of `op` and `oq`, so the
layering puts the two dummies into different layers. For `FIXED_SIDE`,
`HierarchicalPortConstraintProcessor.processNorthernAndSouthernPortDummies`
([L197-L202](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/HierarchicalPortConstraintProcessor.java#L197-L202))
replaces north and south external port dummies and removes the originals from their layers
([L329-L333](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/HierarchicalPortConstraintProcessor.java#L329-L333)).
It does not remove a layer that becomes empty.

At the exception, the layers of the nested graph are `[L_0[x], L_1[]]`, and
`EXT_PORT_REPLACED_DUMMIES` holds the dummies of `op` and `oq` (checked with a debugger). So the
second layer held only a port dummy, and the processor added no node to it.
`LayerSweepCrossingMinimizer.process` skips a graph only if all layers are empty
([L115-L126](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L115-L126),
the fix for #298).
[`LayerSweepTypeDecider.initAtLayerLevel`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepTypeDecider.java#L225-L228)
reads `nodeOrder[l][0]` of the empty layer.

## Possible fix

Remove the layers that became empty after the original dummies were removed, but keep the
all-empty case that #298 handles:

```java
for (LNode originalDummy : originalExternalPortDummies) {
    originalDummy.setLayer(null);
}
if (layeredGraph.getLayers().stream().anyMatch(layer -> !layer.getNodes().isEmpty())) {
    layeredGraph.getLayers().removeIf(layer -> layer.getNodes().isEmpty());
}
```

We compiled `HierarchicalPortConstraintProcessor` with this change and put it before the ELK
0.12.2 jars on the classpath. Both failing graphs were then laid out (the loop goes down from `op`
inside `outer` and back up to `oq`). The two controls below gave the same output as before.

Other changes did not work:

- Without the `anyMatch` condition, the `separate-components` control fails later with an
  `IndexOutOfBoundsException`.
- A guard only in `LayerSweepTypeDecider.initAtLayerLevel` is not enough: the next
  `IInitializable` (`BarycenterHeuristic.initAtLayerLevel`) then fails in the same way.

## Notes

- Controls that all three engines lay out:
  - `inside-self-loop-across-direction-separate-components` (default
    `separateConnectedComponents`);
  - `inside-self-loop-across-direction-node-in-layer` (a second child `y` and an edge `x → y`, so
    that no layer becomes empty).
- Related: #298 (closed; same exception for the graph without children, which 0.12.2 lays out).
- elk-rs (Rust port) stops with `UnsupportedGraphException: A graph has a layer without nodes ...`.
