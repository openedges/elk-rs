<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: radial-cycle-stack-overflow_self_loop, radial-cycle-stack-overflow_two_cycle, radial-cycle-stack-overflow_two_cycle_leaf_number, radial-cycle-stack-overflow_back_to_root
priority: medium
-->
# Radial: a cycle or a self-loop below the root ends with `StackOverflowError` instead of "The given graph is not a tree!"

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** radial, `RadialLayoutProvider`,
`RadialUtil`, wedge criteria

## Summary

The radial algorithm "takes a tree"
([`Radial.melk` L30](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/Radial.melk#L30)).
`RadialLayoutProvider` only checks that some node has no incoming edge. If a cycle can be reached
from that root, the recursive wedge computation follows the cycle forever. A self-loop on any node
except the root is enough.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "radial" },
  "children": [
    { "id": "r", "width": 30, "height": 30 },
    { "id": "a", "width": 30, "height": 30 }
  ],
  "edges": [
    { "id": "e0", "sources": ["r"], "targets": ["a"] },
    { "id": "e1", "sources": ["a"], "targets": ["a"] }
  ]
}
```

The same happens with a cycle of two nodes below the root (`r→a`, `a→b`, `b→a`, case
`radial-cycle-stack-overflow_two_cycle`).

## Actual result

ELK Java:

```
java.lang.StackOverflowError
    at org.eclipse.elk.graph.util.ElkGraphUtil.allOutgoingEdges(ElkGraphUtil.java:481)
    at org.eclipse.elk.alg.radial.RadialUtil.getSuccessors(RadialUtil.java:57)
    at org.eclipse.elk.alg.radial.p1position.wedge.AnnulusWedgeByNodeSpace.calculateWedgeSpace(AnnulusWedgeByNodeSpace.java:32)
    at org.eclipse.elk.alg.radial.p1position.wedge.AnnulusWedgeByNodeSpace.calculateWedgeSpace(AnnulusWedgeByNodeSpace.java:39)
    at org.eclipse.elk.alg.radial.p1position.wedge.AnnulusWedgeByNodeSpace.calculateWedgeSpace(AnnulusWedgeByNodeSpace.java:39)
    ...
```

elkjs: `Maximum call stack size exceeded`.

With `"elk.radial.wedgeCriteria": "LEAF_NUMBER"` the two-node cycle also ends with
`StackOverflowError`, in `RadialUtil.getNumberOfLeaves` (case `..._two_cycle_leaf_number`).

## Expected result

The same error as for a cycle through the root (case `radial-cycle-stack-overflow_back_to_root`,
edges `r→a` and `a→r`), which Java and elkjs report as
`java.lang.IllegalArgumentException: The given graph is not a tree!`.

## Cause

[`RadialLayoutProvider.layout`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialLayoutProvider.java#L52-L57)
throws "The given graph is not a tree!" only when
[`RadialUtil.findRoot`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialUtil.java#L97-L105)
finds no node without incoming edges. A cycle below such a node passes this check.
[`RadialUtil.getSuccessors`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialUtil.java#L54-L66)
returns the target of every outgoing edge, including the node itself for a self-loop, and the
recursions over successors have no visited set:
[`AnnulusWedgeByNodeSpace.calculateWedgeSpace`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/wedge/AnnulusWedgeByNodeSpace.java#L31-L42)
(default criterion), and
[`RadialUtil.getNumberOfLeaves`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialUtil.java#L128-L139)
(`LEAF_NUMBER`).

## Possible fix

After `findRoot`, walk the graph from the root (iteratively) and throw the existing
"The given graph is not a tree!" (or an `UnsupportedGraphException`) when an edge leads back to a
node on the current path, including a self-loop. The same walk could also reject a node that is
reached from two parents: such graphs are not trees either, and they can make the overlap removal
run forever (see the separate report about `RadiusExtensionOverlapRemoval`).

## Notes

- Control: `radial-cycle-stack-overflow_back_to_root` shows the existing check.
- elk-rs (Rust port) checks for a cycle reachable from the root and throws
  `UnsupportedGraphException: The edges that can be reached from the root node form a cycle, the
  radial layout algorithm can only lay out a tree.`
