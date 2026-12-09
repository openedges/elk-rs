# Java ELK Parity Patches

Patches in this directory are applied to the **isolation worktree/copy** of
`external/elk` during Java model-parity export runs. They are never applied to
the original `external/elk` submodule.

## Why patches?

The reference needs both deterministic iteration and two correctness corrections.
The latter prevent nonfinite intermediate geometry on valid zero-size input.
Results produced with these patches are **corrected-reference parity**, not
identity with unmodified upstream Java. Keep original-Java comparisons separately.
See [the full validation report](../../../tests/phase_trace_audit.md) for measured
causes, boundary contracts, and all 1,998 input outcomes.

## How patches are applied

`scripts/java_model_parity_trace.sh` and `scripts/java_model_phase_step_trace.sh`
apply all `*.patch` files from this directory (in lexicographic order) to the
isolation worktree immediately after creation and before the Java build.

- **Ephemeral isolation** (default): The isolation worktree is deleted during
  cleanup, so patches are automatically reverted.
- **Persistent isolation** (`JAVA_PARITY_ISOLATION_DIR` / `JAVA_TRACE_ISOLATION_DIR`):
  Patches are applied once and preserved across runs. The build cache key includes
  a checksum of all patch files, so if patches change the cached isolation is
  automatically invalidated and recreated.

The strict `run_full_trace_parity.py` workflow instead patches copied source
files and compiles an overlay ahead of the pinned Java classpath. It always
records all three patch hashes and uses the corrected reference.

For the older export scripts, set `JAVA_PARITY_APPLY_PATCHES=false` (or `JAVA_TRACE_APPLY_PATCHES=false` for
the phase trace script) to skip patch application.

## Patch inventory

| Patch | Issue |
|-------|-------|
| `0001-deterministic-opposing-self-loop-routing.patch` | `SelfHyperLoop.computePortsPerSide()` uses `ArrayListMultimap` (HashMap-backed) whose `keySet()` iteration order varies across JVM runs. Opposing self-loop tie-breaks depend on this order, causing ~80 models to flip. Fix: use `MultimapBuilder.enumKeys()` for deterministic enum-ordinal iteration. Since ELK 0.12.1 (eclipse-elk/elk#1188, `2228710c`) `RoutingDirector` sorts the two sides, and the remaining readers of the map do not depend on its order: on 0.12.2 the patch changes no result (checked 2026-12-09, `UPSTREAM_ISSUES.md`). It stays in the set so that older baselines can be reproduced. |
| `0002-finite-zero-size-resize.patch` | Both resize helpers divide by a zero old dimension. Preserve tangent coordinates with ratio 1 on a collapsed axis; preserve label coordinates when relative-region inference is undefined. |
| `0003-zero-extent-scanline.patch` | Zero-height end-before-start leaves a stale active interval, introducing cyclic constraints and nonfinite compaction. Process each degenerate start/end together. |

## Adding a new patch

1. Create a standard `git diff` or `git format-patch` output.
2. Name it with a sequential prefix: `0004-short-description.patch`.
3. Test: run `scripts/java_model_parity_trace.sh` and verify the patch
   applies cleanly and the build succeeds.
4. Add a row to the inventory table above.

## Troubleshooting: patches apply but have no effect

**Symptom**: The export script reports `VERIFIED patch content in ...` but
the Java test output still shows unpatched behavior.

**Root cause**: Stale ELK SNAPSHOT JARs in the local Maven cache
(`~/.m2/repository/org/eclipse/elk/*/X.Y.Z-SNAPSHOT/`). Tycho/OSGi resolves
bundles by highest version number, so a leftover higher-versioned SNAPSHOT
(e.g. `0.12.0-SNAPSHOT`) silently overrides the freshly built patched JARs
at test runtime.

**Prevention**: The export script automatically purges all ELK SNAPSHOT
directories from the Maven cache before building. If you use a custom
`JAVA_PARITY_MVN_LOCAL_REPO`, the purge targets that directory instead.

**Manual fix** (if the guard is bypassed or insufficient):

```sh
find ~/.m2/repository/org/eclipse/elk -name '*-SNAPSHOT' -type d -exec rm -rf {} +
```

Then re-run the full parity export (without `MODEL_PARITY_SKIP_JAVA_EXPORT`).
