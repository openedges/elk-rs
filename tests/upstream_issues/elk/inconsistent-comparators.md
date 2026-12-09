<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: inconsistent-comparators_port_order, inconsistent-comparators_port_order_legacy_sort, inconsistent-comparators_coffman_graham
priority: low
-->

# Layered: comparators that break the Comparator contract make the result depend on the sort algorithm

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered, model order (`considerModelOrder`), Coffman-Graham layering, compaction

## Summary

Some comparators in layered answer "less" (or "greater") for both orders of two elements they cannot tell
apart. Such a comparator does not define an order, so the result depends on which pairs the sort or the
priority queue compares and in which order. ELK Java and elkjs use different implementations of
`Collections.sort` and `PriorityQueue`, so they lay out the same graph differently:

1. `ModelOrderPortComparator` (`considerModelOrder.strategy`): ports with equal keys.
2. `CoffmanGrahamLayerer.compareNodesInTopo`: nodes with equal lists of predecessors.
3. `VerticalSegment.compareTo` (post compaction): uses a fuzzy comparison, which is not transitive.

For 1 and 2 the graphs below show the difference. For 3 I found no graph.

## Steps to reproduce

Paste the graph into the JSON editor of elk-live or pass it to `new ELK().layout(graph)`. In Java, import it with `ElkGraphJson.forGraph(json).toElk()` and lay it out with `RecursiveGraphLayoutEngine`.

Port order (case `inconsistent-comparators_port_order`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.considerModelOrder.strategy": "PREFER_NODES"
  },
  "children": [
    {
      "id": "n0",
      "width": 59,
      "height": 22
    },
    {
      "id": "n1",
      "width": 33,
      "height": 43
    }
  ],
  "edges": [
    {
      "id": "e2",
      "sources": [
        "n0"
      ],
      "targets": [
        "n1"
      ]
    },
    {
      "id": "e3",
      "sources": [
        "n0"
      ],
      "targets": [
        "n1"
      ]
    }
  ]
}
```

Coffman-Graham (case `inconsistent-comparators_coffman_graham`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.layering.strategy": "COFFMAN_GRAHAM",
    "elk.layered.layering.coffmanGraham.layerBound": 1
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
    },
    {
      "id": "c",
      "width": 30,
      "height": 30
    },
    {
      "id": "d",
      "width": 30,
      "height": 30
    },
    {
      "id": "e",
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
        "b"
      ]
    },
    {
      "id": "e2",
      "sources": [
        "a"
      ],
      "targets": [
        "c"
      ]
    },
    {
      "id": "e3",
      "sources": [
        "a"
      ],
      "targets": [
        "d"
      ]
    },
    {
      "id": "e4",
      "sources": [
        "a"
      ],
      "targets": [
        "e"
      ]
    }
  ]
}
```

## Actual result

Port order: ELK Java 0.12.2 draws `e3` straight (from (71, 26.33) to (91, 26.33)) and bends `e2` (from
(71, 33.67) to (91, 40.67)). elkjs 0.12.2 draws `e2` straight and bends `e3`. ELK Java with
`-Djava.util.Arrays.useLegacyMergeSort=true` (case `inconsistent-comparators_port_order_legacy_sort`) gives the
elkjs result, so only the sort algorithm decides.

Coffman-Graham with `layerBound: 1` (one node per layer): the layers from left to right are

| Engine | Order |
|---|---|
| ELK Java 0.12.2 | a, b, d, c, e |
| elkjs 0.12.2 | a, e, d, b, c |
| ELK Java with the fix below (local patch) | a, b, c, d, e |

## Expected result

The comparators define an order (antisymmetric and transitive), with a tie-breaker where the keys are equal,
so that ELK Java and elkjs give the same layout. For Coffman-Graham the code's own comment says the node id is
the last resort, which gives a, b, c, d, e here.

## Cause

1. `ModelOrderPortComparator.compare` ends most branches with `if (p1X > p2X) { return reverseOrder; } else
   { return -reverseOrder; }`, so equal keys give the same answer for both argument orders. In the first graph
   both ports of `n0` lead to `n1`, the strategy is `PREFER_NODES`, and the branch at [`ModelOrderPortComparator.java` L241-L255](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L241-L255) compares
   the model order of the same target node: `compare(p1, p2)` and `compare(p2, p1)` are both -1 (checked with
   a fresh comparator for each call). The same pattern is at [`ModelOrderPortComparator.java` L285-L293](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L285-L293), [`ModelOrderPortComparator.java` L306-L312](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L306-L312),
   [`ModelOrderPortComparator.java` L340-L350](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L340-L350). Since #918 the comparator remembers its answers ([`ModelOrderPortComparator.java` L111-L130](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L111-L130),
   [`ModelOrderPortComparator.java` L376-L401](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L376-L401)), so one sort gets consistent answers and TimSort no longer throws, but the first
   comparison of a tied pair still decides, and TimSort and GWT's merge sort make different first comparisons.
   `SortByInputModelProcessor` sorts the ports with `Collections.sort` ([`SortByInputModelProcessor.java` L83-L87](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/SortByInputModelProcessor.java#L83-L87)).
   The cache check at [`ModelOrderPortComparator.java` L126-L130](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L126-L130) repeats the condition of [`ModelOrderPortComparator.java` L116-L120](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderPortComparator.java#L116-L120) (`biggerThan.get(p2)`) and
   can never be true; `smallerThan` was probably meant. `ModelOrderNodeComparator` has the same lines
   ([`ModelOrderNodeComparator.java` L133-L137](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/preserveorder/ModelOrderNodeComparator.java#L133-L137)).
2. `compareNodesInTopo` walks both lists backwards with `previous()` and then tests `hasNext()` instead of
   `hasPrevious()` ([`CoffmanGrahamLayerer.java` L233-L265](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L233-L265), lines 249 and 259). After at least one step back `hasNext()` is true, so
   two nodes with equal, non-empty lists are each "greater" than the other. In the graph, `b`, `c`, `d` and `e`
   all have the list [0] (the number of `a`). The sources are kept in a `PriorityQueue` ([`CoffmanGrahamLayerer.java` L110](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p2layers/CoffmanGrahamLayerer.java#L110)), and
   the order in which they leave the queue depends on the heap. Line 244 also compares two `Integer` values
   with `!=`, which compares references; for topological numbers above 127 equal values count as different
   and `Integer.compare` returns 0.
3. `VerticalSegment.compareTo` compares x with Guava's `DoubleMath.fuzzyCompare` and a tolerance of 0.0001
   ([`VerticalSegment.java` L168-L175](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/compaction/VerticalSegment.java#L168-L175)). With that tolerance 0 equals 0.00006 and 0.00006 equals 0.00012, but 0 is less than
   0.00012, so the order is not transitive. `LGraphToCGraphTransformer` sorts the segments with
   `Collections.sort` ([`LGraphToCGraphTransformer.java` L370](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/compaction/LGraphToCGraphTransformer.java#L370)).

## Possible fix

1. Return 0 for equal keys, or compare a further key that differs for every pair (for example the edge
   model order or the current index of the port), instead of the `else` branches.
2. Use `hasPrevious()` at lines 249 and 259 and `!iu.equals(iv)` at line 244. With this change (a local
   patch) the Coffman-Graham graph gives a, b, c, d, e in ELK Java.
3. Compare x exactly in `compareTo` and keep the fuzzy comparison for the merge of the sorted segments.

## Notes

- I could not make TimSort throw "Comparison method violates its general contract!" (#918) again: 1,200
  random graphs with `considerModelOrder.strategy` and up to 100 ports on one node either laid out or failed
  elsewhere.
- `MedianHeuristic.weightComparator` returns 1 for two nodes without a weight in both orders
  ([`MedianHeuristic.java` L186-L208](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/MedianHeuristic.java#L186-L208)); see the draft `median-heuristic-include-children`.
- The elkjs side (GWT's sort and `PriorityQueue`) is described in the elkjs draft `gwt-behaviour-differences`.
- elk-rs 0.12.7 reproduces the ELK Java results (it ports TimSort and `java.util.PriorityQueue`).
