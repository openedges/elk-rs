<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: self-loop-port-without-side, self-loop-port-without-side-compound-include-children, self-loop-port-without-side-compound-inside-edges-fixed-order, self-loop-port-without-side-compound-inside-edges-fixed-side, self-loop-port-without-side-compound-inside-edges-fixed-order-assertions, self-loop-port-without-side-compound-inside-edges-fixed-side-assertions, self-loop-port-without-side-sized-node, self-loop-port-without-side-regular-edges
priority: low
-->
# Layered: ports without a side on a node with `FIXED_SIDE`/`FIXED_ORDER` and no size fail with internal errors (self loops, `INCLUDE_CHILDREN`)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `SelfLoopPortRestorer`,
`CompoundGraphPreprocessor`, `LGraphUtil.initializePort`

## Summary

A node has `elk.portConstraints: FIXED_SIDE` (or `FIXED_ORDER`), no size, and ports without
`elk.port.side` and without a position. The documentation of `elk.port.side` says that the side
"must be set if 'Port Constraints' is set to FIXED_SIDE or FIXED_ORDER and no specific positions
are given", so this input is not valid. ELK still lays out such a node if its ports have normal
edges (`PortSideProcessor` gives them a side). Two other cases end in internal errors instead:

1. The ports have only self loops (`FIXED_SIDE`):
   `IllegalArgumentException: Port sides must not contain UNDEFINED`.
2. The node is a compound node under `INCLUDE_CHILDREN`, and its ports have edges from inside:
   - `FIXED_ORDER`: `IllegalStateException: Port side is undefined` in `PortListSorter`;
   - `FIXED_SIDE`: `IllegalArgumentException: Label and node size calculator can only be used
     with ports that have port sides assigned.`;
   - with `-ea`, both fail earlier at an `assert false` ("Should never happen!") in
     `LGraphUtil.createExternalPortDummy`.

This is a low-priority report: either give such ports a side as for normal edges, or reject the
input with a message that names the port.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

Self loop (case `self-loop-port-without-side`):

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "children": [{
    "id": "n",
    "layoutOptions": { "elk.portConstraints": "FIXED_SIDE" },
    "ports": [{ "id": "p", "width": 5, "height": 5 }, { "id": "q", "width": 5, "height": 5 }]
  }],
  "edges": [{ "id": "loop", "sources": ["p"], "targets": ["q"] }]
}
```

Compound node (case `self-loop-port-without-side-compound-inside-edges-fixed-order`):

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered", "elk.hierarchyHandling": "INCLUDE_CHILDREN" },
  "children": [{
    "id": "n",
    "layoutOptions": { "elk.portConstraints": "FIXED_ORDER" },
    "ports": [{ "id": "p", "width": 5, "height": 5 }, { "id": "q", "width": 5, "height": 5 }],
    "children": [{ "id": "k", "width": 30, "height": 30 }],
    "edges": [{ "id": "pk", "sources": ["p"], "targets": ["k"] }, { "id": "kq", "sources": ["k"], "targets": ["q"] }]
  }]
}
```

## Actual result

ELK Java, self loop (the same for an `INCLUDE_CHILDREN` compound node with the loop inside it,
`self-loop-port-without-side-compound-include-children`):

```
java.lang.IllegalArgumentException: Port sides must not contain UNDEFINED
  at org.eclipse.elk.alg.layered.intermediate.loops.SelfLoopType.fromPortSides(SelfLoopType.java:43)
  at org.eclipse.elk.alg.layered.intermediate.loops.SelfHyperLoop.computePortsPerSide(SelfHyperLoop.java:103)
  at org.eclipse.elk.alg.layered.intermediate.SelfLoopPortRestorer.computeSelfLoopTypes(SelfLoopPortRestorer.java:90)
  at org.eclipse.elk.alg.layered.intermediate.SelfLoopPortRestorer.processNode(SelfLoopPortRestorer.java:74)
```

ELK Java, compound node with `FIXED_ORDER`:

```
java.lang.IllegalStateException: Port side is undefined
  at org.eclipse.elk.alg.layered.intermediate.PortListSorter.lambda$4(PortListSorter.java:259)
  at org.eclipse.elk.alg.layered.intermediate.PortListSorter.process(PortListSorter.java:75)
  at org.eclipse.elk.alg.layered.ElkLayered.hierarchicalLayout(ElkLayered.java:258)
```

With `FIXED_SIDE` (`...-compound-inside-edges-fixed-side`), it fails with
`IllegalArgumentException: Label and node size calculator can only be used with ports that have
port sides assigned.` at `PortContextCreator.createPortContexts(PortContextCreator.java:51)`.

With `java -ea`, both compound graphs fail with `java.lang.AssertionError: UNDEFINED` at
`LGraphUtil.createExternalPortDummy(LGraphUtil.java:907)`.

elkjs gives the same messages as Java.

## Expected result

A layout in which the ports get a side, as when the ports have normal edges (case
`self-loop-port-without-side-regular-edges`) or the node has a size (case
`self-loop-port-without-side-sized-node`). Or an `UnsupportedConfigurationException` that names
the port without a side.

## Cause

[`LGraphUtil.initializePort`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L662-L665)
computes the side of a side-fixed port from its position. For a node without size,
[`calcPortSide`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L491-L498)
returns `UNDEFINED`. For the external ports of a graph, `ElkGraphImporter.ensureDefinedPortSide`
has a fallback for this
([L169-L172](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L169-L172)),
but `initializePort` has none. The port keeps `UNDEFINED` until
[`PortSideProcessor`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PortSideProcessor.java#L77-L84)
runs before phase 3
([`GraphConfigurator` L213-L218](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/GraphConfigurator.java#L213-L218)).
Two code paths need the side and do not get it from `PortSideProcessor`:

- **Self loops.** `SelfLoopPreProcessor` removes ports that have only self loops from a node whose
  port order is not fixed
  ([L99-L122](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SelfLoopPreProcessor.java#L99-L122)),
  so `PortSideProcessor` does not see them. `SelfLoopPortRestorer` assigns sides only if the
  original constraints were `FREE` or `UNDEFINED`. For `FIXED_SIDE`, it goes on to
  `computeSelfLoopTypes`
  ([L65-L76](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SelfLoopPortRestorer.java#L65-L76))
  and fails in `SelfLoopType.fromPortSides`. With `FIXED_ORDER`, the ports are not hidden, and the
  same self loop graph is laid out.
- **`INCLUDE_CHILDREN`.** `CompoundGraphPreprocessor` runs before all phases. It passes the
  undefined side to `LGraphUtil.createExternalPortDummy`
  ([L909-L919](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L909-L919)).
  For side-fixed constraints, that method keeps the given side
  ([L819](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L819-L828))
  and reaches the `default` branch of its side switch
  ([L905-L907](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L905-L907),
  `assert false`). Without `-ea`, `EXT_PORT_SIDE` becomes `UNDEFINED`, and
  [`setSidesOfPortsToSidesOfDummyNodes`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L128-L135)
  copies it back to the port (L135). Later `PortListSorter` or the node size calculator fails on
  it.

## Possible fix

Not tested. Give a side-fixed port of a node without size a defined side when the graph is
imported, as `ensureDefinedPortSide` does for external ports. Or check for `UNDEFINED` in
`initializePort` and throw an `UnsupportedConfigurationException` that names the port and points
to `elk.port.side`.

## Notes

- Controls that all three engines lay out:
  - `self-loop-port-without-side-sized-node` (the node is 30 × 30);
  - `self-loop-port-without-side-regular-edges` (edges `p → m → q` through a second node instead
    of the loop).
- The `-assertions` cases run only on Java, because `-ea` is a JVM option. Their input is the
  same as for the cases without `-assertions`.
- elk-rs (Rust port) stops with `UnsupportedConfigurationException` with the same messages as
  Java without `-ea`.
