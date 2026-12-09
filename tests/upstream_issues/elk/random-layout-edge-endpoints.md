<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: random-layout-edge-endpoints, random-layout-edge-endpoints_port
priority: low
-->

# Core: the random layout routes every edge back to its source node

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** core, `RandomLayoutProvider`

## Summary

`RandomLayoutProvider.randomize` takes the target of an edge from `edge.getSources()`, so every edge starts
and ends at its source node and never reaches its target. For an edge at a port it adds the x coordinate of
the port's node twice and never adds its y coordinate.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "random",
    "elk.randomSeed": 1
  },
  "children": [
    {
      "id": "a",
      "width": 30,
      "height": 30
    },
    {
      "id": "b",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e0",
      "sources": [
        "a"
      ],
      "targets": [
        "b"
      ]
    }
  ]
}
```

With a port (case `random-layout-edge-endpoints_port`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "random",
    "elk.randomSeed": 1
  },
  "children": [
    {
      "id": "a",
      "width": 30,
      "height": 30,
      "ports": [
        {
          "id": "p",
          "x": 30,
          "y": 15,
          "width": 0,
          "height": 0
        }
      ]
    },
    {
      "id": "b",
      "width": 30,
      "height": 30
    }
  ],
  "edges": [
    {
      "id": "e0",
      "sources": [
        "p"
      ],
      "targets": [
        "b"
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2 and elkjs 0.12.2 give the same output. First graph: `a` is at (63.24, 18.08) and `b` at
(28.71, 17.5), both 30 × 30. `e0` starts at (93.24, 33.08) on the right side of `a`, bends four times and ends
at (78.24, 48.08) on the bottom side of `a`. It does not reach `b`.

Second graph: `a` is at (63.24, 18.08), so the port `p` (at (30, 15) in `a`) is at (93.24, 33.08). `e0`
starts and ends at (156.48, 15) = (30 + 2 × 63.24, 15), with all bend points at (125, 15).

## Expected result

Each edge starts at its source (or source port) and ends at its target (or target port).

## Cause

In `randomize` ([`RandomLayoutProvider.java` L149-L180](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/RandomLayoutProvider.java#L149-L180)):

- Line 167 reads `ElkConnectableShape targetShape = edge.getSources().get(0);`; it should be
  `edge.getTargets().get(0)`.
- Lines 159-160 and 175-176 add `getParent().getX()` twice; the second line should add `getParent().getY()`
  to the y coordinate.

## Possible fix

```java
ElkConnectableShape targetShape = edge.getTargets().get(0);   // line 167
...
sourceX += sourcePort.getParent().getX();                       // lines 159-160
sourceY += sourcePort.getParent().getY();
...
targetX += targetPort.getParent().getX();                       // lines 175-176
targetY += targetPort.getParent().getY();
```

I did not test this patch.

## Notes

- A separate draft (`fixed-and-random-edge-sections`) describes the failure of the same method for edges with
  several sections.
- elk-rs 0.12.7 gives the same output as ELK Java (it ports the provider as it is).
