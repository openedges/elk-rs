<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: out-of-range-options_disco_negative_aspect_ratio, out-of-range-options_force_negative_iterations, out-of-range-options_force_one_iteration
priority: low
-->
# `RecursiveGraphLayoutEngine` (and so elkjs) does not validate option bounds; out-of-range values crash or hang the algorithms

**Version:** ELK 0.12.2 (also elkjs 0.12.2) · **Area:** core, `RecursiveGraphLayoutEngine`,
`LayoutOptionValidator`

## Summary

#15 introduced option bounds and the global option `elk.validateOptions` (default `true`). It
said: "The default behavior should be to validate configured layout option values against their
upper and lower bounds (and possibly also validate the graph structure) before any layout engine
is executed." Only the Eclipse `DiagramLayoutEngine` runs the `LayoutOptionValidator`.
`RecursiveGraphLayoutEngine`, which applications outside Eclipse and elkjs call, does not, and
`elk.validateOptions` has no effect there. A value outside the declared bounds then reaches the
algorithm, which may crash with an unrelated exception or never finish.

## Steps to reproduce

Paste into the JSON editor of elk-live or pass to `new ELK().layout(graph)` of elkjs; for Java,
import with `ElkGraphJson.forGraph(json).toElk()` and run `RecursiveGraphLayoutEngine`.

`elk.aspectRatio` has `lowerBound = ExclusiveBounds.greaterThan(0)`:

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "disco", "elk.aspectRatio": -1 },
  "children": [{ "id": "a", "width": 30, "height": 30 }]
}
```

`elk.force.iterations` has `lowerBound = 1`:

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "force", "elk.force.iterations": -4 },
  "children": [
    { "id": "a", "width": 20, "height": 20 },
    { "id": "b", "width": 20, "height": 20 }
  ],
  "edges": [{ "id": "e", "sources": ["a"], "targets": ["b"] }]
}
```

## Actual result

- disco, ELK Java: `java.lang.NegativeArraySizeException: -9` at
  `org.eclipse.elk.alg.common.polyomino.structures.TwoBitGrid.reinitialize(TwoBitGrid.java:117)`,
  called from `DisCoPolyominoCompactor.createPolyominoes`. elkjs: `Invalid array length`.
- force, ELK Java and elkjs: no result after 30 s.

`LayoutOptionValidator`, applied to the same imported graphs (after `LayoutAlgorithmResolver`),
reports both values:

```
ERROR: The assigned value -1.0 of the option 'Aspect Ratio' is less than the lower bound 0.0 (exclusive). (Root Node root)
ERROR: The assigned value -4 of the option 'Iterations' is less than the lower bound 1. (Root Node root)
```

## Expected result

An error that names the option and its bounds (the validator's message), as the Eclipse
integration produces, instead of a `NegativeArraySizeException` or a layout that never ends.

## Cause

- [`RecursiveGraphLayoutEngine.layout`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/RecursiveGraphLayoutEngine.java#L96-L113)
  applies only `DeprecatedLayoutOptionReplacer` and `LayoutAlgorithmResolver`; its class comment
  ([L60-L61](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/RecursiveGraphLayoutEngine.java#L60-L61))
  leaves validation to the caller. Only
  [`DiagramLayoutEngine`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core.service/src/org/eclipse/elk/core/service/DiagramLayoutEngine.java#L617-L619)
  adds the `LayoutOptionValidator` when `validateOptions` is set
  ([`Core.melk` L1117-L1125](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.core/src/org/eclipse/elk/core/Core.melk#L1117-L1125),
  default `true`).
- elkjs calls `new RecursiveGraphLayoutEngine().layout(elkGraph, pm)` without a validator
  ([`ElkJs.java` L198](https://github.com/kieler/elkjs/blob/0.12.2/src/java/org/eclipse/elk/js/ElkJs.java#L198)).
- disco: [`DisCoPolyominoCompactor`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.disco/src/org/eclipse/elk/alg/disco/DisCoPolyominoCompactor.java#L116-L121)
  divides the grid cell height by the negative aspect ratio, so the grid gets a negative size.
- force: [`FruchtermanReingoldModel`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/FruchtermanReingoldModel.java#L48)
  sets `threshold = temperature / iterations` (negative), subtracts it from the temperature after
  each iteration
  ([L95](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/FruchtermanReingoldModel.java#L95)),
  and iterates while `temperature > 0`
  ([L65](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.force/src/org/eclipse/elk/alg/force/model/FruchtermanReingoldModel.java#L65)),
  so the temperature rises forever.

## Possible fix

Either of:

1. Let `RecursiveGraphLayoutEngine` run `LayoutOptionValidator` after the algorithm resolution
   when `elk.validateOptions` is true on the root, and throw an exception with the validator's
   messages if there is an error. Because the default is `true`, graphs that are laid out today
   with out-of-range values (for example `elk.force.iterations: 0`) would then fail; defaulting to
   no validation outside the Eclipse integration would avoid that.
2. Make the algorithms clamp values to their declared bounds.

Out-of-range values also make other loops endless, for example a negative `elk.spacing.nodeNode`
in the radial compactors (see the comment on #254).

## Notes

- Control: `out-of-range-options_force_one_iteration` (`elk.force.iterations: 1`) is laid out by
  Java and elkjs.
- Related: #15 (closed, introduced the bounds and the validation), #565 (open, order of the
  visitors in `ElkUtil.applyVisitors`).
- elk-rs (Rust port) does not validate either, like ELK; it throws `UnsupportedGraphException` /
  `UnsupportedConfigurationException` for these two graphs where Java fails or does not finish.
