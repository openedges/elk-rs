<!--
upstream: eclipse-elk/elk#874 (comment on an open issue)
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: single-edge-wrapping-long-edge-joiner, single-edge-wrapping-long-edge-joiner_issue_874, single-edge-wrapping-long-edge-joiner_east_port
priority: medium
-->

# Comment for #874: cause, a second minimal graph and a tested fix

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, graph wrapping (`SINGLE_EDGE`), `LongEdgeJoiner`

This comment adds to #874 (`IndexOutOfBoundsException` when wrapping at a node with a layer constraint): the
graph of #874 still fails in ELK 0.12.2, the same failure also happens without a layer constraint, and the
cause is the cut at a dummy node, not the layer constraint itself.

## Summary

`SINGLE_EDGE` wrapping reverses the incoming edges of every node in the first layer of a new row. When such
an edge comes from a long edge dummy node, the reversed edge enters the dummy on its EAST port, and the dummy
is left without an outgoing edge. `LongEdgeJoiner` then takes the first outgoing edge of that port and fails
with an `IndexOutOfBoundsException`. In #874 the dummy belongs to the edge to the `LAST_SEPARATE` node; in the
graph below it belongs to an edge that leaves a WEST port with a fixed side (an inverted port).

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.wrapping.strategy": "SINGLE_EDGE"
  },
  "children": [
    {
      "id": "c0",
      "width": 30,
      "height": 30
    },
    {
      "id": "c1",
      "width": 30,
      "height": 30,
      "ports": [
        {
          "id": "p",
          "width": 5,
          "height": 5,
          "layoutOptions": {
            "elk.port.side": "WEST"
          }
        }
      ],
      "layoutOptions": {
        "elk.portConstraints": "FIXED_SIDE"
      }
    },
    {
      "id": "c2",
      "width": 30,
      "height": 30
    },
    {
      "id": "c3",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e0",
      "sources": [
        "c0"
      ],
      "targets": [
        "c1"
      ]
    },
    {
      "id": "e2",
      "sources": [
        "c2"
      ],
      "targets": [
        "c3"
      ]
    },
    {
      "id": "ep",
      "sources": [
        "p"
      ],
      "targets": [
        "c2"
      ]
    }
  ]
}
```

The graph of #874 as JSON (case `single-edge-wrapping-long-edge-joiner_issue_874`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.wrapping.strategy": "SINGLE_EDGE",
    "elk.layered.wrapping.correctionFactor": 0.0001
  },
  "children": [
    {
      "id": "n1",
      "width": 30,
      "height": 30
    },
    {
      "id": "n2",
      "width": 30,
      "height": 30
    },
    {
      "id": "n3",
      "width": 30,
      "height": 30
    },
    {
      "id": "n4",
      "width": 30,
      "height": 30
    },
    {
      "id": "n5",
      "width": 30,
      "height": 30,
      "layoutOptions": {
        "elk.layered.layering.layerConstraint": "LAST_SEPARATE"
      }
    }
  ],
  "edges": [
    {
      "id": "e1",
      "sources": [
        "n1"
      ],
      "targets": [
        "n2"
      ]
    },
    {
      "id": "e2",
      "sources": [
        "n2"
      ],
      "targets": [
        "n3"
      ]
    },
    {
      "id": "e3",
      "sources": [
        "n3"
      ],
      "targets": [
        "n4"
      ]
    },
    {
      "id": "e4",
      "sources": [
        "n4"
      ],
      "targets": [
        "n2"
      ]
    },
    {
      "id": "e5",
      "sources": [
        "n3"
      ],
      "targets": [
        "n5"
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2, both graphs:

```
java.lang.IndexOutOfBoundsException: Index 0 out of bounds for length 0
    at java.base/java.util.ArrayList.get(ArrayList.java:427)
    at org.eclipse.elk.alg.layered.intermediate.LongEdgeJoiner.joinAt(LongEdgeJoiner.java:125)
    at org.eclipse.elk.alg.layered.intermediate.LongEdgeJoiner.process(LongEdgeJoiner.java:83)
```

elkjs 0.12.2, both graphs: `java.lang.IndexOutOfBoundsException: Index: 0, Size: 0`.

## Expected result

The layout succeeds. With the port of `c1` on the EAST side (`single-edge-wrapping-long-edge-joiner_east_port`),
so that no dummy node is in the cut, all three engines lay the graph out.

## Cause

`SingleEdgeGraphWrapper.performCuts` moves the layers after a cut to a new row and, for every node of the
first layer of that row, reverses each incoming edge with `e.reverse(graph, true)` and inserts dummy nodes
for the reversed edge ([`SingleEdgeGraphWrapper.java` L264-L273](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L264-L273)). When the source of such an edge is a normal node, this works. When
it is a long edge dummy, the reversed edge (with its new dummies) ends at the EAST port of that dummy, so the
dummy has two incoming edges and no outgoing edge. A trace of the graph of #874 after
`SingleEdgeGraphWrapper` shows such a dummy `d` with `n3.E -> d.W` and `d'.E -> d.E`, where `d'` is a dummy
of the reversed edge to `n5`.

`LongEdgeJoiner.joinAt` expects one outgoing edge on the EAST port for each incoming edge on the WEST port and
reads `outputPortEdges.get(0)` ([`LongEdgeJoiner.java` L104-L140](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/LongEdgeJoiner.java#L104-L140), line 125).

`GraphStats.isCutAllowed` allows a cut when a single pair of nodes is connected across it
([`GraphStats.java` L346-L376](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/GraphStats.java#L346-L376)); it does not check whether that pair contains a dummy node. #1245 (for #1079) already
forbids cuts next to label layers in the same method.

## Possible fix

Do not cut where the connected pair includes a dummy node. In `GraphStats.isCutAllowed(Layer, Layer)`, before
`return cutAllowed;`:

```java
if (cutAllowed && n2 != null
        && (n1.getType() != NodeType.NORMAL || n2.getType() != NodeType.NORMAL)) {
    return false;
}
```

With this change (a local patch), both graphs above and the elk-rs test fixture
`single_edge_wrapping_long_edge_joiner` lay out. I did not run other tests with the patch.

## Notes

- Related: #1079 (closed, fixed by #1245) was a crash of `SINGLE_EDGE` wrapping at label layers.
- elk-rs 0.12.7 stops with an `UnsupportedGraphException` ("A long edge dummy node has more incoming than
  outgoing edges.").
