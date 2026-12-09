<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: network-simplex-self-loop-ports-node-size, network-simplex-self-loop-ports-port-position, network-simplex-self-loop-ports-no-flexibility, network-simplex-self-loop-ports-loop-on-connected-port
priority: medium
-->
# Layered: `NETWORK_SIMPLEX` node placement fails for a flexible node with a self-loop-only port (stale port side cache after `SelfLoopPortRestorer`)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `PortRestorer` / `NetworkSimplexPlacer`

## Summary

With `elk.layered.nodePlacement.strategy: NETWORK_SIMPLEX` and a node flexibility
(`nodeFlexibility.default` `NODE_SIZE`, or `PORT_POSITION`), a node fails if:

- it has a port that has only self loops, and
- it has another port with a normal edge.

`NODE_SIZE` fails with `IllegalStateException: NEdge must have a source and target NNode
specified.` `PORT_POSITION` with a `FIXED_SIDE` node fails with a `NullPointerException` in
`applyPositions`.

The cause is a port side cache in `LNode` that is not updated when `SelfLoopPortRestorer` puts the
hidden self loop ports back.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
    "elk.layered.nodePlacement.networkSimplex.nodeFlexibility.default": "NODE_SIZE"
  },
  "children": [
    { "id": "a", "width": 30, "height": 30 },
    { "id": "c", "width": 30, "height": 30,
      "ports": [{ "id": "p1", "width": 5, "height": 5 }, { "id": "p2", "width": 5, "height": 5 }] }
  ],
  "edges": [
    { "id": "ac", "sources": ["a"], "targets": ["p1"] },
    { "id": "loop", "sources": ["p2"], "targets": ["p2"] }
  ]
}
```

Second case (`network-simplex-self-loop-ports-port-position`): `nodeFlexibility.default:
PORT_POSITION`, node `c` with `elk.portConstraints: FIXED_SIDE`, and both ports on `WEST`.

## Actual result

ELK Java, `NODE_SIZE`:

```
java.lang.IllegalStateException: NEdge must have a source and target NNode specified.
  at org.eclipse.elk.alg.common.networksimplex.NEdge$NEdgeBuilder.create(NEdge.java:215)
  at org.eclipse.elk.alg.layered.p4nodes.NetworkSimplexPlacer.transformEdge(NetworkSimplexPlacer.java:614)
```

ELK Java, `PORT_POSITION`:

```
java.lang.NullPointerException: Cannot read field "layer" because "nNode" is null
  at org.eclipse.elk.alg.layered.p4nodes.NetworkSimplexPlacer.applyPositions(NetworkSimplexPlacer.java:761)
  at org.eclipse.elk.alg.layered.p4nodes.NetworkSimplexPlacer.process(NetworkSimplexPlacer.java:297)
```

elkjs: `java.lang.IllegalStateException: NEdge must have a source and target NNode specified.`, and
`TypeError: Cannot read properties of null (reading 'e')`.

## Expected result

A layout, as without node flexibility (case `network-simplex-self-loop-ports-no-flexibility`).

## Cause

1. `PortListSorter` (before phase 3) sorts the ports and caches the index range of each side with
   [`LNode.cachePortSides`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LNode.java#L512-L515)
   ([`PortListSorter` L85](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PortListSorter.java#L85)).
   At that time, `SelfLoopPreProcessor` has removed the ports that have only self loops from the
   node
   ([L99-L122](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SelfLoopPreProcessor.java#L99-L122)).
2. `SelfLoopPortRestorer` runs before phase 4
   ([`PolylineEdgeRouter` L133-L134](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/PolylineEdgeRouter.java#L133-L134),
   [`OrthogonalEdgeRouter` L145-L146](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L145-L146)).
   It puts the ports back into the port list
   ([`PortRestorer.restorePorts`, L58-L87](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/loops/ordering/PortRestorer.java#L58-L87)),
   but it does not call `cachePortSides()` again.
   [`getPortSideView`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LNode.java#L287-L299)
   then returns sublists for the old index ranges. (`SweepCopy` re-caches after it changes a port
   list, [L136-L141](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/SweepCopy.java#L136-L141).)
3. For a flexible node, `NetworkSimplexPlacer.transformFixedOrderNode` makes network simplex nodes
   only for the ports in `getPortSideView(WEST)` and `getPortSideView(EAST)`
   ([L496-L497](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/NetworkSimplexPlacer.java#L496-L497)).

Checked with a debugger on the two graphs above:

- `NODE_SIZE`: the port list of `c` is `[p2, p1]` (`p2` restored on `NORTH`), and the cache is
  still `{WEST=(0,1)}`. The `WEST` view is `[p2]`, so `p1` gets no network simplex node.
  `transformEdge` for `a → p1` then fails
  ([L614](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/NetworkSimplexPlacer.java#L609-L614)).
- `PORT_POSITION`: the list is `[p1, p2]` (both `WEST`), and the cache is still `{WEST=(0,1)}`.
  `p2` gets no network simplex node. `applyPositions` loops over all east and west ports and
  reads `portMap.get(p2)`, which is `null`
  ([L757-L762](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p4nodes/NetworkSimplexPlacer.java#L757-L762)).

## Possible fix

Refresh the cache after the ports are restored, in `PortRestorer.restorePorts(SelfLoopHolder,
IElkProgressMonitor)`:

```java
// Actually go ahead and add the ports to the real port list
restorePorts(slHolder);
slHolder.getLNode().cachePortSides();
```

We compiled `PortRestorer` with this change and put it before the ELK 0.12.2 jars on the classpath.
Both failing graphs were then laid out, and the two controls gave the same output as before. Other
users of `getPortSideView` after phase 3 may see the same stale view; we did not check them.

## Notes

- Controls that all three engines lay out:
  - `network-simplex-self-loop-ports-no-flexibility` (no node flexibility);
  - `network-simplex-self-loop-ports-loop-on-connected-port` (the loop on `p1`, which also has
    the edge from `a`, so no port is hidden).
- elk-rs (Rust port) stops with `UnsupportedConfigurationException` (same message) and
  `UnsupportedGraphException` at the same places.
