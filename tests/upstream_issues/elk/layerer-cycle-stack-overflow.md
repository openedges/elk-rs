<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: layerer-cycle-stack-overflow_longest_path, layerer-cycle-stack-overflow_longest_path_source, layerer-cycle-stack-overflow_coffman_graham, layerer-cycle-stack-overflow_stretch_width, layerer-cycle-stack-overflow_min_width, layerer-cycle-stack-overflow_interactive_layerer, layerer-cycle-stack-overflow_network_simplex, layerer-cycle-stack-overflow_network_simplex_no_partitioning, layerer-cycle-stack-overflow_interactive_cycle_breaker, layerer-cycle-stack-overflow_bf_model_order, layerer-cycle-stack-overflow_df_model_order, layerer-cycle-stack-overflow_greedy
priority: high
-->
# Layered: with partitioning, `MODEL_ORDER` and `INTERACTIVE` cycle breaking undo the partition edge reversal; the layerers then overflow the stack, loop until out of memory, or ignore the partitions

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, `PartitionPreprocessor`,
`ModelOrderCycleBreaker`, `InteractiveCycleBreaker`, phase 2 layerers

## Summary

With `elk.partitioning.activate: true`, `PartitionPreprocessor` reverses every edge that goes from
a higher to a lower partition. `ModelOrderCycleBreaker` (`elk.layered.cycleBreaking.strategy:
MODEL_ORDER`) then reverses every edge that goes against the model order, including the edges that
the preprocessor has just reversed. `InteractiveCycleBreaker` does the same for edges that go
against the node positions. `PartitionMidprocessor` then adds constraint edges from each partition
to the next one, so the layerer gets a cycle. Two nodes and one edge are enough. What happens
depends on the layering strategy:

| `elk.layered.layering.strategy` | ELK Java 0.12.2 | elkjs 0.12.2 |
|---|---|---|
| `NETWORK_SIMPLEX` (default) | layout that ignores the partitions | same |
| `LONGEST_PATH` | `StackOverflowError` | `Maximum call stack size exceeded` |
| `LONGEST_PATH_SOURCE` | `StackOverflowError` | `Maximum call stack size exceeded` |
| `COFFMAN_GRAHAM` | `StackOverflowError` | `Maximum call stack size exceeded` |
| `STRETCH_WIDTH` | `OutOfMemoryError` after about 10 s (`-Xmx2g`) | the Node.js process aborts after about 25 s: heap out of memory |
| `MIN_WIDTH` | `OutOfMemoryError` after about 20 s (`-Xmx2g`) | no result after 30 s (abort: heap out of memory after about 70 s) |
| `INTERACTIVE` | `OutOfMemoryError` after about 20 s (`-Xmx2g`) | no result after 30 s (abort: heap out of memory after about 55 s) |
| `BF_MODEL_ORDER`, `DF_MODEL_ORDER` | `UnsupportedGraphException` (their own check) | same |

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.partitioning.activate": true,
    "elk.layered.cycleBreaking.strategy": "MODEL_ORDER",
    "elk.layered.layering.strategy": "LONGEST_PATH"
  },
  "children": [
    { "id": "n0", "width": 30, "height": 30, "layoutOptions": { "elk.partitioning.partition": 1 } },
    { "id": "n1", "width": 30, "height": 30, "layoutOptions": { "elk.partitioning.partition": 0 } }
  ],
  "edges": [{ "id": "e0", "sources": ["n0"], "targets": ["n1"] }]
}
```

Change `elk.layered.layering.strategy` to get the other rows of the table. Without that option
(network simplex layering), the layout is the same as the layout without
`elk.partitioning.activate`: `n0` (partition 1) is left of `n1` (partition 0).

`INTERACTIVE` cycle breaking does the same when the node positions go against the partitions
(case `layerer-cycle-stack-overflow_interactive_cycle_breaker`: the same graph with
`"elk.layered.cycleBreaking.strategy": "INTERACTIVE"`, `n0` at `x: 0` and `n1` at `x: 100`).

## Actual result

ELK Java, `LONGEST_PATH`:

```
java.lang.StackOverflowError
    at org.eclipse.elk.alg.layered.p2layers.LongestPathLayerer.visit(LongestPathLayerer.java:106)
    at org.eclipse.elk.alg.layered.p2layers.LongestPathLayerer.visit(LongestPathLayerer.java:112)
    at org.eclipse.elk.alg.layered.p2layers.LongestPathLayerer.visit(LongestPathLayerer.java:112)
    ...
```

`LONGEST_PATH_SOURCE` recurses in `LongestPathSourceLayerer.visit` (L115), `COFFMAN_GRAHAM` in
`CoffmanGrahamLayerer.dfs` (L291). `STRETCH_WIDTH` adds a new empty layer in every round
(`StretchWidthLayerer.java:182-183`); `MIN_WIDTH` and `INTERACTIVE` also run until the heap is full.
elkjs: see the table.

## Expected result

A layout with `n1` (partition 0) left of `n0` (partition 1), as with the default `GREEDY` cycle
breaking (case `layerer-cycle-stack-overflow_greedy`, laid out by Java and elkjs).

## Cause

1. [`PartitionPreprocessor.reverse`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PartitionPreprocessor.java#L141-L153)
   reverses `n0 → n1` to `n1 → n0` before phase 1 and protects it only with
   `PRIORITY_DIRECTION` 1000. The class comment
   ([L33-L44](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PartitionPreprocessor.java#L33-L44))
   assumes that "the cycle breaker should not reverse any such edge again", because such an edge
   is not on a cycle when all nodes have a partition.
2. That assumption holds for cycle breakers that only reverse edges on cycles (and `GREEDY`
   uses the priority). It does not hold for
   [`ModelOrderCycleBreaker`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/ModelOrderCycleBreaker.java#L74-L97),
   which reverses every edge whose target has a lower model order (`n1 → n0` goes back to
   `n0 → n1`), and for
   [`InteractiveCycleBreaker`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p1cycles/InteractiveCycleBreaker.java#L62-L81),
   which reverses every edge whose target is further left. Neither reads `PRIORITY_DIRECTION`.
3. [`PartitionMidprocessor`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/PartitionMidprocessor.java#L83-L92)
   then adds the constraint edge `n1 → n0` (partition 0 to partition 1). Together with
   `n0 → n1`, this is a cycle.
4. The layerers assume an acyclic graph and do not check it:
   [`LongestPathLayerer.visit`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/LongestPathLayerer.java#L99-L119)
   and
   [`LongestPathSourceLayerer.visit`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/LongestPathSourceLayerer.java#L102-L115)
   recurse without an "in progress" mark,
   [`CoffmanGrahamLayerer.dfs`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L279-L295)
   marks a node only after its successors,
   [`StretchWidthLayerer`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/StretchWidthLayerer.java#L170-L183)
   and
   [`MinWidthLayerer`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/MinWidthLayerer.java#L366-L418)
   start a new layer whenever no node can be selected, and
   [`InteractiveLayerer`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/InteractiveLayerer.java#L126-L136)
   shifts the nodes of the cycle to new layers forever. Only the BF and DF model order layerers
   check their result
   ([`BreadthFirstModelOrderLayerer.checkEdgesPointToLaterLayers`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/BreadthFirstModelOrderLayerer.java#L150-L164)).

## Possible fix

Two parts; the first fixes these graphs, the second turns any remaining cycle into a clear error:

1. When partitioning is active, `ModelOrderCycleBreaker` and `InteractiveCycleBreaker` should
   not reverse an edge from a lower to a higher partition. For example, in
   `ModelOrderCycleBreaker.process`:

   ```java
   boolean followsPartitions = layeredGraph.getProperty(LayeredOptions.PARTITIONING_ACTIVATE)
           && source.hasProperty(LayeredOptions.PARTITIONING_PARTITION)
           && target.hasProperty(LayeredOptions.PARTITIONING_PARTITION)
           && source.getProperty(LayeredOptions.PARTITIONING_PARTITION)
               < target.getProperty(LayeredOptions.PARTITIONING_PARTITION);
   if (modelOrderTarget < modelOrderSource && !followsPartitions) {
       revEdges.add(edge);
   }
   ```

   We compiled `ModelOrderCycleBreaker` with this change and put it before the ELK 0.12.2 jars:
   the graph above is then laid out with `n1` left of `n0` for each strategy of the first seven
   rows of the table. We did not test the change on other graphs.
2. As `PartitionPreprocessor`'s comment says, nodes without a partition can still leave a cycle.
   The layerers that need an acyclic graph could detect a cycle (for example, mark a node as "in
   progress" in `visit`/`dfs`, and stop `STRETCH_WIDTH`/`MIN_WIDTH`/`INTERACTIVE` when a round
   places no node) and throw `UnsupportedGraphException`, as the BF/DF model order layerers do.

## Notes

- Control: the same graph with `GREEDY` cycle breaking (`layerer-cycle-stack-overflow_greedy`) is
  laid out correctly by Java and elkjs.
- Related: #993 (closed; an infinite loop with partitions and nodes without a partition, fixed in
  `PartitionPreprocessor`), #872 (open; `StackOverflowError` in `LongestPathLayerer` with
  partitioning, reported as a deep recursion — the graph attached there is laid out by 0.12.2),
  #755 (open; deep recursion in general). This report is about a cycle, not about depth: two
  nodes are enough.
- elk-rs (Rust port) throws `UnsupportedGraphException` for `LONGEST_PATH`, `LONGEST_PATH_SOURCE`,
  `COFFMAN_GRAHAM`, `STRETCH_WIDTH`, `MIN_WIDTH` and `INTERACTIVE` (the check of the last two
  is the second suggestion above), and it ignores the partitions with `NETWORK_SIMPLEX`, like
  ELK.
