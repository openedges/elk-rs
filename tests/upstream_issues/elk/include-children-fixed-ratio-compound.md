<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: include-children-fixed-ratio-compound, include-children-fixed-ratio-compound-no-port, include-children-fixed-ratio-compound-fixed-pos, include-children-fixed-ratio-compound-separate-children
priority: medium
-->
# Layered: `INCLUDE_CHILDREN` + `FIXED_RATIO` compound node with an edge across its border fails with a `NullPointerException` in `LGraphUtil.createExternalPortDummy` (`portNodeSize` is null)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `CompoundGraphPreprocessor`

## Summary

With `elk.hierarchyHandling: INCLUDE_CHILDREN`, a compound node with
`elk.portConstraints: FIXED_RATIO` fails as soon as an edge crosses its border. It fails both when
the edge goes to a port of the node and when it goes directly to a node outside.
`CompoundGraphPreprocessor` passes `null` as the node size to `LGraphUtil.createExternalPortDummy`.
For `FIXED_RATIO`, that method divides by the node size. This is the same pattern as #160 and
#272 (closed), which fixed the `null` port position in the same two calls.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered", "elk.hierarchyHandling": "INCLUDE_CHILDREN" },
  "children": [{
    "id": "P",
    "width": 80, "height": 50,
    "layoutOptions": { "elk.portConstraints": "FIXED_RATIO" },
    "ports": [{ "id": "p", "width": 5, "height": 5, "x": 80, "y": 20, "layoutOptions": { "elk.port.side": "EAST" } }],
    "children": [{ "id": "a", "width": 30, "height": 30 }],
    "edges": [{ "id": "ap", "sources": ["a"], "targets": ["p"] }]
  }]
}
```

Without a port, it fails in the same way (`include-children-fixed-ratio-compound-no-port`): `P`
(`FIXED_RATIO`, child `a`), a sibling `b`, and an edge `a → b` in the root.

## Actual result

ELK Java:

```
java.lang.NullPointerException: Cannot read field "y" because "portNodeSize" is null
  at org.eclipse.elk.alg.layered.graph.LGraphUtil.createExternalPortDummy(LGraphUtil.java:944)
  at org.eclipse.elk.alg.layered.compound.CompoundGraphPreprocessor.createExternalPortDummy(CompoundGraphPreprocessor.java:909)
  at org.eclipse.elk.alg.layered.compound.CompoundGraphPreprocessor.introduceHierarchicalEdgeSegment(CompoundGraphPreprocessor.java:767)
  at org.eclipse.elk.alg.layered.compound.CompoundGraphPreprocessor.processOuterHierarchicalEdgeSegments(CompoundGraphPreprocessor.java:559)
```

The graph without a port fails at the same line, called from `CompoundGraphPreprocessor.java:927`.

elkjs: `TypeError: Cannot read properties of null (reading 'b')`.

## Expected result

A layout, as with `FIXED_POS` (case `include-children-fixed-ratio-compound-fixed-pos`) or with
`SEPARATE_CHILDREN` (case `include-children-fixed-ratio-compound-separate-children`).

## Cause

[`LGraphUtil.createExternalPortDummy`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L784-L803)
documents `portNodeSize` as "the size of the node the port belongs to. Only relevant if the port
constraints are `FIXED_RATIO`". For `FIXED_RATIO`, it divides the port position by
`portNodeSize.y` or `portNodeSize.x`
([L943-L944, L952-L953](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L939-L957)).

`CompoundGraphPreprocessor.createExternalPortDummy` passes `null` for that argument in both of its
calls:

- [L914](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L909-L919):
  edge to a port of the parent node;
- [L932](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L927-L937):
  edge to a node outside.

The third call of the same method in that class passes `node.getSize()`
([L184-L187](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/compound/CompoundGraphPreprocessor.java#L184-L187)).

## Possible fix

Pass the size of the parent node in both calls:

```java
dummyNode = LGraphUtil.createExternalPortDummy(
        outsidePort,
        parentNode.getProperty(LayeredOptions.PORT_CONSTRAINTS),
        portSide,
        calculateNetFlow(outsidePort),
        parentNode.getSize(),            // was: null
        outsidePort.getPosition(),
        outsidePort.getSize(),
        layoutDirection,
        graph
);
```

Do the same at L932. We compiled `CompoundGraphPreprocessor` with this change and put it before
the ELK 0.12.2 jars on the classpath. Both failing graphs were then laid out, without NaN or
Infinity.

A related point that we did not change: `createExternalPortDummy` divides without checking for a
size of 0, while `LGraphUtil.initializePort` checks `nodeWidth > 0` / `nodeHeight > 0` before the
same division
([L684-L694](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L677-L699)).

## Notes

- Controls that all three engines lay out:
  - `include-children-fixed-ratio-compound-fixed-pos` (`FIXED_POS`);
  - `include-children-fixed-ratio-compound-separate-children` (no `INCLUDE_CHILDREN`).
- Related: #160 and #272 (closed) fixed the `null` port position in the same calls (the comments
  at L907-L908 and L924-L926 refer to #160). #813 started from the same method.
- elk-rs (Rust port) stops with `UnsupportedGraphException` (an edge that crosses the border of a
  `FIXED_RATIO` node with `INCLUDE_CHILDREN` is not supported).
