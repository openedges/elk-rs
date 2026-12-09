<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: second-try-property-id
priority: low
-->
# Layered: `SECOND_TRY_WITH_INITIAL_ORDER` has the id of `FIRST_TRY_WITH_INITIAL_ORDER`, so the second crossing minimization run does not start from the initial order

**Version:** ELK 0.12.2 (also elkjs 0.12.2; the code is the same on master `7bdd5a3`) · **Area:** layered, crossing minimization with `considerModelOrder` (`LayerSweepCrossingMinimizer`, `InternalProperties`)

## Summary

When `elk.layered.considerModelOrder.strategy` is not `NONE`, `LayerSweepCrossingMinimizer` is
meant to start the first run from the initial node order with a forward sweep and the second run
from the initial order with a backward sweep (the comments of the two flags say so). Both flags
are declared with the same property id `"firstTryWithInitialOrder"`. `Property` uses only the id
for `equals` and `hashCode`, so they are one entry in the property map. After the first run the
code clears the shared value, and the second run starts from randomized barycenters like all
later runs.

## Steps to reproduce

The defect is in the source; the layout below shows the effect. Paste into the JSON editor of
elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java, import with
`ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.layered.considerModelOrder.strategy": "NODES_AND_EDGES"
  },
  "children": [
    { "id": "n0", "width": 20, "height": 20 },
    { "id": "n1", "width": 20, "height": 20 },
    { "id": "n2", "width": 20, "height": 20 },
    { "id": "n3", "width": 20, "height": 20 },
    { "id": "n4", "width": 20, "height": 20 }
  ],
  "edges": [
    { "id": "e0", "sources": ["n2"], "targets": ["n3"] },
    { "id": "e1", "sources": ["n0"], "targets": ["n2"] },
    { "id": "e2", "sources": ["n1"], "targets": ["n2"] },
    { "id": "e3", "sources": ["n1"], "targets": ["n4"] },
    { "id": "e4", "sources": ["n1"], "targets": ["n3"] },
    { "id": "e5", "sources": ["n0"], "targets": ["n3"] }
  ]
}
```

## Actual result

ELK Java and elkjs: `n1` at (12, 17) above `n0` at (12, 59.67), `n4` at (62, 12) above `n2` at
(62, 53), `n3` at (102, 53); graph 134 × 96. The node pairs are in the reverse of the model
order.

With the second flag given its own id (`"secondTryWithInitialOrder"`, see below), Java gives
`n0` at (12, 16.33) above `n1` at (12, 78), `n2` at (62, 23) above `n4` at (62, 63), `n3` at
(102, 23); graph 134 × 110. Both layouts have no edge crossings.

## Expected result

The second run starts from the initial order with a backward sweep, as documented. We cannot
say which layout is better in general; the point is that the second run does not do what the
code intends.

## Cause

[`InternalProperties.java#L443-L452`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/options/InternalProperties.java#L443-L452):

```java
public static final IProperty<Boolean> FIRST_TRY_WITH_INITIAL_ORDER =
        new Property<>("firstTryWithInitialOrder", false);
...
public static final IProperty<Boolean> SECOND_TRY_WITH_INITIAL_ORDER =
        new Property<>("firstTryWithInitialOrder", false);   // same id
```

[`Property.equals` and `hashCode`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.graph/src/org/eclipse/elk/graph/properties/Property.java#L102-L113)
use only the id, so both constants read and write the same value.

[`LayerSweepCrossingMinimizer.minimizeCrossingsWithCounter`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L254-L260),
after the first sweep of the first run (the shared value is `true`):

```java
if (getProperty(SECOND_TRY_WITH_INITIAL_ORDER)) {        // reads true (the first flag)
    setProperty(SECOND_TRY_WITH_INITIAL_ORDER, false);   // clears the first flag
}
if (getProperty(FIRST_TRY_WITH_INITIAL_ORDER)) {         // now false
    setProperty(FIRST_TRY_WITH_INITIAL_ORDER, false);
    setProperty(SECOND_TRY_WITH_INITIAL_ORDER, true);    // never reached
}
```

In the second run both flags are `false`, so
[L246-L249](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L246-L249)
calls `setFirstLayerOrder`, which randomizes the barycenters of the first layer, and the sweep
direction is random. `minimizeCrossingsNodePortOrderWithCounter` has the same code
([L292-L306](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L292-L306)),
and `sweepReducingCrossings`
([L461-L462](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/p3order/LayerSweepCrossingMinimizer.java#L461-L462))
reads both flags too.

## Possible fix

Give the second flag its own id:

```java
public static final IProperty<Boolean> SECOND_TRY_WITH_INITIAL_ORDER =
        new Property<>("secondTryWithInitialOrder", false);
```

We built ELK 0.12.2 with this change and laid out 200 random graphs of 5 to 9 nodes with
`considerModelOrder.strategy` `NODES_AND_EDGES`, `PREFER_EDGES` or `PREFER_NODES`: 39 of them got
a different layout; the example above is one of them. We did not run the ELK tests with the
change.

## Notes

- elk-rs (Rust port) keeps the Java behaviour (one shared flag) and gives the same layout as Java
  and elkjs.
- We did not find an existing issue for this (searched for "firstTryWithInitialOrder", "second
  try", "SECOND_TRY_WITH_INITIAL_ORDER").
