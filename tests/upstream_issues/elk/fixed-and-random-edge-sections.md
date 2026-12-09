<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: fixed-and-random-edge-sections_fixed, fixed-and-random-edge-sections_fixed_all_sections, fixed-and-random-edge-sections_random, fixed-and-random-edge-sections_random_one_section
priority: low
-->

# Core: fixed and random layouts fail on edges with no or several edge sections

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** core, `FixedLayoutProvider`, `RandomLayoutProvider`

## Summary

Two small defects in the edge section handling of the core layout providers:

1. `fixed` with `elk.edgeRouting: ORTHOGONAL` computes junction points for every edge. When another edge at
   the same port has no edge section, it fails with an `IndexOutOfBoundsException` from EMF. The code meant to
   throw an `IllegalArgumentException` with a clear message here, but it checks the wrong edge.
2. `random` keeps only one section of an edge with several sections. The loop that removes the extra sections
   calls `remove()` without `next()` and fails with an `IllegalStateException`.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

Fixed layout (case `fixed-and-random-edge-sections_fixed`): `e2` has no section.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "fixed",
    "elk.edgeRouting": "ORTHOGONAL"
  },
  "children": [
    {
      "id": "a",
      "x": 0,
      "y": 0,
      "width": 20,
      "height": 20,
      "ports": [
        {
          "id": "p",
          "x": 20,
          "y": 10,
          "width": 0,
          "height": 0
        }
      ]
    },
    {
      "id": "b",
      "x": 100,
      "y": 0,
      "width": 20,
      "height": 20
    },
    {
      "id": "c",
      "x": 100,
      "y": 60,
      "width": 20,
      "height": 20
    }
  ],
  "edges": [
    {
      "id": "e1",
      "sources": [
        "p"
      ],
      "targets": [
        "b"
      ],
      "sections": [
        {
          "id": "s1",
          "startPoint": {
            "x": 20,
            "y": 10
          },
          "endPoint": {
            "x": 100,
            "y": 10
          }
        }
      ]
    },
    {
      "id": "e2",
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

Random layout (case `fixed-and-random-edge-sections_random`): `e0` has two chained sections.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "random"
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
      ],
      "sections": [
        {
          "id": "s0",
          "startPoint": {
            "x": 30,
            "y": 15
          },
          "endPoint": {
            "x": 40,
            "y": 15
          },
          "outgoingSections": [
            "s1"
          ]
        },
        {
          "id": "s1",
          "startPoint": {
            "x": 40,
            "y": 15
          },
          "endPoint": {
            "x": 50,
            "y": 15
          },
          "incomingSections": [
            "s0"
          ]
        }
      ]
    }
  ]
}
```

## Actual result

ELK Java 0.12.2, fixed:

```
org.eclipse.emf.common.util.BasicEList$BasicIndexOutOfBoundsException: index=0, size=0
    at org.eclipse.emf.common.util.BasicEList.get(BasicEList.java:345)
    at org.eclipse.elk.core.util.ElkUtil.determineJunctionPoints(ElkUtil.java:543)
    at org.eclipse.elk.core.util.ElkUtil.determineJunctionPoints(ElkUtil.java:494)
    at org.eclipse.elk.core.util.FixedLayoutProvider.generateJunctionPoints(FixedLayoutProvider.java:216)
    at org.eclipse.elk.core.util.FixedLayoutProvider.layout(FixedLayoutProvider.java:136)
```

ELK Java 0.12.2, random:

```
java.lang.IllegalStateException
    at org.eclipse.emf.common.util.AbstractEList$EIterator.remove(AbstractEList.java:723)
    at org.eclipse.elk.core.util.RandomLayoutProvider.randomize(RandomLayoutProvider.java:191)
    at org.eclipse.elk.core.util.RandomLayoutProvider.randomize(RandomLayoutProvider.java:123)
    at org.eclipse.elk.core.util.RandomLayoutProvider.layout(RandomLayoutProvider.java:72)
```

elkjs 0.12.2 fails with the same two exceptions.

## Expected result

1. The fixed layout keeps the given coordinates and skips the junction points of edges without a section
   (or fails with the intended message). When every edge has a section
   (`fixed-and-random-edge-sections_fixed_all_sections`), all three engines lay the graph out.
2. The random layout replaces the sections of the edge with one new section, as the comment at line 188 says.
   With one section (`fixed-and-random-edge-sections_random_one_section`), all three engines lay the graph out.

## Cause

1. `ElkUtil.determineJunctionPoints(edge, port, reverse)` loops over all edges at the port and checks
   `edge.getSections().size() != 1`, the edge it was called for, instead of `otherEdge`
   ([`ElkUtil.java` L537-L543](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/ElkUtil.java#L537-L543)). The next line reads `otherEdge.getSections().get(0)`. `FixedLayoutProvider` calls this
   for every outgoing edge when the edge routing is `ORTHOGONAL` ([`FixedLayoutProvider.java` L132-L139](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/FixedLayoutProvider.java#L132-L139), [`FixedLayoutProvider.java` L214-L222](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/FixedLayoutProvider.java#L214-L222)).
2. `RandomLayoutProvider.randomize` removes sections with

   ```java
   ListIterator<ElkEdgeSection> sections = edge.getSections().listIterator();
   while (sections.hasNext()) {
       sections.remove();
   }
   ```

   ([`RandomLayoutProvider.java` L187-L193](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/util/RandomLayoutProvider.java#L187-L193)). `remove()` before `next()` throws. With `next()` added, the loop would remove all
   sections, and line 195 (`edge.getSections().get(0)`) would fail; the comment says the last section should
   stay.

## Possible fix

1. Check `otherEdge.getSections().size()` at line 538, and let `FixedLayoutProvider` skip edges without
   exactly one section when it generates junction points.
2. Keep one section, for example `while (edge.getSections().size() > 1) { edge.getSections().remove(0); }`.

I did not test these patches.

## Notes

- Both inputs are valid ELK JSON: an edge may have no section, and a graph can carry the sections of an
  earlier layout.
- A separate draft (`random-layout-edge-endpoints`) describes wrong edge end points of the random layout.
- elk-rs 0.12.7 stops both graphs with an `UnsupportedGraphException` that names the edge section problem.
