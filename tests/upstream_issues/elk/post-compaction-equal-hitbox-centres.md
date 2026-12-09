<!--
upstream: eclipse-elk/elk#542 (comment on an open issue)
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: post-compaction-equal-hitbox-centres, post-compaction-equal-hitbox-centres-constraint-locking, post-compaction-equal-hitbox-centres-two-ports, post-compaction-equal-hitbox-centres-off-centre, post-compaction-equal-hitbox-centres-no-compaction
priority: medium
-->
# Layered post-compaction: "Invalid hitboxes for scanline constraint calculation." when a self loop segment has the same centre x as its node

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** layered post-compaction
(`LGraphToCGraphTransformer`), `alg.common` `ScanlineConstraintCalculator`

This is a comment for #542. Part a) of #542 ("invalid hitboxes" with self loops) still happens in
0.12.2, and also with a node that has a size. This comment adds a one-node graph, the cause, and a
fix that was tested on the graphs below.

## Summary

With `elk.layered.compaction.postCompaction.strategy` set (here `LEFT` or
`LEFT_RIGHT_CONSTRAINT_LOCKING`), a node with an orthogonal self loop fails if a vertical segment
of the loop has the same centre x as the node. The scanline sorts its active hitboxes by centre x
in a `TreeSet`, which rejects the second element with an equal key.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered", "elk.layered.compaction.postCompaction.strategy": "LEFT" },
  "children": [{ "id": "c", "width": 30, "height": 30, "ports": [{ "id": "p", "width": 5, "height": 5 }] }],
  "edges": [{ "id": "loop", "sources": ["p"], "targets": ["p"] }]
}
```

The same happens with a loop between two ports, if one of them is centred on the node
(`post-compaction-equal-hitbox-centres-two-ports`). That graph has a `FIXED_POS` node, 30 wide,
with `NORTH` ports `p` at x 12.5 and `q` at x 2, and an edge `p → q`. If `p` is moved to x 8,
the graph is laid out (`post-compaction-equal-hitbox-centres-off-centre`).

## Actual result

ELK Java:

```
java.lang.IllegalStateException: Invalid hitboxes for scanline constraint calculation.
  at org.eclipse.elk.alg.common.compaction.oned.ScanlineConstraintCalculator$ConstraintsScanlineHandler.insert(ScanlineConstraintCalculator.java:177)
  at org.eclipse.elk.alg.common.compaction.oned.ScanlineConstraintCalculator$ConstraintsScanlineHandler.handle(ScanlineConstraintCalculator.java:167)
  at org.eclipse.elk.alg.common.compaction.Scanline.go(Scanline.java:88)
```

elkjs: `java.lang.IllegalStateException: Invalid hitboxes for scanline constraint calculation.`

## Expected result

A layout, as without post-compaction (case `post-compaction-equal-hitbox-centres-no-compaction`).

## Cause

`LGraphToCGraphTransformer` makes one `CNode` for the node and one for the vertical segments of
the self loop (here the two segments of `loop` are merged into one `CNode`). Checked with a
debugger for the graph above:

| `CNode` | hitbox |
|---|---|
| the node `c` | `x=0, y=-4.5, w=30, h=54` (centre x 15) |
| the vertical segment of `loop` | `x=15, y=-0.02, w=0, h=-4.49` (centre x 15) |

The two hitboxes overlap vertically, so they are active in the scanline at the same time.
[`ConstraintsScanlineHandler.intervals`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.common/src/org/eclipse/elk/alg/common/compaction/oned/ScanlineConstraintCalculator.java#L133-L146)
is a `TreeSet` ordered only by centre x. The Javadoc there already says that two vertically
overlapping hitboxes with the same x must not happen. `intervals.add` returns `false` for the
segment, and
[`insert`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.common/src/org/eclipse/elk/alg/common/compaction/oned/ScanlineConstraintCalculator.java#L173-L178)
throws.

## Possible fix

Break ties in the comparator, for example by the `CNode` id that `reset()` assigns
([L153-L160](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.common/src/org/eclipse/elk/alg/common/compaction/oned/ScanlineConstraintCalculator.java#L153-L160)):

```java
private TreeSet<CNode> intervals = Sets.newTreeSet((c1, c2) -> {
    int cmp = Double.compare(c1.hitbox.x + (c1.hitbox.width / 2), c2.hitbox.x + (c2.hitbox.width / 2));
    return cmp != 0 ? cmp : Integer.compare(c1.id, c2.id);
});
```

We compiled `ScanlineConstraintCalculator` (`alg.common`) with this change and put it before the
ELK 0.12.2 jars on the classpath. The three failing graphs were then laid out, and the two controls
gave the same output as before.

For the one-node graph, the result equals the layout without compaction, except that the node and
the loop are 0.02 lower (`y` 27.02 instead of 27.0). A tie-break changes which neighbour
`lower`/`higher` returns for equal centres. We did not check whether that gives the best
constraints in general.

## Notes

- Controls that all three engines lay out:
  - `post-compaction-equal-hitbox-centres-off-centre` (the loop segment not at the centre);
  - `post-compaction-equal-hitbox-centres-no-compaction` (no post-compaction).
- Related: #1243 (closed) reported the same kind of equal-centre problem for SPOrE.
- elk-rs (Rust port) stops with `UnsupportedConfigurationException` with the same message.
