<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: root-port-connected-to-child, root-port-connected-to-child-include-children, root-port-connected-to-child-inside-label, root-port-connected-to-child-nested
priority: low
-->
# Layered: a port of the root graph with an edge to a child fails with a `NullPointerException` in `ElkGraphImporter.transformExternalPort`

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `ElkGraphImporter`

## Summary

#372 (closed) says that the root node must not have ports, and that ELK could check this and
throw a clearer exception. ELK 0.12.2 still fails with the same `NullPointerException`. This
happens when a port of the root graph has an edge to a child of the root graph. It also happens
when the port has a label and `elk.portLabels.placement` is `INSIDE`, even if the port has no
edge. Input like this is easy to produce from tools that make the diagram itself a node with
ports (as in #372).

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "ports": [{ "id": "rp", "width": 5, "height": 5 }],
  "children": [{ "id": "a", "width": 30, "height": 30 }],
  "edges": [{ "id": "e", "sources": ["rp"], "targets": ["a"] }]
}
```

The same graph with `elk.hierarchyHandling: INCLUDE_CHILDREN` fails in the same way
(`root-port-connected-to-child-include-children`). It also fails without the edge if the port has
a label and the root has `"elk.portLabels.placement": "INSIDE"`
(`root-port-connected-to-child-inside-label`).

## Actual result

ELK Java:

```
java.lang.NullPointerException: Cannot invoke "org.eclipse.elk.graph.ElkNode.getProperty(org.eclipse.elk.graph.properties.IProperty)" because the return value of "org.eclipse.elk.graph.ElkNode.getParent()" is null
  at org.eclipse.elk.alg.layered.graph.transform.ElkGraphImporter.transformExternalPort(ElkGraphImporter.java:860)
  at org.eclipse.elk.alg.layered.graph.transform.ElkGraphImporter.importGraph(ElkGraphImporter.java:111)
  at org.eclipse.elk.alg.layered.graph.transform.ElkGraphTransformer.importGraph(ElkGraphTransformer.java:40)
```

elkjs: `TypeError: Cannot read properties of null (reading 'o')`.

## Expected result

Following #372, an `UnsupportedGraphException` that says the root graph cannot have external
ports and names the port. A layout would also be acceptable, if root ports are meant to be
supported.

## Cause

[`importGraph`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L98-L113)
calls `checkExternalPorts` on the graph that is laid out, even if it is the root. A port is
external if it has an edge to a child or an inside self loop, or if it has a label with
`portLabels.placement` `INSIDE`
([L714-L751](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L714-L751)).
For every external port, `transformExternalPort` then reads the label spacings from
`elkgraph.getParent()`
([L859-L864](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L859-L864)).
For the root graph, the parent is `null`.

## Possible fix

At the start of `importGraph`, if `elkgraph.getParent() == null` and `checkExternalPorts` found
external ports, throw an `UnsupportedGraphException`. The message should say that the root graph
cannot have ports with edges to its children (or with inside port labels), and that the graph
should be wrapped in another node. This is the check that #372 suggested.

## Notes

- Control: `root-port-connected-to-child-nested` moves the port and the edge one level down
  (into a child `g` of the root). All three engines lay it out.
- A root port without such an edge or label does not reach `transformExternalPort`.
- elk-rs (Rust port) stops with `UnsupportedGraphException: The root graph has an external port
  ...`.
