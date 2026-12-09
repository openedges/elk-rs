<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: tarjan-integer-identity-chain-129, tarjan-integer-identity-chain-129-node-type, tarjan-integer-identity-chain-128, tarjan-integer-identity-reversed-edge, tarjan-integer-identity-reversed-edge-greedy
priority: high
-->
# Layered: `SCC_CONNECTIVITY` and `SCC_NODE_TYPE` cycle breaking never finish on a chain of 129 nodes (`Integer ==` in `Tarjan`)

**Version:** ELK 0.12.2 (also elkjs 0.12.2; the code is the same on master `7bdd5a3`) · **Area:** layered, cycle breaking (`Tarjan`, `SCCModelOrderCycleBreaker`)

## Summary

`Tarjan.stronglyConnected` compares the lowlink and the index of a node with `==` on two
`Integer` objects. Java caches `Integer` objects only for -128 to 127, so for the 129th and later
nodes of a depth-first search the comparison is false even when the values are equal. Such a
node is then put into the component of an earlier node. The result is a strongly connected
component that does not exist. With `elk.layered.cycleBreaking.strategy: SCC_CONNECTIVITY` or
`SCC_NODE_TYPE`, this makes an acyclic chain of 129 nodes run forever, and in other acyclic
graphs it reverses an edge.

## Steps to reproduce

The graphs are generated because they have 129 nodes. Pass the result to
`new ELK().layout(graph)` of elkjs, or write it to a file for elk-live or Java
(`ElkGraphJson.forGraph(json).toElk()` and `RecursiveGraphLayoutEngine`).

```js
// A chain n0 -> n1 -> ... -> n128 (no cycle)
const n = 129;
const chain = {
  id: "root",
  layoutOptions: { "elk.algorithm": "layered", "elk.layered.cycleBreaking.strategy": "SCC_CONNECTIVITY" },
  children: Array.from({ length: n }, (_, i) => ({ id: "n" + i, width: 10, height: 10 })),
  edges: Array.from({ length: n - 1 }, (_, i) => ({ id: "e" + i, sources: ["n" + i], targets: ["n" + (i + 1)] })),
};

// r -> p1 -> ... -> p126 -> x -> y (no cycle); y is the second node in the model
const p = Array.from({ length: 126 }, (_, i) => "p" + (i + 1));
const reversedEdge = {
  id: "root",
  layoutOptions: { "elk.algorithm": "layered", "elk.layered.cycleBreaking.strategy": "SCC_CONNECTIVITY" },
  children: ["r", "y", ...p, "x"].map((id) => ({ id, width: 10, height: 10 })),
  edges: [["r", "p1"], ...p.slice(0, -1).map((id, i) => [id, p[i + 1]]), ["p126", "x"], ["x", "y"]]
    .map(([s, t], i) => ({ id: "e" + i, sources: [s], targets: [t] })),
};
```

## Actual result

- `chain`: ELK Java and elkjs give no result after 30 s. The same with `SCC_NODE_TYPE`. With
  `n = 128` (case `tarjan-integer-identity-chain-128`), both lay out the chain.
- `reversedEdge`: ELK Java and elkjs reverse the edge `x → y`: `y` is at (3792, 12), in the layer
  of `p126`, and `x` is at (3822, 13.67), to the right of `y`. The graph is 3844 × 64. With
  `GREEDY` cycle breaking (case `tarjan-integer-identity-reversed-edge-greedy`), all nodes are in
  one row from left to right and `y` is at (3852, 12) (graph 3874 × 34).

## Expected result

A layout for the chain. No reversed edge in `reversedEdge`, because it has no cycle: the same
layout as with `GREEDY`.

## Cause

[`Tarjan.java#L86`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/Tarjan.java#L86):

```java
if (v.getProperty(InternalProperties.TARJAN_LOWLINK) == v.getProperty(InternalProperties.TARJAN_ID)) {
```

Both properties are `IProperty<Integer>`
([`InternalProperties.java#L478-L483`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/options/InternalProperties.java#L478-L483)),
and the values are boxed separately by `setProperty(..., index)` and `Math.min(...)`. For an
index of 128 or more, `==` compares two different objects and is false.

In the chain, the search reaches `n128` with index 128. `n128` is never the root of a component
and stays on the stack. Back at `n127` (index 127, cached `Integer`), the test is true and the
stack is popped down to `n127`, so `{n127, n128}` becomes a component of two nodes. In
[`SCConnectivity.findNodes`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/SCConnectivity.java#L86-L97),
`min = n127` has one incoming edge and `max = n128` has no outgoing edge, so the code reverses
the incoming edges of `n127` that come from the component. There are none, so no edge is
reversed, and the
[`while (true)` loop of `SCCModelOrderCycleBreaker.process`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/SCCModelOrderCycleBreaker.java#L99-L123)
finds the same component again, forever. `SCCNodeTypeCycleBreaker` extends the same class and
does the same.

In `reversedEdge`, the search gives `x` index 127 and `y` index 128, so `{x, y}` becomes a
component. `min = y` has one incoming edge and `max = x` has one outgoing edge; because `1 > 1`
is false, the outgoing edges of `x` inside the component are reversed, that is `x → y`. In the
next round, `y` is a new search root with index 128. The test fails again, the stack is cleared
after the root, no component is found, and the loop ends.

The two `TARJAN_ID == -1` tests
([L49](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/Tarjan.java#L49),
[L75](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/Tarjan.java#L75))
compare with an `int` literal and are correct.

## Possible fix

Compare the values:

```java
if (v.getProperty(InternalProperties.TARJAN_LOWLINK).intValue()
        == v.getProperty(InternalProperties.TARJAN_ID).intValue()) {
```

We built ELK 0.12.2 with this change: the chain of 129 nodes is laid out (the same layout as
elk-rs), and `reversedEdge` gives the same layout as with `GREEDY`.

As an extra safety measure, the `while (true)` loop could stop when `findNodes` selects no edge
to reverse (not tested).

## Notes

- elk-rs (Rust port) compares the values and lays out both graphs without a reversed edge.
- `Integer` identity comparisons in other layered and mrtree code (group ids, Coffman-Graham) are
  reported separately ("integer-identity-comparisons").
- We did not find an existing issue for this (searched for "Tarjan", "SCC", "strongly connected").
