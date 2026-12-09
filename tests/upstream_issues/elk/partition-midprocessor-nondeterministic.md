<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: partition-midprocessor-nondeterministic, partition-midprocessor-nondeterministic-copies
priority: low
-->
# Layered: with partitioning, the layout depends on identity hash codes (`HashMultimap` in `PartitionMidprocessor`)

**Version:** ELK 0.12.2 (Java; the code is the same on master `7bdd5a3`) · **Area:** layered, partitioning (`PartitionMidprocessor`)

## Summary

`PartitionMidprocessor` collects the nodes of each partition in a Guava `HashMultimap`. `LNode`
does not override `hashCode`, so the order in which the partition constraint edges are created
depends on identity hash codes. With node promotion `MODEL_ORDER_RIGHT_TO_LEFT` this order
reaches the layout: the same graph laid out several times in one JVM gives different layouts,
and identical copies of a graph in one layout get different layouts. elkjs gave the same layout
in all our runs.

## Steps to reproduce

For Java, import with `ElkGraphJson.forGraph(json).toElk()` and run
`RecursiveGraphLayoutEngine` several times in one JVM (each time on a new import of the JSON).

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.partitioning.activate": "true",
    "elk.layered.layering.nodePromotion.strategy": "MODEL_ORDER_RIGHT_TO_LEFT"
  },
  "children": [
    { "id": "n0", "width": 20, "height": 20, "layoutOptions": { "elk.partitioning.partition": "0" } },
    { "id": "n1", "width": 20, "height": 20, "layoutOptions": { "elk.partitioning.partition": "0" } },
    { "id": "n2", "width": 20, "height": 20, "layoutOptions": { "elk.partitioning.partition": "1" } },
    { "id": "n3", "width": 20, "height": 20, "layoutOptions": { "elk.partitioning.partition": "0" } },
    { "id": "n4", "width": 20, "height": 20, "layoutOptions": { "elk.partitioning.partition": "0" } }
  ],
  "edges": [
    { "id": "e0", "sources": ["n4"], "targets": ["n3"] },
    { "id": "e1", "sources": ["n4"], "targets": ["n1"] },
    { "id": "e2", "sources": ["n4"], "targets": ["n0"] },
    { "id": "e3", "sources": ["n0"], "targets": ["n2"] }
  ]
}
```

Case `partition-midprocessor-nondeterministic-copies` has six compound nodes, each with this
graph as its content (node ids prefixed with `c0_` … `c5_`) and the options on the compound
nodes.

## Actual result

ELK Java gives two layouts. In both, `n4` is at (12, 17), `n0` at (62, 92) and `n2` at
(102, 92), but `n1` and `n3` change places:

- layout A: `n1` at (62, 12), `n3` at (62, 52);
- layout B: `n1` at (62, 52), `n3` at (62, 12).

What we saw:

- 10 layouts of the graph in one JVM (default flags): A 4 times, B 6 times.
- One layout of the six copies (default flags): copies `c1` and `c3` get layout B, the other four
  get layout A.
- Fresh JVMs with default flags: the same layout every time, because HotSpot's identity hash
  sequence repeats in a new process. With `-XX:+UnlockExperimentalVMOptions -XX:hashCode=0`
  (random identity hashes), 12 fresh JVMs gave both layouts, and 6 fresh JVMs gave 6 different
  results for the six copies.

elkjs gave layout A in every run, also 10 times in one `ELK` instance, and for all six copies.

## Expected result

The same layout for the same input, every time.

## Cause

[`PartitionMidprocessor.process`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PartitionMidprocessor.java#L66)
uses `HashMultimap.create()`. `partitionToNodesMap.get(id)` is a hash set of `LNode`s, so
[`connectNodes`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PartitionMidprocessor.java#L100-L119)
creates the constraint ports and edges in identity-hash order. In the example, the order of the
four constraint edges into `n2` changes.

The constraint edges still exist when `NodePromotion` runs (it runs before
`PartitionPostprocessor`). With `MODEL_ORDER_RIGHT_TO_LEFT`,
[`promoteNodeByModelOrder`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/NodePromotion.java#L522-L546)
goes through the incoming edges of a node in list order and appends the promoted nodes to their
new layer in that order. We saw the difference only with this strategy: with `NONE`,
`NIKOLOV` and `DUMMYNODE_PERCENTAGE`, 10 fresh JVMs with `-XX:hashCode=0` gave layout A every
time. Other code that iterates over edges in list order could show the same order with other
graphs.

## Possible fix

Use an insertion-ordered multimap; the nodes are then visited in the order of
`getLayerlessNodes()`:

```java
Multimap<Integer, LNode> partitionToNodesMap = LinkedHashMultimap.create();
```

We built ELK 0.12.2 with this change: 8 fresh JVMs with `-XX:hashCode=0` gave one layout for
each case, layout A for all copies. This is also the layout of elkjs and elk-rs.

The open pull request #1189 (removing Guava) replaces the multimap with
`Map<Integer, Set<LNode>>` built from `HashMap` and `HashSet`. That keeps the identity-hash
order of the nodes. With `LinkedHashSet` for the node sets, it would visit the nodes in the
same order as `LinkedHashMultimap` (not tested).

## Notes

- elk-rs (Rust port) uses insertion order here and gives layout A.
- With `MODEL_ORDER_LEFT_TO_RIGHT`, Java puts all five nodes of the example into one layer
  (x = 12), although `n2` is in partition 1 and there are edges between the nodes. The edges
  from `n4` go against the model order, so this is probably the defect reported separately as
  "model-order-node-promotion-in-layer-edge"; we did not look into it further.
- Similar reports about identity-hash order: #1211 (SPOrE, closed) and #1228 (spline hyperedge
  segments, closed).
- We did not find an existing issue for this (searched for "partition", "promotion",
  "PartitionMidprocessor", "deterministic").
