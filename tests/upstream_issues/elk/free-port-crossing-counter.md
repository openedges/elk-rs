<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: free-port-crossing-counter, free-port-crossing-counter_feedback_edges, free-port-crossing-counter_fixed_side_west
priority: high
-->

# Layered: a free port with an incoming and an outgoing edge crashes the crossing counter

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, port sides, crossing minimization

## Summary

A port of a node with free port sides (`portConstraints: FREE`, the default) that has one incoming and one
outgoing edge is put on the WEST side. Its outgoing edge leaves the node to the west and then runs east.
If the graph has no hyperedge, no port with a fixed side and no `feedbackEdges: true`, nothing reroutes this
edge, and the crossing counter of the crossing minimization reads a position that it did not compute for this
count. ELK Java fails with an `ArrayIndexOutOfBoundsException` in `BinaryIndexedTree.add`. elkjs has no array
bounds check: it lays the graph out and draws the edge through the node of the port.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered"
  },
  "children": [
    {
      "id": "a",
      "width": 30,
      "height": 30
    },
    {
      "id": "x",
      "width": 30,
      "height": 30
    },
    {
      "id": "b",
      "width": 30,
      "height": 30,
      "ports": [
        {
          "id": "p",
          "width": 5,
          "height": 5
        }
      ]
    },
    {
      "id": "c",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e1",
      "sources": [
        "a"
      ],
      "targets": [
        "x"
      ]
    },
    {
      "id": "e2",
      "sources": [
        "a"
      ],
      "targets": [
        "p"
      ]
    },
    {
      "id": "e3",
      "sources": [
        "p"
      ],
      "targets": [
        "c"
      ]
    }
  ]
}
```

`b` has one port `p` without a side. `a -> p` enters it, `p -> c` leaves it. `a -> x` only makes `b` share a
layer with another node.

## Actual result

ELK Java 0.12.2:

```
java.lang.ArrayIndexOutOfBoundsException: Index 1 out of bounds for length 1
    at org.eclipse.elk.alg.layered.p3order.counting.BinaryIndexedTree.add(BinaryIndexedTree.java:53)
    at org.eclipse.elk.alg.layered.p3order.counting.CrossingsCounter.countCrossingsOnPorts(CrossingsCounter.java:380)
    at org.eclipse.elk.alg.layered.p3order.counting.CrossingsCounter.countCrossingsBetweenLayers(CrossingsCounter.java:173)
    at org.eclipse.elk.alg.layered.p3order.counting.AllCrossingsCounter.countCrossingsAt(AllCrossingsCounter.java:83)
```

elkjs 0.12.2: the layout succeeds. `p` is on the west side of `b` (`x: -5`). `b` spans x 67 to 97 at y 62, and
`e3` runs straight from (62, 77) to (117, 77), through `b`.

## Expected result

The layout succeeds and `p -> c` does not pass through `b`. With `elk.layered.feedbackEdges: true`
(`free-port-crossing-counter_feedback_edges`) or with the port on a fixed WEST side
(`portConstraints: FIXED_SIDE`, `free-port-crossing-counter_fixed_side_west`), all three engines lay the
graph out and route the edge around `b`.

## Cause

1. `PortSideProcessor.setPortSide` puts a port with a net flow of 0 on the WEST side
   ([`PortSideProcessor.java` L99-L108](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PortSideProcessor.java#L99-L108)). `p` has one incoming and one outgoing edge.
2. Only `InvertedPortProcessor` handles an edge that leaves a WEST port (or enters an EAST port). The edge
   router adds it only for `HYPEREDGES`, `NON_FREE_PORTS` or `feedbackEdges`
   ([`OrthogonalEdgeRouter.java` L178-L187](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p5edges/OrthogonalEdgeRouter.java#L178-L187)). The importer sets `HYPEREDGES` only when a port has more
   than one incoming or more than one outgoing edge ([`ElkGraphImporter.java` L1253-L1257](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/graph/transform/ElkGraphImporter.java#L1253-L1257)).
   So for this graph no processor inserts a dummy node for `p -> c`.
3. `CrossingsCounter.countCrossingsBetweenLayers` numbers the EAST ports of the left layer and the WEST ports
   of the right layer ([`CrossingsCounter.java` L169-L174](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/CrossingsCounter.java#L169-L174),
   [`CrossingsCounter.java` L479-L485](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/CrossingsCounter.java#L479-L485)). `p` is a WEST port of the left layer, so it gets no
   position in this count. `countCrossingsOnPorts` still reads `positionOf(p)`
   ([`CrossingsCounter.java` L366-L385](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/CrossingsCounter.java#L366-L385)). The shared position array holds the value of an
   earlier count of another side (1), and `indexTree.add(1)` on a tree of size 1 fails
   ([`BinaryIndexedTree.java` L51-L59](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/counting/BinaryIndexedTree.java#L51-L59)). elkjs does not check the index and goes on.

## Possible fix

Add `InvertedPortProcessor` when a port of a node with free port sides has both incoming and outgoing edges,
for example by setting a graph property for such ports in `ElkGraphImporter` next to `HYPEREDGES`. The
`feedbackEdges: true` control shows that the processor handles this graph. I did not test a patch of the
importer.

## Notes

- Controls: `free-port-crossing-counter_feedback_edges` and `free-port-crossing-counter_fixed_side_west` lay
  out on all three engines.
- Without `x` (and `a -> x`) ELK Java lays the graph out, but `p -> c` also runs through `b`.
- Related: #463 (closed) had the same exception in the crossing counter, with self-loops as the cause.
  #1218 (closed) had it with BF model order layering. I found no report of this cause.
- elk-rs 0.12.7 stops at the same point with an `UnsupportedGraphException` that names the port.
