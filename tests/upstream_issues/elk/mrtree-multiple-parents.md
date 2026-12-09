<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: mrtree-multiple-parents_diamond, mrtree-multiple-parents_fan, mrtree-multiple-parents_ladder, mrtree-multiple-parents_diamond_dfs
priority: medium
-->
# Mr. Tree: `searchOrder: BFS` does not compute a spanning tree; a node with two parents fails with `StackOverflowError` or `StringIndexOutOfBoundsException`, or runs for a very long time

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** mrtree, `DFSTreeifyer.bfs`

## Summary

Mr. Tree "computes a spanning tree of the input graph"
([`Tree.melk` L35](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/Tree.melk#L35)),
and `elk.mrtree.searchOrder` selects "which search order to use when computing a spanning tree"
([L125-L130](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/Tree.melk#L125-L130)).
With the default `DFS` this works. With `BFS`, a node that is reached from two nodes keeps both
incoming edges, so it has two parents. The later phases assume a tree and fail. A diamond of four
nodes is enough.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "mrtree", "elk.mrtree.searchOrder": "BFS" },
  "children": [
    { "id": "r", "width": 30, "height": 30 },
    { "id": "a", "width": 30, "height": 30 },
    { "id": "b", "width": 30, "height": 30 },
    { "id": "c", "width": 30, "height": 30 }
  ],
  "edges": [
    { "id": "e0", "sources": ["r"], "targets": ["a"] },
    { "id": "e1", "sources": ["r"], "targets": ["b"] },
    { "id": "e2", "sources": ["a"], "targets": ["c"] },
    { "id": "e3", "sources": ["b"], "targets": ["c"] }
  ]
}
```

Two more graphs in the cases:

- `mrtree-multiple-parents_fan`: edges `r→a`, `r→b`, `a→b`, `a→c`, `b→c` (`b` is reached on paths
  of length 1 and 2).
- `mrtree-multiple-parents_ladder`: a root and 13 levels of two nodes each, with edges from both
  nodes of a level to both nodes of the next level (27 nodes, 50 edges).

## Actual result

ELK Java:

- Diamond: `java.lang.StackOverflowError`, repeating
  `org.eclipse.elk.alg.mrtree.p3place.NodePlacer.secondWalk(NodePlacer.java:341)`.
- Fan: `java.lang.StringIndexOutOfBoundsException: Range [0, 5) out of bounds for length 4` at
  `org.eclipse.elk.alg.mrtree.intermediate.FanProcessor.calculateFan(FanProcessor.java:128)`.
- Ladder: no result after 30 s. A thread dump shows `FanProcessor.calculateFan` (L129). Smaller
  ladders fail with the `StackOverflowError` of the diamond; on our machine (under load) this took
  5 s for 10 two-node levels and about 40 s for 11; with 12 there was no result after 120 s.

elkjs: `Maximum call stack size exceeded` (diamond),
`java.lang.StringIndexOutOfBoundsException: fromIndex: 0, toIndex: 5, length: 4` (fan), no result
after 30 s (ladder).

## Expected result

A layout of a spanning tree, as with `"elk.mrtree.searchOrder": "DFS"` (case
`mrtree-multiple-parents_diamond_dfs`: the diamond with `DFS`, laid out by Java and elkjs).

## Cause

[`DFSTreeifyer.bfs`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/p1treeify/DFSTreeifyer.java#L167-L190)
marks a node as visited when it is taken from the queue
([L173](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/p1treeify/DFSTreeifyer.java#L173)),
not when it is added
([L186](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/p1treeify/DFSTreeifyer.java#L186)).
In the diamond, `a` and `b` both find `c` unvisited, so neither `a→c` nor `b→c` is eliminated,
and `c` is in the queue twice. (`dfs` marks a node before it visits the children, so it keeps
only one incoming edge per node.)

The later phases then work on a graph that is not a tree:

- The level lists of `NeighborsProcessor` contain `c` once for each parent. For two consecutive
  entries with the same parent, it sets the right sibling
  ([L110-L111](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/intermediate/NeighborsProcessor.java#L110-L111)),
  so `c` becomes its own right sibling, and
  [`NodePlacer.secondWalk`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/p3place/NodePlacer.java#L340-L341)
  follows the sibling chain forever.
- In the fan graph, a node is in two levels and the identifiers of one level get different
  lengths; `FanProcessor.calculateFan` takes prefixes up to the length of the last identifier of
  the level
  ([L126-L128](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.mrtree/src/org/eclipse/elk/alg/mrtree/intermediate/FanProcessor.java#L126-L128)).
- In the ladder, the level lists have one entry per path from the root, and the number of paths
  doubles with each level.

## Possible fix

Mark a node as visited when it is added to the queue:

```java
private void bfs(final TNode startNode) {
    LinkedList<TNode> nodeQueue = new LinkedList<TNode>();
    nodeQueue.add(startNode);
    visited[startNode.id] = 1;

    do {
        TNode node = nodeQueue.removeFirst();

        for (TEdge tEdge : node.getOutgoingEdges()) {
            TNode target = tEdge.getTarget();
            if (visited[target.id] == 1) {
                eliminated.add(tEdge);
            } else if (visited[target.id] == 2) {
                visited[target.id] = 1;
            } else {
                visited[target.id] = 1;
                nodeQueue.addLast(target);
            }
        }
    } while (!nodeQueue.isEmpty());
}
```

We compiled `DFSTreeifyer` with this change and put it before the ELK 0.12.2 jars on the
classpath: the diamond, the fan graph, a ladder with 39 two-node levels and the two elk-rs fixtures
named below were laid out. The change also removes the second of two parallel edges, as `dfs` does.

## Notes

- Control: `mrtree-multiple-parents_diamond_dfs` (the diamond with `DFS`) is laid out by Java and
  elkjs.
- elk-rs (Rust port) keeps Java's treeifier for parity and stops with `UnsupportedGraphException`
  for these graphs; its fixtures `mrtree_sibling_cycle` and `mrtree_fan_identifier_lengths` are
  larger graphs with the same cause.
