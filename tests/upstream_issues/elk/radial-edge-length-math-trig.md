<!--
upstream: eclipse-elk/elk
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: radial-edge-length-math-trig, radial-edge-length-math-trig_no_intrinsic
priority: low
-->
# Radial: with `optimizationCriteria: EDGE_LENGTH` the layout depends on the last bits of `Math.cos`/`Math.sin`

**Version:** ELK 0.12.2 (elkjs 0.12.2 gives the other result) · **Area:** radial, `EadesRadial.translate`

## Summary

`EadesRadial.translate` tries the 360 rotations of the layout and keeps the first one with the
smallest edge length. Rotations that are mirror images of each other have the same edge length in
exact arithmetic, so the winner is decided by the last bits of `Math.cos` and `Math.sin`. Java
only requires these methods to be within one ulp of the exact result, so implementations may
differ, and HotSpot replaces them with intrinsics. On this machine, the same unmodified ELK gives a mirrored layout when the intrinsics
are switched off with a JVM flag, and elkjs gives the mirrored layout too.

## Steps to reproduce

```json
{
  "id": "root",
  "layoutOptions": {
    "elk.algorithm": "radial",
    "elk.radial.optimizationCriteria": "EDGE_LENGTH"
  },
  "children": [
    { "id": "n0", "width": 30, "height": 30 },
    { "id": "n1", "width": 60, "height": 30 }
  ],
  "edges": [{ "id": "e1", "sources": ["n0"], "targets": ["n1"] }]
}
```

Lay it out with ELK Java twice: once normally and once with
`java -XX:+UnlockDiagnosticVMOptions -XX:DisableIntrinsic=_dsin,_dcos ...` (case
`radial-edge-length-math-trig_no_intrinsic`).

## Actual result

Temurin 21.0.13+9 on macOS, Apple Silicon (AArch64):

| Run | `n0` | `n1` | Graph width |
|---|---|---|---|
| ELK Java, default JVM | (12, 41.406830507847495) | (57.29293755891091, 12) | 129.29293755891092 |
| ELK Java, `-XX:DisableIntrinsic=_dsin,_dcos` | (87.2929375589109, 12) | (12, 41.4068305078475) | 129.2929375589109 |
| ELK Java, `StrictMath` in `EadesRadial` (scratch copy) | same as the line above | | |
| elkjs 0.12.2 | same as the line above | | |
| elk-rs 0.12.7 | same as ELK Java, default JVM | | |

With a debug print in a scratch copy of `EadesRadial`, the edge lengths of the rotations 26°,
154°, 206° and 334° (mirror images of each other) are:

| Rotation | default JVM | without intrinsics |
|---|---|---|
| 26° | 17.014952003610187 | 17.014952003610187 |
| 154° | 17.014952003610183 | 17.014952003610183 |
| 206° | 17.014952003610183 | 17.014952003610183 |
| 334° | 17.014952003610183 | 17.014952003610166 |

The default JVM selects 154°, the JVM without intrinsics selects 334°.

I could only test on AArch64. I did not check whether ELK Java on x86_64 gives the first or the
second layout.

## Expected result

The same layout on every JVM and in elkjs.

## Cause

[`EadesRadial.translate`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L66-L83)
keeps the first strict minimum (`if (translatedValue < optimalValue)`,
[L76](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L76)),
and
[`positionNodes`](https://github.com/eclipse-elk/elk/blob/v0.12.2/plugins/org.eclipse.elk.alg.radial/src/org/eclipse/elk/alg/radial/p1position/EadesRadial.java#L101-L102)
computes the positions with `Math.cos` and `Math.sin`. The `Math` methods may return results
that differ by one ulp between platforms and JVM settings; `StrictMath` returns the fdlibm
results everywhere. elkjs uses the JavaScript `Math.cos`/`Math.sin`
([`lib/elk-worker.js` L65102-L65103](https://github.com/kieler/elkjs/blob/0.12.2/lib/elk-worker.js#L65102-L65103)).

## Possible fix

- Use `StrictMath.cos`/`StrictMath.sin` in `EadesRadial`. With this change in a scratch copy, ELK
  Java gives the second layout above (the same as without intrinsics and as elkjs).
- Or compare the rotations with a small tolerance, so that rotations with equal edge lengths do
  not depend on the last bits. As a test, `translatedValue < optimalValue - 1e-9 * Math.abs(translatedValue)`
  gives the same layout with and without intrinsics (n0 at (87.29293755891092, 41.406830507847474),
  n1 at (12, 12)). The value `1e-9` is only an example.

## Notes

- Searched eclipse-elk/elk issues for `radial cos`, `radial edge length`, `EadesRadial` and
  `StrictMath`: no results.
- The difference between ELK Java and elkjs is also listed in a separate elkjs draft about GWT
  differences.
