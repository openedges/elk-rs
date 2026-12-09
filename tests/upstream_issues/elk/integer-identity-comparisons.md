<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: integer-identity-comparisons-cm-group-127, integer-identity-comparisons-cm-group-128, integer-identity-comparisons-cb-source-127, integer-identity-comparisons-cb-source-128, integer-identity-comparisons-preferred-target
priority: medium
-->
# Layered: group model order ids above 127 do not match (`Integer` compared with `==` / `!=`)

**Version:** ELK 0.12.2 (also elkjs 0.12.2; the code is the same on master `7bdd5a3`) · **Area:** layered (group model order, Coffman-Graham layering), mrtree

## Summary

Several places compare two `Integer` objects with `==` or `!=`. Java caches `Integer` objects
only for -128 to 127, so two equal values outside this range are different objects. As a
result, the same graph gets a different layout when its group ids are changed from 127 to 128:

- `elk.layered.considerModelOrder.groupModelOrder.crossingMinimizationId`: two nodes with the
  same id above 127 are treated as members of different groups.
- `...groupModelOrder.cycleBreakingId` never matches `cbPreferredSourceId` or
  `cbPreferredTargetId` above 127.

elkjs behaves the same (its `Integer` emulation has the same cache).

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`. Lay out
each graph once with `127` and once with `128` in all places marked `X`.

Crossing minimization group (case `integer-identity-comparisons-cm-group-127` / `-128`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.crossingMinimization.forceNodeModelOrder": "true",
    "elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES"
  },
  "children": [
    { "id": "s", "width": 30, "height": 30 },
    { "id": "a", "width": 30, "height": 30,
      "layoutOptions": { "elk.layered.considerModelOrder.groupModelOrder.crossingMinimizationId": "X" } },
    { "id": "b", "width": 30, "height": 30,
      "layoutOptions": { "elk.layered.considerModelOrder.groupModelOrder.crossingMinimizationId": "X" } },
    { "id": "t", "width": 30, "height": 30 }
  ],
  "edges": [
    { "id": "e1", "sources": ["s"], "targets": ["b"] },
    { "id": "e2", "sources": ["s"], "targets": ["a"] },
    { "id": "e3", "sources": ["b"], "targets": ["t"] }
  ]
}
```

Preferred source in cycle breaking (case `integer-identity-comparisons-cb-source-127` / `-128`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.cycleBreaking.strategy": "SCC_NODE_TYPE",
    "elk.layered.considerModelOrder.groupModelOrder.cbPreferredSourceId": "X"
  },
  "children": [
    { "id": "a", "width": 20, "height": 20,
      "layoutOptions": { "elk.layered.considerModelOrder.groupModelOrder.cycleBreakingId": "X" } },
    { "id": "b", "width": 20, "height": 20 },
    { "id": "c", "width": 20, "height": 20 }
  ],
  "edges": [
    { "id": "e1", "sources": ["a"], "targets": ["c"] },
    { "id": "e2", "sources": ["c"], "targets": ["b"] },
    { "id": "e3", "sources": ["b"], "targets": ["a"] }
  ]
}
```

## Actual result

ELK Java and elkjs:

- Crossing minimization group: with 127, `a` is at (62, 12) above `b` at (62, 62), in model
  order. With 128, `b` is at (62, 12) above `a` at (62, 62).
- Preferred source: with 127, `a` is the preferred source and is placed first: `a` at x 12,
  `c` at x 52, `b` at x 92. With 128, `b` at x 12, `a` at x 52, `c` at x 92.

## Expected result

The same layout for 128 as for 127. A group id is a number; its value should decide.

## Cause

The option values are `IProperty<Integer>` and are compared as objects:

- [`ModelOrderBarycenterHeuristic.java#L90-L91`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/ModelOrderBarycenterHeuristic.java#L90-L91)
  (used when `forceNodeModelOrder` is set, see
  [`GraphInfoHolder.java#L106-L111`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/GraphInfoHolder.java#L106-L111)):
  `n1.getProperty(..._CROSSING_MINIMIZATION_ID) != n2.getProperty(..._CROSSING_MINIMIZATION_ID)`.
  With the default `cmGroupOrderStrategy: ONLY_WITHIN_GROUP`, two nodes of "different" groups
  get `value = 0`, so their model order is not enforced.
- [`SCCNodeTypeCycleBreaker.java#L80-L81`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/SCCNodeTypeCycleBreaker.java#L80-L81)
  and
  [`#L88-L89`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/SCCNodeTypeCycleBreaker.java#L88-L89):
  `min.getProperty(..._CYCLE_BREAKING_ID) == graph.getProperty(..._CB_PREFERRED_SOURCE_ID)` and
  the same for the preferred target. Above 127 the test is false and the code uses the
  connectivity rule instead.
- [`CoffmanGrahamLayerer.java#L242-L245`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L242-L245):
  `if (iu != iv) return Integer.compare(iu, iv);` on the `Integer` topological numbers. For
  equal numbers of 128 or more it returns 0 instead of going on to the next number. The numbers
  start at 0, so this affects graphs with 129 or more nodes. We replaced the test with
  `!iu.equals(iv)` and laid out 40 random acyclic graphs of 130 to 170 nodes with
  `elk.layered.layering.strategy: COFFMAN_GRAHAM` (`layerBound` 2 to 4): 17 of them got a
  different layout.
- [`mrtree/TreeUtil.java#L115-L116`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/TreeUtil.java#L115-L116)
  and
  [`#L163-L164`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/TreeUtil.java#L163-L164):
  `TREE_LEVEL` of source and target compared with `!=`. This matters only for an edge between
  two nodes on the same level of 128 or deeper; we did not build such a graph.

`Tarjan` has the same problem; it makes the `SCC_*` cycle breakers run forever and is reported
separately ("tarjan-integer-identity").

## Possible fix

Compare values, for example with `Objects.equals(a, b)` (the preferred ids have no default and
can be `null`), `intValue()` or `!iu.equals(iv)`.

We built ELK 0.12.2 with `Objects.equals` in `ModelOrderBarycenterHeuristic` and
`SCCNodeTypeCycleBreaker`: both examples then give the 127 layout also for 128.

## Notes

- elk-rs (Rust port) copies the Java behaviour here, so it also changes the layout at 128.
- The preferred-target branch of `SCCNodeTypeCycleBreaker`
  ([L91-L92](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/SCCNodeTypeCycleBreaker.java#L91-L92))
  has a second problem: it checks `edge.getSource()` instead of `edge.getTarget()`. The source is
  `max` itself, so all outgoing edges of `max` are reversed, also edges that leave the strongly
  connected component. Example (case `integer-identity-comparisons-preferred-target`): nodes `a`,
  `b`, `c` (all 20 × 20), `c` with `cycleBreakingId` 127, graph option `cbPreferredTargetId`
  127, `SCC_NODE_TYPE`, edges `b → c`, `c → b`, `c → a`. Java and elkjs reverse `c → a`, which
  is not in the cycle: `a` is at (12, 12), left of `c` at (52, 48.67). With `edge.getTarget()`,
  only `c → b` is reversed and `a` is at (92, 12), right of `c` at (52, 12).
- We did not find an existing issue for this (searched for "Integer comparison", "group model
  order", "cycleBreakingId", "crossingMinimizationId", "forceNodeModelOrder"). #1179 (open) is
  about the labels of the group model order options, not their values.
