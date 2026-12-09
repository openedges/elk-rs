<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: graph-wrapping-look-back-overflow, graph-wrapping-look-back-overflow_greedy, graph-wrapping-look-back-overflow_single_edge, graph-wrapping-look-back-overflow_single_edge_greedy, graph-wrapping-look-back-overflow_off
priority: low
-->
# Layered: `wrapping.validify.strategy: LOOK_BACK` drops a cut at the first valid index (`int` overflow at the −∞ sentinel)

**Version:** ELK 0.12.2 (elkjs 0.12.2 behaves differently) · **Area:** layered, graph wrapping, `SingleEdgeGraphWrapper.validifyIndexesLookingBack`

## Summary

`validifyIndexesLookingBack` moves each desired cut to the nearest valid cut. It puts
`Integer.MIN_VALUE` in front of the valid cuts as −∞. When the nearest lower entry is this
sentinel, `current - Integer.MIN_VALUE` overflows to a negative number. The sentinel then looks
nearer than the real valid cut above it, and the method returns the cut `-2147483648`. That cut
matches no layer, so the graph is not wrapped at all. This happens for every desired cut that is
at or before the first valid cut, with `SINGLE_EDGE` and with `MULTI_EDGE` wrapping.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "layered",
    "elk.direction": "DOWN",
    "elk.layered.wrapping.strategy": "MULTI_EDGE",
    "elk.layered.wrapping.validify.strategy": "LOOK_BACK"
  },
  "children": [
    { "id": "n6", "width": 33, "height": 77 },
    { "id": "n7", "width": 37, "height": 40 }
  ],
  "edges": [{ "id": "e2", "sources": ["n6"], "targets": ["n7"] }]
}
```

Compare with the same graph and `"elk.layered.wrapping.validify.strategy": "GREEDY"` (case
`graph-wrapping-look-back-overflow_greedy`) and with no wrapping options (case
`graph-wrapping-look-back-overflow_off`). Cases `graph-wrapping-look-back-overflow_single_edge`
and `graph-wrapping-look-back-overflow_single_edge_greedy` use `SINGLE_EDGE`.

## Actual result

ELK Java:

| Graph | `n6` | `n7` | Graph size | Wrapped |
|---|---|---|---|---|
| `MULTI_EDGE` + `LOOK_BACK` | (14, 12) | (12, 109) | 61 × 161 | no (same layout as wrapping off) |
| `MULTI_EDGE` + `GREEDY` | (12, 42) | (86, 42) | 135 × 161 | yes |
| `SINGLE_EDGE` + `LOOK_BACK` | (14, 12) | (12, 109) | 61 × 161 | no (same layout as wrapping off) |
| `SINGLE_EDGE` + `GREEDY` | (12, 22) | (86, 59) | 135 × 121 | yes |
| no wrapping | (14, 12) | (12, 109) | 61 × 161 | no |

With a debug print in a scratch copy of `BreakingPointInserter`, the cut index heuristic asks
for the cut `[1]` in both runs (the graph has two layers, so index 1 is the only valid cut).
`GREEDY` keeps `[1]`, `LOOK_BACK` returns `[-2147483648]`.

elkjs 0.12.2 wraps the `LOOK_BACK` graphs: its output is the same as for `GREEDY`, because the
GWT translation of `int` subtraction does not overflow. elk-rs 0.12.7 gives the same result as
ELK Java.

## Expected result

`LOOK_BACK` keeps the valid cut 1 and the graph is wrapped, as with `GREEDY`.

## Cause

[`validifyIndexesLookingBack(GraphStats, List)`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L150-L168)
builds the list `[Integer.MIN_VALUE, <valid cuts>, Integer.MAX_VALUE]`. The private overload then
compares the distances to the two neighbouring entries
([L197-L200](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L197-L200)):

```java
int distLower = current - validCuts.get(iIdx);
int distHigher = validCuts.get(iIdx + 1) - current;
if (distLower > distHigher) {
    select++;
}
```

For `current = 1` and the valid cuts `[MIN_VALUE, 1, MAX_VALUE]`, `iIdx` is 0, so `distLower` is
`1 - (-2147483648)`, which overflows to `-2147483647`. `distHigher` is 0, `select` stays 0, and
the method adds `validCuts.get(0)`, the sentinel. Calling the private method by reflection with
these lists returns `[-2147483648]`; with the desired cuts `[2]` and the valid cuts
`[MIN_VALUE, 1, 3, MAX_VALUE]` it returns `[1]` (the sentinel is not involved there). The same
overflow also happens in `offset += validCuts.get(iIdx + select) - current` on the next line.

The cut `-2147483648` never equals a layer index in
[`performCuts`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L239)
(`SINGLE_EDGE`) or in
[`applyCuts`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/BreakingPointInserter.java#L157)
(`MULTI_EDGE`), so no cut is made. Both paths call the method:
[`SingleEdgeGraphWrapper` L105-L106](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/SingleEdgeGraphWrapper.java#L105-L106)
and
[`BreakingPointInserter` L101-L102](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.layered/src/org/eclipse/elk/alg/layered/intermediate/wrapping/BreakingPointInserter.java#L101-L102).
The `assert` lines in the method do not catch this, because `current` is between the two entries.

In elkjs the same function
([`lib/elk-worker.js` L48093-L48110](https://github.com/kieler/elkjs/blob/0.12.2/lib/elk-worker.js#L48093-L48110))
computes `distLower = 2147483649`, selects the valid cut 1 and wraps the graph.

## Possible fix

Compute the distances as `long`:

```java
long distLower = (long) current - validCuts.get(iIdx);
long distHigher = (long) validCuts.get(iIdx + 1) - current;
```

With this change in a scratch copy of `SingleEdgeGraphWrapper`, ELK Java wraps both `LOOK_BACK`
graphs and gives the same layout as for `GREEDY`. Another way is to treat the two sentinels
explicitly (never select index 0 or the last index while a real valid cut is next to it).

## Notes

- Searched eclipse-elk/elk issues for `LOOK_BACK`, `look back`, `validify`, `wrapping overflow` and
  `MIN_VALUE`. Related area but not the same: #1222 (closed, `wrapping.validify.forbiddenIndices`
  forbids every cut).
- The difference between ELK Java and elkjs is also listed in a separate elkjs draft about GWT
  differences; with this fix both give the wrapped layout.
