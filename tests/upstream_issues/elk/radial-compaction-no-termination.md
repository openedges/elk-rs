<!--
upstream: eclipse-elk/elk#254 (comment on an open issue)
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: radial-compaction-no-termination_issue254, radial-compaction-no-termination_issue254_radial, radial-compaction-no-termination_step0_radial, radial-compaction-no-termination_step0_wedge, radial-compaction-no-termination_negative_spacing_radial, radial-compaction-no-termination_negative_spacing_wedge, radial-compaction-no-termination_step1_radial
priority: medium
-->
# Comment on #254: the `WEDGE_COMPACTION` loop still does not end in 0.12.2; cause, and `compactionStepSize: 0` hangs both compactors

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** radial, `AnnulusWedgeCompaction`,
`RadialCompaction`

## Summary

The second graph of this issue still does not finish with ELK 0.12.2 and elkjs 0.12.2. Below are
the cause, and a second trigger that affects both compactors: `elk.radial.compactionStepSize: 0`,
which the option metadata allows.

## Steps to reproduce

1. The second graph of #254 in JSON (case `radial-compaction-no-termination_issue254`): nodes
   `n0`…`n10` with the sizes of the issue, `"elk.radial.compactor": "WEDGE_COMPACTION"`, default
   step size and spacing.
2. Two nodes and a step size of 0 (paste into the JSON editor of elk-live or pass to
   `new ELK().layout(graph)`; for Java, import with `ElkGraphJson.forGraph(json).toElk()` and run
   `RecursiveGraphLayoutEngine`):

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "radial",
    "elk.radial.compactor": "RADIAL_COMPACTION",
    "elk.radial.compactionStepSize": 0,
    "elk.spacing.nodeNode": 0
  },
  "children": [
    { "id": "r", "width": 30, "height": 30 },
    { "id": "a", "width": 30, "height": 30 }
  ],
  "edges": [{ "id": "e", "sources": ["r"], "targets": ["a"] }]
}
```

The same with `WEDGE_COMPACTION` (case `..._step0_wedge`) also hangs. With
`"elk.radial.compactionStepSize": 1` (case `..._step1_radial`) the graph is laid out.

## Actual result

ELK Java and elkjs: no result after 30 s, for the #254 graph and for both two-node graphs. The
same for a negative node spacing of −30 (cases `..._negative_spacing_radial` and
`..._negative_spacing_wedge`, two nodes, default step size); that value is below the lower bound
0 of `elk.spacing.nodeNode`, but nothing checks it (see the separate report about option bounds).

## Cause

Both compactors contract a ring in a loop that ends only when an overlap is found:
[`RadialCompaction.contract`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/RadialCompaction.java#L67-L71)
and
[`AnnulusWedgeCompaction.contractWedge`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/AnnulusWedgeCompaction.java#L102-L106)
(`while (!isOverlapping) { contractLayer(...); ... }`).

- **#254 graph.** `AnnulusWedgeCompaction.overlapping`
  ([L131-L164](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/AnnulusWedgeCompaction.java#L131-L164))
  checks the moving nodes only against the contours of the two neighbouring wedges, the other
  nodes of the same ring of the wedge, and their parents. `n10` (only child of `n5`) is not on the
  ray of `n5`: `EadesRadial` packs children from the start of the parent's wedge, which is wider
  than `n10`'s. So `n10` passes `n5` without touching it and reaches the root centre. There a step
  of 1 overshoots the centre, and `n10` alternates between two positions forever. With a copy of
  `AnnulusWedgeCompaction` that prints the moving nodes, the top-left corner of `n10` (27×20)
  starts at (703.5, 58.7) and is at (−14.20, −10.07), (−13.20, −9.97), (−14.20, −10.07) after
  10^6, 10^6+1 and 10^6+2 steps, while `n5` (167×61) stays at (228.8, 142.3).
  `RadialCompaction` also stops when a ring comes within the node spacing of the previous radius
  ([L123](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/intermediate/compaction/RadialCompaction.java#L123));
  the same graph with `RADIAL_COMPACTION` (case `..._issue254_radial`) is laid out.
- **Step size 0.** `contractLayer` multiplies the unit vector by the step size, so nothing moves;
  if the ring does not overlap at the start, the loop never ends in either compactor.
  `compactionStepSize` has `lowerBound = 0`
  ([`Radial.melk` L135-L144](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/Radial.melk#L135-L144)).
- **Negative spacing.** `overlap` adds the spacing to the width and height of both boxes; with a
  spacing of −30 the boxes of 30×30 nodes are empty and never overlap, and the radius check of
  `RadialCompaction` (`radius - spacing <= lastRadius`) is never true.

## Possible fix

- Raise the lower bound of `compactionStepSize` to 1 (or treat 0 as "no compaction").
- Give `AnnulusWedgeCompaction` an exit that does not depend on meeting another node, like the
  radius check of `RadialCompaction`: stop when a moving node would come closer to the root than
  the previous radius plus the spacing, or when it is within one step of the root centre.
- Optionally, stop both loops when a step no longer changes any position.

## Notes

- Control: `radial-compaction-no-termination_step1_radial` (step size 1) is laid out by Java and
  elkjs.
- Side note on the packing of children: in
  [`EadesRadial.positionNodes` L108](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L108),
  `Math.acos(currentRadius / currentRadius + radius)` computes `acos(1 + radius)` (or `acos(NaN)`
  for the root), which is `NaN` for a positive radius, so the branch that centres the children in
  the parent's wedge (L111-L113) is never taken. `Math.acos(currentRadius / (currentRadius + radius))`
  was probably meant; we did not check how a fix changes the layouts.
- elk-rs (Rust port) computes how many steps can still produce an overlap and stops after that
  for all cases above: with `UnsupportedConfigurationException` for a step size of 0 or less or
  a negative spacing, and with `UnsupportedGraphException` for the #254 graph.
