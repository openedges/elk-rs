<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: inside-self-loop-compound-port, inside-self-loop-compound-port-two-loops, inside-self-loop-compound-port-include-children, inside-self-loop-compound-port-two-ports
priority: low
-->
# Layered: an inside self loop from a port to the same port fails in `LayerConstraintPreprocessor` (`ConcurrentModificationException` or `NullPointerException`)

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `LayerConstraintPreprocessor`

## Summary

A compound node has `elk.insideSelfLoops.activate: true`, and an edge has
`elk.insideSelfLoops.yo: true` and starts and ends at the same port of that node. The layout of
the compound node then fails with a `ConcurrentModificationException`. With two such edges, it
fails with a `NullPointerException`. An inside self loop between two different ports of the node
is laid out.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered", "elk.hierarchyHandling": "SEPARATE_CHILDREN" },
  "children": [{
    "id": "outer",
    "layoutOptions": { "elk.insideSelfLoops.activate": true },
    "ports": [{ "id": "op", "width": 5, "height": 5 }],
    "children": [{ "id": "x", "width": 30, "height": 30 }]
  }],
  "edges": [{ "id": "loop1", "sources": ["op"], "targets": ["op"], "layoutOptions": { "elk.insideSelfLoops.yo": true } }]
}
```

The same graph with `INCLUDE_CHILDREN` fails in the same way
(`inside-self-loop-compound-port-include-children`). With a second edge `loop2` like `loop1`, it
fails with a `NullPointerException` (`inside-self-loop-compound-port-two-loops`).

## Actual result

ELK Java, one loop:

```
java.util.ConcurrentModificationException
  at org.eclipse.elk.alg.layered.graph.LPort$CombineIter$1.next(LPort.java:432)
  at org.eclipse.elk.alg.layered.intermediate.LayerConstraintPreprocessor.hide(LayerConstraintPreprocessor.java:107)
  at org.eclipse.elk.alg.layered.intermediate.LayerConstraintPreprocessor.process(LayerConstraintPreprocessor.java:71)
```

ELK Java, two loops:

```
java.lang.NullPointerException: Cannot invoke "org.eclipse.elk.alg.layered.graph.LPort.getNode()" because "oppositePort" is null
  at org.eclipse.elk.alg.layered.intermediate.LayerConstraintPreprocessor.hide(LayerConstraintPreprocessor.java:131)
  at org.eclipse.elk.alg.layered.intermediate.LayerConstraintPreprocessor.hide(LayerConstraintPreprocessor.java:108)
  at org.eclipse.elk.alg.layered.intermediate.LayerConstraintPreprocessor.process(LayerConstraintPreprocessor.java:71)
```

elkjs: `TypeError: Cannot read properties of null (reading 'i')` in both cases.

## Expected result

A layout with the loop routed inside `outer`, as for a loop between two ports (case
`inside-self-loop-compound-port-two-ports`). Or, if a loop on a single port is not supported, an
`UnsupportedGraphException` that says so.

## Cause

In the nested graph of `outer`, the importer turns the inside self loop into an edge between the
external port dummies of its ports
([`ElkGraphImporter` L287-L299](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L287-L299);
with `INCLUDE_CHILDREN`,
[L415-L439](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L415-L439)). For
`op → op`, both ends are the same port of the same dummy. That dummy has the layer constraint
`FIRST_SEPARATE` or `LAST_SEPARATE`
([`LGraphUtil` L846, L865](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LGraphUtil.java#L844-L875)),
so `LayerConstraintPreprocessor` hides it.
[`isAcceptableIncidentEdge`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/LayerConstraintPreprocessor.java#L245-L251)
accepts the edge, because both ends are external port dummies.

[`hide(LNode)`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/LayerConstraintPreprocessor.java#L104-L110)
then iterates over `lNode.getConnectedEdges()`, a live view of the ports' incoming and outgoing
lists ([`LPort.CombineIter`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/LPort.java#L409-L439)).
[`hide(LNode, LEdge)`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/LayerConstraintPreprocessor.java#L115-L132)
calls `setTarget(null)`, which removes the edge from the incoming list that is being iterated:

- With one loop, the next `next()` throws the `ConcurrentModificationException`.
- With two loops, the iteration goes on to the outgoing list and meets `loop1` again. Its target
  is now `null`, so `oppositePort.getNode()` fails at L131.

## Possible fix

Iterate over a copy of the connected edges and leave out edges whose two ends are the node itself:

```java
private void hide(final LNode lNode) {
    ensureNoInacceptableEdges(lNode);
    List<LEdge> connectedEdges = new ArrayList<>();
    lNode.getConnectedEdges().forEach(connectedEdges::add);
    for (LEdge lEdge : connectedEdges) {
        if (!lEdge.isSelfLoop()) {
            hide(lNode, lEdge);
        }
    }
}
```

We compiled `LayerConstraintPreprocessor` with this change and put it before the ELK 0.12.2 jars
on the classpath. All three failing graphs above were then laid out, and the control gave the same
output as before. But each loop is drawn as one point (start point = end point, no bend points),
so the routing of such a loop would need more work. Rejecting these edges in
`ensureNoInacceptableEdges` with a clear message is the smaller change.

## Notes

- Control: `inside-self-loop-compound-port-two-ports` (an inside self loop from `op` to a second
  port `oq`). All three engines lay it out.
- elk-rs (Rust port) stops with `UnsupportedGraphException` in `LayerConstraintPreprocessor`.
