<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: radial-next-level-set-nondeterministic, radial-next-level-set-nondeterministic-copies
priority: low
-->
# Radial: overlap removal depends on identity hash codes (`HashSet` in `RadialUtil.getNextLevelNodeSet`)

**Version:** ELK 0.12.2 (Java; the code is the same on master `7bdd5a3`) · **Area:** radial, overlap removal (`RadiusExtensionOverlapRemoval`, `RadialUtil`)

## Summary

`RadiusExtensionOverlapRemoval` gets the nodes of each ring after the first one from
`RadialUtil.getNextLevelNodeSet`, which returns a `HashSet<ElkNode>`. `ElkNode` does not override
`hashCode`, so the order of the ring depends on identity hash codes. The overlap removal uses
this order, so the same graph laid out several times in one JVM gives different layouts, and
identical copies of a graph in one layout get different layouts. elkjs gave the same layout in
all our runs.

## Steps to reproduce

For Java, import with `ElkGraphJson.forGraph(json).toElk()` and run
`RecursiveGraphLayoutEngine` several times in one JVM (each time on a new import of the JSON).

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "radial", "elk.radial.radius": "1" },
  "children": [
    { "id": "r", "width": 10, "height": 30 },
    { "id": "a", "width": 30, "height": 30 },
    { "id": "b", "width": 10, "height": 30 },
    { "id": "c", "width": 20, "height": 30 },
    { "id": "d", "width": 20, "height": 20 },
    { "id": "e", "width": 10, "height": 10 }
  ],
  "edges": [
    { "id": "e0", "sources": ["r"], "targets": ["a"] },
    { "id": "e1", "sources": ["a"], "targets": ["b"] },
    { "id": "e2", "sources": ["a"], "targets": ["c"] },
    { "id": "e3", "sources": ["a"], "targets": ["d"] },
    { "id": "e4", "sources": ["a"], "targets": ["e"] }
  ]
}
```

The small radius makes the rings overlap, so the overlap removal has to move them. Case
`radial-next-level-set-nondeterministic-copies` has six compound nodes (`"elk.algorithm":
"layered"` on the root), each with this graph as its content (node ids prefixed with `c0_` …
`c5_`) and the radial options on the compound nodes.

## Actual result

ELK Java gives two layouts (rounded):

| node | layout A | layout B |
|---|---|---|
| `r` | (52.26, 43.97) | (50.35, 41.97) |
| `a` | (41.26, 43.97) | (39.35, 41.97) |
| `b` | (75.19, 73.00) | (72.04, 69.43) |
| `c` | (12.00, 55.19) | (12.00, 52.59) |
| `d` | (45.66, 12.00) | (43.84, 12.00) |
| `e` | (86.28, 39.44) | (82.54, 38.22) |
| graph size | 108.28 × 115.00 | 104.54 × 111.43 |

What we saw:

- 10 layouts of the graph in one JVM (default flags): A 7 times, B 3 times.
- One layout of the six copies (default flags): copies `c0` and `c1` get layout B, the other four
  get layout A.
- Fresh JVMs with default flags: layout A every time, because HotSpot's identity hash sequence
  repeats in a new process. With `-XX:+UnlockExperimentalVMOptions -XX:hashCode=0` (random
  identity hashes), 12 fresh JVMs gave both layouts, and 6 fresh JVMs gave 5 different results
  for the six copies.

elkjs gave layout A in every run, also 10 times in one `ELK` instance, and for all six copies.

## Expected result

The same layout for the same input, every time.

## Cause

[`RadialUtil.getNextLevelNodeSet`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialUtil.java#L224-L231)
collects the next ring in a `HashSet`, and so does
[`getSuccessorSet`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/RadialUtil.java#L76-L88),
which it calls for each node. In the example, the second ring `{b, c, d, e}` comes out in
identity-hash order.

[`RadiusExtensionOverlapRemoval.extend`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/overlaps/RadiusExtensionOverlapRemoval.java#L57-L95)
passes this order to the next ring (L93) and uses it in two places:

- [`overlapLayer`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/AbstractRadiusExtensionCompaction.java#L163-L177)
  checks only list neighbours (`i` and `i + 1`, and the last with the first), so the order
  decides whether the ring counts as overlapping and how often it is extended (L65-L67);
- the first node of the list decides how far the next ring is moved (L74-L78 and L82-L84).

The sorter at
[L91-L93](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/overlaps/RadiusExtensionOverlapRemoval.java#L91-L93)
does not change this: it sorts a new copy of the set, and `extend` is then called with another
new copy in hash order. With the default `elk.radial.sorter: NONE` there is no sorter.

## Possible fix

Keep the insertion order in both methods of `RadialUtil`:

```java
// getSuccessorSet
Set<ElkNode> successors = new LinkedHashSet<>();
// getNextLevelNodeSet
Set<ElkNode> successors = new LinkedHashSet<ElkNode>();
```

We built ELK 0.12.2 with this change: 8 fresh JVMs with `-XX:hashCode=0` gave one layout for
each case, layout A for all copies. This is also the layout of elkjs and elk-rs.

Separately, `extend` probably should pass the sorted list to the recursive call (we did not test
this):

```java
List<ElkNode> nextLevel = new ArrayList<>(nextLevelNodes);
if (sorter != null) {
    sorter.sort(nextLevel);
}
extend(graph, nextLevel, progressMonitor);
```

## Notes

- elk-rs (Rust port) uses insertion order here and gives layout A.
- Similar reports about identity-hash order: #1211 (SPOrE, closed) and #1228 (spline hyperedge
  segments, closed).
- We did not find an existing issue for this (searched for "radial", "overlap radial",
  "getNextLevelNodeSet", "deterministic").
