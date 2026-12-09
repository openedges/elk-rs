# Testing and Validation Guide

Single entry point for the elk-rs validation flow. Covers environment setup,
verification items, scenario-based procedures, release checklist, and known
issues.

The working tree targets `0.12.7` on pinned ELK Java `v0.12.2` / `elkjs 0.12.2`
(`releases/0.12.0` line; initially tagged `v0.12.0`). Subsequent Rust revisions
of the same base package version start at `v<version>+rs.1`. Current release
evidence and full model/trace status are maintained in
[`CHANGELOG.md`](CHANGELOG.md), [`tests/optimization_0_13_0.md`](tests/optimization_0_13_0.md),
and [`tests/upgrade_0_12_2.md`](tests/upgrade_0_12_2.md).

For detailed parity system documentation (architecture, environment variables,
directory structure, exception cases), see [`tests/PARITY.md`](tests/PARITY.md).

---

## 1. Environment Setup

### Required Tools

| Tool | Minimum Version | Purpose |
|------|-----------------|---------|
| Rust toolchain | 1.97.1 (`rust-toolchain.toml`; `mise.toml` for mise users; CI installs the same pin) | Build, test, clippy |
| Java JDK | 21 (`temurin-21.0.13+9.0.LTS` in `mise.toml`; `parity.yml` uses Temurin 21) | Java baseline export |
| Maven | 3.9.x | ELK build (path configurable via `JAVA_PARITY_MVN_BIN`); Tycho 4.0.12 in `external/elk` does not start under Maven 3.10 ("No implementation for MavenTargetLocationFactory was bound") |
| Python | 3.8+ | `compare_model_parity_layouts.py`, `compare_phase_traces.py`, etc. |
| ripgrep (`rg`) | any | file discovery in `scripts/check_algorithm_*_parity.sh`, `summarize_java_parity_status.sh` (not preinstalled on GitHub runners; `parity.yml` installs it) |
| Node.js | 24 (`mise.toml`) | JS tests, parity tests; npm 11.5.1+ for publishing |
| wasm-pack | latest | WASM build (`wasm32-unknown-unknown` target required) |
| @napi-rs/cli | 3.12.0 (`mise.toml`; `release.yml` installs the same pin) | Native addon build (`napi build` in `build.sh` and `release.yml`) |

The 0.12.x npm package requires Node.js 18+ and modern browsers with WebAssembly
reference types and 128-bit SIMD (Chrome 96+, Firefox 89+, Safari 16.4+).
Node.js 18.0.0, 18.15.0, 20.20.2, and 24.22.1 were verified with an isolated
CommonJS WASM package in direct, fake-worker, and worker_threads modes. Node.js
16 cannot load the standard WASM artifact without an experimental
reference-types flag; it is no longer a supported runtime. Development, Vitest,
and release builds continue to use pinned Node.js 24.
See the [Rust compiler explanation of default WebAssembly features](https://blog.rust-lang.org/2024/09/24/webassembly-targets-change-in-default-target-features/).

### Submodule Initialization

```sh
git submodule update --init --recursive
# Verify all 3 submodules: external/elk, external/elkjs, external/elk-models
ls external/elk external/elkjs external/elk-models
```

### Smoke Test

```sh
cargo build --workspace && cargo test --workspace
```

### First Java Baseline Run

```sh
sh scripts/java_model_parity_trace.sh external/elk-models tests/model_parity
# Includes Maven + Tycho build; first run takes ~10 minutes
```

### Java Determinism Patches

Java ELK has non-deterministic code paths (HashMap iteration order) that produce
different layout results across JVM invocations. Without patches, ~80 models flip
between runs, causing spurious parity drift.

**Root cause**: `SelfHyperLoop.computePortsPerSide()` uses `ArrayListMultimap`
(HashMap-backed) whose `keySet()` iteration order depends on identity hash codes.
When opposing self-loop routing hits a tie, the result varies per JVM run.

**Fix**: A patch in `scripts/java/patches/` replaces `ArrayListMultimap` with
`MultimapBuilder.enumKeys()` for deterministic enum-ordinal iteration. Rust uses
a matching clockwise sort order in `opposing_side_order_rank`.
ELK 0.12.1 fixed the same tie upstream (eclipse-elk/elk#1188): on ELK 0.12.2
the patch no longer changes a result, and it stays only to reproduce older
baselines.

Patches are applied automatically during Java baseline export:

- Applied to an **isolation worktree** (never modifies `external/elk` directly)
- Controlled by `JAVA_PARITY_APPLY_PATCHES=true` (default)
- Set `JAVA_PARITY_APPLY_PATCHES=false` to skip
- See `scripts/java/patches/README.md` for patch inventory and how to add new patches

---

## 2. Verification Items

### A. Code Quality (3 items)

| Item | Command | Pass Criteria |
|------|---------|---------------|
| Build | `cargo build --workspace` | Zero errors/warnings |
| Lint | `cargo clippy --workspace --all-targets` | Zero warnings |
| Unit tests | `cargo test --workspace` | Zero failures (`0.12.7`: 1,478 passed, 0 failed, 2 ignored) |

### B. Layout Equivalence (3 items)

| Item | Comparison | Current Status |
|------|------------|----------------|
| Model parity | Java vs Rust layout JSON | ELK `v0.12.2` reference: 1,989/1,989 comparable layouts match (0 drift, 9 skipped); [`tests/upgrade_0_12_2.md`](tests/upgrade_0_12_2.md) |
| Phase-step trace | Intermediate state across 50+ processors | 196,407/196,407 states match across all 1,998 inputs (1,997 `byte_certified` + 1 matching expected error); [`tests/phase_trace_audit.md`](tests/phase_trace_audit.md) |
| JS parity | 3-way: elk-rs JS vs elkjs vs Java | ELK `v0.12.2` NAPI, Web WASM, and Node CJS WASM: each 550/550 Java matches (547 PASS + 3 ELKJS_DRIFT, 0 failures) |

Both model parity and phase-step trace are mandatory. A reused Java export must
match the currently pinned upstream version; remove `MODEL_PARITY_SKIP_JAVA_EXPORT=true`
when upgrading ELK so that a fresh Java baseline is generated.

Commands and outputs:

```sh
# Model parity
MODEL_PARITY_SKIP_JAVA_EXPORT=true \
  sh scripts/run_model_parity_elk_vs_rust.sh external/elk-models tests/model_parity
# Output: tests/model_parity/report.md, tests/model_parity/diff_details.tsv

# Full phase and final-layout gate (Python 3.10+, complete input manifest).
# Set JAVA_TRACE_CLASSPATH to pinned ELK modules + test module + dependencies.
# Set PHASE_INPUT_MANIFEST to the complete input TSV; see the report above.
sh scripts/run_full_trace_parity.sh external/elk-models /tmp/elk-full-phase
# Output: report.json, verification.log, provenance.json; output must be fresh.

# Per-model trace comparison is a diagnostic, not full corpus accounting:
python3 scripts/compare_phase_traces.py <java_trace_dir> <rust_trace_dir> --batch

# JS parity (explicit fresh local backend; adjust native filename for your platform)
cd plugins/org.eclipse.elk.js
node test/parity/run.mjs --models ../../external/elk-models \
  --java-baseline ../../tests/model_parity_full/java --require-java \
  --backend ./dist/elk-layout.darwin-arm64.node
# Repeat with --backend ./dist/wasm/org_eclipse_elk_wasm.js for browser WASM.
# Output: test/parity/results/parity-report.json and parity-summary.json
```

### C. API/Metadata Equivalence (14 items)

| Item | Script | Output |
|------|--------|--------|
| Algorithm ID | `check_algorithm_id_parity.sh` | `tests/algorithm_id_parity.md` |
| Algorithm name | `check_algorithm_name_parity.sh` | `tests/algorithm_name_parity.md` |
| Algorithm description | `check_algorithm_description_parity.sh` | `tests/algorithm_description_parity.md` |
| Algorithm category | `check_algorithm_category_parity.sh` | `tests/algorithm_category_parity.md` |
| Algorithm metadata | `check_algorithm_metadata_parity.sh` | `tests/algorithm_metadata_parity.md` |
| Algorithm feature | `check_algorithm_feature_parity.sh` | `tests/algorithm_feature_parity.md` |
| Option support | `check_algorithm_option_support_parity.sh` | `tests/algorithm_option_support_parity.md` |
| Option default | `check_algorithm_option_default_parity.sh` | `tests/algorithm_option_default_parity.md` |
| Option default value | `check_algorithm_option_default_value_parity.sh` | `tests/algorithm_option_default_value_parity.md` |
| Core options | `check_core_options_parity.sh` | `tests/core_options_parity.md` |
| Core option dependency | `check_core_option_dependency_parity.sh` | `tests/core_option_dependency_parity.md` |
| Phase wiring | `check_layered_phase_wiring_parity.sh` | `tests/layered_phase_wiring_parity.md` |
| Test method count | `check_layered_issue_test_parity.sh` | `tests/layered_issue_test_parity.md` |
| Test module parity | `check_java_test_module_parity.sh` | `tests/java_test_module_parity.md` |

Strict mode must be enabled for releases (e.g., `ALGORITHM_ID_PARITY_STRICT=true`).

### D. Performance (3 items)

| Item | Command | Description |
|------|---------|-------------|
| Rust baseline regression | `PARITY_COMPARE_MODE=baseline sh scripts/check_parity_regression.sh 5 3` | Checks if current Rust is >5% slower than baseline |
| Runtime budget | `sh scripts/check_recursive_parity_runtime_budget.sh` | Recursive layout time budget |
| Java comparison | `sh scripts/check_java_parity.sh` | Performance comparison against Java |

See `scripts/README.md` for default arguments and environment knobs.

### E. Performance Benchmark — 6-Way Comparison

| Item | Command | Description |
|------|---------|-------------|
| Synthetic 6-way | `sh scripts/run_perf_benchmark.sh synthetic` | All 6 engines on 26 synthetic scenarios |
| Model 6-way | `sh scripts/run_perf_benchmark.sh models` | All 6 engines on model JSON inputs |
| JS benchmark | `cd plugins/org.eclipse.elk.js && npm run bench` | elkjs/NAPI/WASM only |
| Comparison report | `python3 scripts/compare_perf_results.py tests/perf/` | Markdown report generation |
| Report output | `tests/perf/report.md` | Per-engine and per-scenario comparison |

**6 Engines — 2 Groups:**

| Group | Engine | Timing Scope | Purpose |
|-------|--------|-------------|---------|
| **Native** | rust_native | graph construct + `layout()` | Pure layout engine performance ceiling |
| **Native** | java | graph construct + `engine.layout()` | Direct comparison against Java ELK |
| **API** | rust_api | JSON parse + import + `layout()` + export + JSON serialize | Rust JSON API baseline |
| **API** | napi | Same code as rust_api + NAPI binding overhead | Node.js native addon path |
| **API** | wasm | Same code as rust_api + WASM binding overhead | Browser/WASM path |
| **API** | elkjs | `JSON.parse` + GWT layout + `JSON.stringify` | Comparison against existing elkjs |

- **Native group** (rust_native, java): Each iteration constructs a fresh in-memory graph and runs layout. No JSON involved.
- **API group** (rust_api, napi, wasm, elkjs): JSON string is pre-generated outside the loop; each iteration runs parse → layout → serialize end-to-end.
- The gap between rust_native and rust_api = JSON serialization/deserialization overhead.
- Only direct comparisons within the same group are meaningful.

**Fairness guarantees:**
- All 4 languages (Rust native, Rust API, Java, JS) use the same LCG, same rejection sampling algorithm, and same parameters to generate identical graphs.
- All 26 scenarios produce identical input across Rust, Java, and JS.

Prerequisite: NAPI/WASM builds must be complete (`cd plugins/org.eclipse.elk.js && sh build.sh`).

---

### F. Memory Lifetime and Allocation Regression

```sh
# Weak-reference lifetime probes, including cancellation and panic cleanup
cargo test -p org-eclipse-elk-graph-json --test memory_lifecycle

# Exact live allocation deltas: JSON requests and a reused layered engine
cargo test -p org-eclipse-elk-graph-json --test memory_allocations

# Optional full corpus, after the Java input manifest has been generated
ELK_MEMORY_MANIFEST=tests/model_parity_full/java/java_manifest.tsv \
  cargo test --release -p org-eclipse-elk-graph-json --test memory_allocations
```

The allocation test covers 29 JSON inputs across nine algorithms and three inputs
for a reused `ElkLayered` engine (ordinary edges, splines, self-loops), with ten
warmup requests followed by three batches of 100 requests per input.
Both retained bytes and allocation counts must remain exactly unchanged.
Reusable engines may hold bounded processor caches; dropping the engine must
release them. The optional corpus check warms each model ten times and measures
three batches of two JSON requests. Manifest and input paths can be absolute or
workspace-relative, matching the parity scripts. The corpus check honors explicit
Java layout status. For legacy rows with an empty layout path and for two-column
model/input manifests, it uses `tests/phase_trace_expected_errors.json` to identify
expected errors. The eight label fixtures omitted from the original Java layout
export must succeed, and ticket 588 must return an error.

All allocation checks deliberately share **one test** in a separate executable:
do not add parallel tests to `memory_allocations.rs`, since unrelated allocations
would invalidate the process-wide counters. Static metadata initialization is
excluded by warmup. RSS can stay high after free and is not the assertion metric.
These checks cover native Rust allocations, not the JavaScript or WASM host heap.

Low-level graph callers must retain the containment root or detached nodes/ports.
Edge endpoints and non-owning layered properties are weak references;
`EdgeEndpointList::iter()` yields owned handles for live endpoints and skips
expired ones. `len`, `get`, and `remove_at` use the same live-endpoint indexing.

## 3. Scenario-Based Procedures

### 3.1 Daily Development (after code changes)

```sh
cargo build --workspace
cargo clippy --workspace --all-targets
cargo test --workspace
```

### 3.2 Processor/Feature Addition

All of 3.1 + phase wiring parity + model parity:

```sh
# After running 3.1:
LAYERED_PHASE_WIRING_PARITY_STRICT=true sh scripts/check_layered_phase_wiring_parity.sh
MODEL_PARITY_SKIP_JAVA_EXPORT=true \
  sh scripts/run_model_parity_elk_vs_rust.sh external/elk-models tests/model_parity
```

### 3.3 Option/Metadata Changes

All of 3.1 + API/metadata parity (9 algorithm + 2 core checks):

```sh
# After running 3.1:
sh scripts/check_core_options_parity.sh
sh scripts/check_core_option_dependency_parity.sh
ALGORITHM_ID_PARITY_STRICT=true sh scripts/check_algorithm_id_parity.sh
ALGORITHM_CATEGORY_PARITY_STRICT=true sh scripts/check_algorithm_category_parity.sh
ALGORITHM_NAME_PARITY_STRICT=true sh scripts/check_algorithm_name_parity.sh
ALGORITHM_DESCRIPTION_PARITY_STRICT=true sh scripts/check_algorithm_description_parity.sh
ALGORITHM_OPTION_SUPPORT_PARITY_STRICT=true sh scripts/check_algorithm_option_support_parity.sh
ALGORITHM_OPTION_DEFAULT_PARITY_STRICT=true sh scripts/check_algorithm_option_default_parity.sh
ALGORITHM_OPTION_DEFAULT_VALUE_PARITY_STRICT=true sh scripts/check_algorithm_option_default_value_parity.sh
ALGORITHM_FEATURE_PARITY_STRICT=true sh scripts/check_algorithm_feature_parity.sh
ALGORITHM_METADATA_PARITY_STRICT=true sh scripts/check_algorithm_metadata_parity.sh
```

### 3.4 JS/WASM Changes

All of 3.1 + JS tests + JS parity with a fresh Java export for the pinned ELK
version. `--require-java` rejects missing baselines; the runner resolves each model
by its exact manifest path and compares Java even when Rust and elkjs agree.
Use an explicit backend to avoid testing an older installed platform addon.

```sh
# From the repository root, rebuild all local bindings after Rust changes:
cd plugins/org.eclipse.elk.js
npm install --ignore-scripts
sh build.sh
npm test
node test/parity/run.mjs --models ../../external/elk-models \
  --java-baseline ../../tests/model_parity_full/java --require-java \
  --backend ./dist/elk-layout.darwin-arm64.node --output test/parity/results/native
node test/parity/run.mjs --models ../../external/elk-models \
  --java-baseline ../../tests/model_parity_full/java --require-java \
  --backend ./dist/wasm/org_eclipse_elk_wasm.js --output test/parity/results/wasm
npm pack --dry-run
```

Adjust the `.node` filename for the host platform. The Node.js fallback uses the
CommonJS bundle in `dist/wasm-node/`; browser imports and workers use ESM in
`dist/wasm/`. Verify both glue files and both `.wasm` binaries are present in the
packed main package, together with `LICENSE.md` and `NOTICE`. Test the CommonJS
fallback without a native addon on Node.js 18.0.0 and newer supported versions;
exercise direct, fake-worker, and worker_threads modes. Development/Vitest use
pinned Node.js 24. Browser direct layout and metadata promises must also wait
for the first WASM initialization, including concurrent first requests.
Each native platform package must contain its matching `.node`, `LICENSE`, and `NOTICE`.

The ELK 0.12.x regression fixtures are in
`plugins/org.eclipse.elk.alg.layered/tests/resources/node_flexibility/` (nine JSON
inputs), with Rust processor tests and `test/testElk012.test.js`,
`test/testElk0122.test.js`, and `test/testElk0125.test.js` covering second node
placement, inherited flexibility, port/label refresh, layer unzipping, ELK
`0.12.2` regressions, and `0.12.5` parity fixes (`#1`–`#4` & `elk.*` binary
fallback). `test/testHierarchyParity.test.js` compares hierarchical layered
layouts (compound ports beside a border crossing, edges that leave their
hierarchy level, `spacing.baseValue`) with `elkjs` on `layout_json`, NAPI and
WASM. `test/testPortSelfLoopAndNoLayout.test.js` does the same for an edge from
a port to the same port and for edges to a node with `elk.noLayout`. The ELK `0.12.2` 550-model run has 547 `PASS` and 3 `ELKJS_DRIFT`
classifications per backend (after `elkjs 0.12.2` restored DisCo); all 550 Rust
outputs match independently exported Java JSON. See the
[ELK 0.12.2 port report](tests/upgrade_0_12_2.md) and
[optimization report](tests/optimization_0_13_0.md) for recorded evidence.

### 3.5 Before Submitting a PR

Run all applicable items from 3.1–3.4 based on the type of changes.

### 3.6 Before Release (Release Checklist)

#### Validation Flow (run in order)

```sh
# 1. Phase wiring parity
LAYERED_PHASE_WIRING_PARITY_STRICT=true sh scripts/check_layered_phase_wiring_parity.sh

# 2. Build
cargo build --workspace

# 3. Clippy
cargo clippy --workspace --all-targets

# 4. Unit tests
cargo test --workspace

# 5. Full model parity (fresh Java export for an upstream version change)
sh scripts/run_model_parity_elk_vs_rust.sh external/elk-models tests/model_parity_full

# 6. Strict phase/final-layout gate (environment prerequisites in § 2.B)
sh scripts/run_full_trace_parity.sh external/elk-models /tmp/elk-full-phase-release-check

# 7. Release build
cargo build --workspace --release
```

Pass criteria:

- Step 1: `tests/layered_phase_wiring_parity.md` reports `status: ok`
- Step 2: Zero build errors/warnings
- Step 3: Zero clippy warnings
- Step 4: Zero test failures
- Step 5: Model parity report generated, drift=0 (or within known exceptions)
- Step 6: Strict report has status=pass, every expected input accounted for, all successful layouts/steps match, and specified errors match on both sides
- Step 7: Release profile build succeeds

**Note**: Steps 5 and 6 are both required to confirm full equivalence. Model parity verifies
final layout output; phase-step trace verifies intermediate state after each of the 50+
layered processors. A model may produce identical final output while diverging at an
intermediate step, so both checks are necessary; a differing exported state is a failure.

Failure triage:

1. Reproduce with a focused command (single crate/test/script).
2. Narrow scope to the failing module/phase.
3. If needed, compare Java/Rust phase traces to pinpoint the divergence.
4. Record root-cause hypothesis and reproduction command in `HISTORY.md`.

#### Metadata Gate (strict mode, required)

Run all commands from § 3.3 plus phase wiring:

```sh
LAYERED_PHASE_WIRING_PARITY_STRICT=true sh scripts/check_layered_phase_wiring_parity.sh
```

If any report (`tests/*_parity.md`) does not report `status: ok`, stop the release.

#### Performance Gate (required + recommended)

Required:

```sh
PARITY_COMPARE_MODE=baseline sh scripts/check_parity_regression.sh 5 3
sh scripts/check_recursive_parity_runtime_budget.sh \
  tests/results_recursive_layout_scenarios.csv default tests/recursive_runtime_budget.md
```

Java comparison (recommended):

```sh
sh scripts/check_java_parity.sh \
  tests/results_layered_issue_scenarios.csv tests/java_results_layered_issue_scenarios.csv 3 0
sh scripts/check_java_parity_scenarios.sh \
  tests/results_layered_issue_scenarios.csv tests/java_results_layered_issue_scenarios.csv 3 \
  tests/java_parity_thresholds.csv
```

#### Release Decision Rules

- `code quality + parity + runtime budget` all pass: **release allowed**.
- Only `baseline 5% regression` fails and Java parity passes:
  - Default policy: investigate the regression before release.
  - Exception: emergency release is allowed, but document the parity risk in release notes.
- Java parity fails: **stop the release**.

#### Artifacts to Review

The following reports are generated during release validation:

- `tests/core_options_parity.md`
- `tests/core_option_dependency_parity.md`
- `tests/algorithm_*_parity.md`
- `tests/layered_phase_wiring_parity.md`
- `tests/recursive_runtime_budget.md`
- `tests/java_vs_rust.md`
- `tests/java_vs_rust_baseline.md`
- `tests/java_parity_status.md`

#### Baseline Update Procedure

Update baselines only when all conditions are met:
- There is an intentional performance change (algorithm/options/environment).
- Repeated measurements show stable variance.
- The team approves the baseline movement.

```sh
sh scripts/run_parity_layered_issue_scenarios.sh \
  "issue_405,issue_603,issue_680,issue_871,issue_905" 20 3 \
  tests/results_layered_issue_scenarios.csv
PARITY_RECURSIVE_SCENARIO_PROFILE=default sh scripts/run_parity_recursive_layout_scenarios.sh \
  "" 5 1 tests/results_recursive_layout_scenarios.csv
sh scripts/update_parity_baseline.sh
sh scripts/update_parity_recursive_scenarios_baseline.sh
PARITY_COMPARE_MODE=baseline sh scripts/check_parity_regression.sh 5 3
```

For detailed baseline operations, see `tests/baselines/POLICY.md`.

#### Publish (crates.io + npm)

Publishing is driven by initial `v<version>` tags and subsequent `v<version>+rs.<N>`
revision tags (`VERSIONING.md` § 1 and § 6). The first tag has no suffix; the first
subsequent revision uses `+rs.1`. A new base version starts with a bare tag again.
Decide first whether this tag publishes:

- Fixes to publish: bump the package patch version and use its initial bare tag.
- Internal revisions without a package bump: use the next `+rs.N` for that same base version; existing registry versions are skipped.
- Authentication: existing npm7/crates18 Trusted Publishing registrations are reused.
  Do not add registry tokens to GitHub Secrets. For a new package/crate name, complete
  its bootstrap and register `openedges/elk-rs`, `release.yml`, and the appropriate
  environment before its first CI publication (`VERSIONING.md` § 6).

```sh
# 1. Set the package version everywhere (skip for a build-only tag)
python3 scripts/bump_version.py 0.12.0          # Cargo.toml/.lock, package.json files, lockfiles
python3 scripts/bump_version.py --check         # prints the single agreed version

# 2. Dry runs (query registries but do not publish; --allow-dirty for uncommitted trees)
python3 scripts/publish_crates.py --dry-run --allow-dirty   # packages + verifies the 18 crates
cd plugins/org.eclipse.elk.js && sh build.sh && cd -        # web + Node WASM, local NAPI
sh scripts/publish_npm.sh --dry-run --expect-version 0.12.0

# 3. Commit, tag, push (release.yml: build, npm + crates.io publish, GitHub Release)
git commit -am "release: prepare elk-rs 0.12.0"
git tag -a v0.12.0 -m "elk-rs 0.12.0 (ELK 0.12.0 parity)"
git push origin releases/0.12.0 && git push origin v0.12.0

# 4. Verify
npm view @openedges/elk-layout version && npm view @openedges/elk-layout-darwin-arm64 version
python3 scripts/publish_crates.py --list        # then check https://crates.io/crates/elk-layout
```

The commands above illustrate initial-release naming. Version 0.12.0 has already
been published and its tag corrected; do not replay these commands for that release.
For a new release, finish all gates before tagging.

Pass criteria:

- `bump_version.py --check` prints exactly one version and it equals the tag's base version
- Both dry runs finish without errors (`publish_crates.py` reports "dry run finished"; `publish_npm.sh` reports every package)
- After the tag run, every package/crate at that version exists on its registry and the
  skipped-because-existing lines in the workflow logs match what was already published

Credentials are Trusted Publishing only (GitHub Actions OIDC, `VERSIONING.md` § 6).
The workflow does not read `NPM_TOKEN`/`CARGO_REGISTRY_TOKEN` secrets. The crates job's
`CARGO_REGISTRY_TOKEN` environment variable contains only the short-lived auth-action
output; authentication failures fail the job without a fallback. Never
automatically published: `-ext.N` tags. A manual run of `release` (Actions → release → Run workflow)
builds the binaries and dry-runs both publish scripts against them, also when started on a
tag; its `publish_npm`/`publish_crates` inputs request a real publish. Both environments
allow only `v*` tags, so a manual actual publish must select a release tag.
Manual runs do not create a GitHub Release. An already published version is skipped
even during a dry run, so that result does not test OIDC authentication.

### 3.7 Performance Benchmark (6-Way Comparison)

Prerequisite: NAPI and WASM builds must be complete.

```sh
cd plugins/org.eclipse.elk.js && sh build.sh && cd -
```

Quick synthetic benchmark (26 scenarios, no Java):

```sh
PERF_SKIP_JAVA=true sh scripts/run_perf_benchmark.sh synthetic 5 1 tests/perf
python3 scripts/compare_perf_results.py tests/perf/
```

Full synthetic benchmark (all 6 engines including Java):

```sh
sh scripts/run_perf_benchmark.sh synthetic 20 3 tests/perf
```

Full model benchmark (all 6 engines including Java):

```sh
sh scripts/run_perf_benchmark.sh models 20 3 tests/perf
```

JS-only benchmark:

```sh
cd plugins/org.eclipse.elk.js && npm run bench
```

### 3.8 Porting a New ELK Version

See the porting workflow in `VERSIONING.md`.

---

## 4. Known Issues

### 4.1 Historical Original-Java Exceptions and Separate JS Results

The Java rows below describe the historical unmodified-reference artifacts.
They are not waivers for the corrected full-corpus gate in § 2.B. That gate
accounts for every input and permits only the explicit matching error in
`tests/phase_trace_expected_errors.json`.

| Category | Item | Count | Description |
|----------|------|-------|-------------|
| Java non-ok | exception/timeout | 9 | Models where Java ELK itself throws or times out |
| Java non-ok | NaN output | 1 | `213_componentsCompaction.elkt` — Java `ComponentsCompactor` NaN propagation; Rust output is correct |
| ELKJS drift | GWT artifact | 20 | elk-rs matches Java 100%; only elkjs diverges (y-offset, floating-point) |
| Static parity (`custom/0.11.0` only) | extension option | 1 | `org.eclipse.elk.layered.layering.ignoreEdgeInLayer` is an elk-rs extension with no Java ELK 0.11.0 counterpart, so `algorithm_option_support` (layered 153 vs 152) and `algorithm_option_default` (1 extra pair) report it; both are non-strict and `main` is 152/152 |

### 4.2 Cross-hierarchy edges (corrected 2026-10-23, refined 2026-12-06)

The importer follows ELK Java `ElkGraphImporter` for both kinds of edge that a
layout run cannot route:

- **Edge that leaves the hierarchy level (flat import).** Under
  `SEPARATE_CHILDREN`, which is also what a graph without the option resolves to,
  `importFlatGraph` only transforms an edge that connects two children of the
  graph being laid out, or a child with that graph. Any other edge is not part
  of that layout run and is left untouched: it gets no route, so the result has
  no `sections` for it unless the input already had some (its `container` is
  still reported), and the rest of the graph is laid out, as in Java and elkjs.
  Use `INCLUDE_CHILDREN` to have such an edge routed.
- **Edge in scope whose endpoint cannot be resolved.** The importer reports
  `UnsupportedGraphException`, which the JSON layout API converts into `Err`.
  Examples are elkjs#8 (a child connected to its own parent) and ticket 588.
  Ticket 588 is an explicit negative fixture and both engines must return that
  exception. Its input remains in the full-corpus denominator.
- **Edge to a node that is excluded from layout.** `importFlatGraph` only skips
  an edge that has `elk.noLayout: true` itself. An edge to a child with
  `elk.noLayout: true` is transformed, its endpoint has no counterpart in the
  layout, and the result is the same `UnsupportedGraphException`. Only the
  hierarchical import (`INCLUDE_CHILDREN`) skips an edge because of its
  endpoints.

Two Rust-only behaviours that did not match Java are removed: the earlier
graceful skip of every unresolved edge (2026-10-23) and the center-to-center
fallback section that was generated for an edge without a route (2026-12-06).
`elk_live_examples_test` and the full workspace suite pass. The per-example
30-second timeout remains. See the [validation report](tests/phase_trace_audit.md).
Regression tests: `plugins/org.eclipse.elk.graph.json/tests/all/hierarchy_parity_regressions_test.rs`
and `plugins/org.eclipse.elk.js/test/testHierarchyParity.test.js`; for edges to a
node without layout `plugins/org.eclipse.elk.graph.json/tests/all/port_self_loop_and_no_layout_test.rs`
and `plugins/org.eclipse.elk.js/test/testPortSelfLoopAndNoLayout.test.js`.

### 4.3 Stale Maven Cache (Java Export)

**Symptom**: Java determinism patches apply correctly (verified in source tree)
but the parity test still produces unpatched output.

**Root cause**: Stale ELK SNAPSHOT JARs in `~/.m2/repository/org/eclipse/elk/`.
Tycho/OSGi resolves bundles by highest version, so a leftover `X.Y.Z-SNAPSHOT`
that is higher than the version being built silently overrides the freshly
compiled patched JARs at test runtime.

**Prevention**: `java_model_parity_trace.sh` automatically purges all ELK
SNAPSHOT directories from the Maven cache before building. This guard runs
unconditionally (unless `JAVA_PARITY_DRY_RUN=true`).

**Manual fix**:

```sh
find ~/.m2/repository/org/eclipse/elk -name '*-SNAPSHOT' -type d -exec rm -rf {} +
```

Then re-run without `MODEL_PARITY_SKIP_JAVA_EXPORT=true` to regenerate the
Java baseline.

**Diagnosis**: Use `javap -c` on the suspect class inside the cached JAR to
confirm which code variant is present:

```sh
# Check if the patched MultimapBuilder is in the built JAR:
jar_path=$(find ~/.m2/repository/org/eclipse/elk -name '*.jar' -path '*/alg.layered/*' | head -1)
javap -c -classpath "$jar_path" org.eclipse.elk.alg.layered.intermediate.loops.SelfHyperLoop \
  | grep -E 'MultimapBuilder|ArrayListMultimap'
```

### 4.4 Failure Analysis

See the "Failure Analysis Loop" section in `tests/PARITY.md`.

### 4.5 Differences Outside the Model Corpus (2026-12-08)

Found by comparing small graphs with ELK Java `0.12.2` across layered option
combinations, random graph sets and ten other algorithms. No model of the
corpus reaches them, so the parity gates do not show them. Reproducing graphs
are in `HISTORY.md` (2026-12-06 to 2026-12-08).

Fixed differences are regression cases in `tests/layered_java_parity/`
(`<name>.input.json`, the ELK Java output `<name>.expected.json`, and the Java
result of every case in `references.json`). They are read by
`layered_java_parity_fixtures_test.rs`, `binary_layout_covers_layered_java_parity_fixtures`
and `plugins/org.eclipse.elk.js/test/testLayeredJavaParity.test.js`. To check
the fixtures against ELK Java, or to write them again with `--write`:

```sh
python3 -B tests/layered_java_parity/java/check_reference.py \
  --classpath "$ELK_REFERENCE_CLASSPATH"
```

The classpath holds the compiled modules of unmodified ELK `v0.12.2` (core,
graph, graph.json, alg.common, alg.layered) and their dependencies;
`UPSTREAM_ISSUES.md` says how to build one from the local Maven cache. Seven
layered cases with ports of a root graph without a size
(`ZERO_SIZE_RESIZE_CASES`) expect the result of the corrected reference, because
unmodified Java writes `NaN` there; the script checks that Java differs from
them only by those values. Until 2026-12-09 they were recorded with the patched
`ElkUtil` and described as unmodified Java. The cases
of the other algorithms are in `tests/algorithms_java_parity/` (read by
`algorithms_java_parity_fixtures_test.rs`,
`binary_layout_covers_algorithms_java_parity_fixtures` and
`testAlgorithmsJavaParity.test.js`) and are checked the same way with
`tests/algorithms_java_parity/java/check_reference.py`, whose classpath also
holds the modules of those algorithms.

Both the fixture tests and the comparison scripts read a Java `NaN` or
`Infinity` as `null`, which is what the JSON output of elk-rs and elkjs has.

Option values (2026-12-09, `openedges/elk-lean#5`): the layout engine does not
check the bounds of the options, as in ELK Java and elkjs, and option strings
are parsed with the rules of Java (`core::util::java_parse`). The fixtures
`option_parse_*`, `fixed_ratio_*` and `out_of_range_*` in
`tests/layered_java_parity/` and the `fixed_junction_point_*`,
`fixed_position_*` and out-of-range cases in `tests/algorithms_java_parity/`
cover them. `java_option_parse_test.rs` (elk.core) compares 129 option strings
with the results of ELK Java. A graph for which Java does not finish is no
fixture: the Fruchterman-Reingold model of `force` with a negative number of
iterations and a positive temperature fails in elk-rs
(`force_with_a_negative_number_of_iterations_fails`), and so does a radial
compactor whose ring can never overlap (`compactionStepSize` of `0` or less,
or a negative spacing, an `UnsupportedConfigurationException`; with valid
options, the `WEDGE_COMPACTION` graph of eclipse-elk/elk#254, an
`UnsupportedGraphException`; `compaction_termination_test.rs` of the radial
crate, which also checks the bound on random boxes).

Network simplex pivots (2026-12-09, `openedges/elk-rs#6`): with integral
weights and a spanning tree, both network simplex solvers (`NetworkSimplex` for
node placement and compaction, `FlatNetworkSimplex` for layering) make the
pivots of Java with incremental bookkeeping (`incremental_pivots.rs` in
elk.alg.common), and the feasible tree skips the walk from node 0 when only one
edge becomes tight. Unit tests in the same module run the Java computation
beside it (`with_java_computation_only`): `incremental_pivots_are_the_java_pivots`
compares the leaving and entering edge, the postorder numbers, the cut values,
the tree edges and their order and the layers after every pivot, and
`execute_with_incremental_pivots_gives_the_java_layers` and
`flat_network_simplex_matches_java_pivots_on_long_paths` compare the result with
iteration limits and balancing. The fixture
`network_simplex_placement_long_edges` in `tests/layered_java_parity/` checks a
graph with many long edges against ELK Java.

Options of the JSON output adjustments (2026-12-09): the Rust-only adjustments
of the JSON output read their options like the option setter, under any key
(`elk.hierarchyHandling` as well as `org.eclipse.elk.hierarchyHandling`) and
with an enumeration as its ordinal. `hierarchy_handling_is_read_like_the_option_on_every_path`
(binary_api) compares the stream, DOM and binary paths, and the fixtures
`hierarchy_handling_ordinal` and `hierarchy_handling_short_key_dom_path` check
two of them against ELK Java.

Graphs for which both engines fail, with different exception classes (Java has
an internal error, elk-rs reports an `org.eclipse.elk.core.*` exception from
the same processor):

- **Inside self loop from a compound port to the same port** (port on a side
  along the layout direction): Java `ConcurrentModificationException` or
  `NullPointerException`, elk-rs `UnsupportedGraphException`.
- **Inside self loop between two ports on a side across the layout direction**
  (compound with a child but without an edge between a port and a child, and
  with `separateConnectedComponents: false` or under `INCLUDE_CHILDREN`; in the
  default flat mode the graph is laid out): Java
  `ArrayIndexOutOfBoundsException` in `LayerSweepTypeDecider`, elk-rs
  `UnsupportedGraphException`.
- **Post-compaction with two hitboxes that have the same centre x** (for
  example an edge from a port to the same port): Java `IllegalStateException`,
  elk-rs `UnsupportedConfigurationException` with the same message.
- **`NETWORK_SIMPLEX` node placement of a flexible node with self loop ports**:
  Java `IllegalStateException`, elk-rs `UnsupportedConfigurationException` with
  the same message.
- **`NETWORK_SIMPLEX` node placement of a node with flexible port positions and
  the port of a self loop on a side along the layout direction** (for example a
  `FIXED_SIDE` node with `nodeFlexibility.default: PORT_POSITION`): Java
  `NullPointerException` in `NetworkSimplexPlacer.applyPositions`, elk-rs
  `UnsupportedGraphException`.
- **Hierarchical port on a side across the layout direction with `POLYLINE`
  or `SPLINES` edge routing** (port constraints of the compound node
  `FIXED_SIDE` or stricter; for example a NORTH port with
  `elk.direction: RIGHT`): Java `NullPointerException` in
  `BetweenLayerEdgeTwoNodeCrossingsCounter` (greedy switch) if two or more
  edges use the port, or in `SplineSegment.anchorY` with `SPLINES` (also for
  one incoming edge); elkjs fails as well. elk-rs reports
  `UnsupportedGraphException` at the same two places. With `ORTHOGONAL`
  routing, with free port constraints, or with the port on a side along the
  layout direction, all three lay the graph out.
- **Self loop with a port without a side** (for example between two ports
  without a side on a compound node that has fixed port sides and no size, so
  that no side can be computed from the port position): Java
  `IllegalArgumentException` in `SelfLoopType.fromPortSides`, elk-rs
  `UnsupportedConfigurationException` with the same message. A compound node
  without a size under `INCLUDE_CHILDREN` whose ports without a side have
  edges from inside fails in another place: with `FIXED_ORDER`
  `IllegalStateException: Port side is undefined` in `PortListSorter`, with
  `FIXED_SIDE` an `IllegalArgumentException` of the label and node size
  calculator. (A self loop on a `FIXED_ORDER` or `FIXED_POS` node, which this
  entry named until 2026-12-09, is laid out.)
- **Node that is not in a layer when the sweep direction of the crossing
  minimization is chosen** (seen for the dummy node of a hierarchical port on
  a side across the layout direction, three levels deep): Java
  `NullPointerException` in `LayerSweepTypeDecider.nodeInfoFor`, elk-rs
  `UnsupportedGraphException`.

- **Edge with two or more sources or targets** in a graph without
  `INCLUDE_CHILDREN`: Java `IllegalArgumentException` in
  `ElkGraphUtil.getSourceNode`, elk-rs `UnsupportedConfigurationException`
  with the same message (`Passed edge is not 'simple'.`).

- **Constraints that leave a cycle for the layerer** (for example a partition
  order against an edge that the cycle breaker keeps): Java
  `StackOverflowError` (`LONGEST_PATH`, `LONGEST_PATH_SOURCE`,
  `COFFMAN_GRAHAM`) or `OutOfMemoryError` (`STRETCH_WIDTH`, `MIN_WIDTH`,
  `INTERACTIVE`), elk-rs `UnsupportedGraphException` (`MIN_WIDTH` and
  `INTERACTIVE` did not finish until 2026-12-09). A cycle reachable from the root of `radial`,
  and the cycles of `vertiflex`, end the same way.
- **External port of the root graph** (a port of the root graph with an edge
  to a child, or with labels placed inside): Java `NullPointerException` in
  `ElkGraphImporter.transformExternalPort` (elkjs a `TypeError`), elk-rs
  `UnsupportedGraphException`. A port of the root graph without such an edge
  is left where the input puts it, as in Java; only the ports of a compound
  node are placed. If the root graph has no size, unmodified Java divides by
  that size when it resizes the root graph and writes `NaN` for the y of its
  ports (elkjs `null`); elk-rs keeps the finite position of the corrected
  reference (patch `0002`, `UPSTREAM_ISSUES.md`).
- **`mrtree` with nodes that have more than one parent**: where the nodes of a
  level get identifiers of different lengths, Java fails with a
  `StringIndexOutOfBoundsException` in `FanProcessor`; where the siblings of a
  level form a cycle, Java fails with a `StackOverflowError` in
  `NodePlacer.secondWalk`. elk-rs reports `UnsupportedGraphException` in both
  places (`mrtree_fan_identifier_lengths`, `mrtree_sibling_cycle`).
- Other places where Java has an internal error (`NoSuchElementException`,
  `IndexOutOfBoundsException`, `NullPointerException`) are listed with their
  cases in `HISTORY.md` and `references.json`.

Both engines report `UnsupportedGraphException` for an **edge between two
children of a compound node with `elk.noLayout`** under `INCLUDE_CHILDREN`
(the edge and its end points are not excluded, their compound node is), and
for an **edge with two or more sources or targets** under `INCLUDE_CHILDREN`
(`Hyperedges are not supported.`).

Remaining differences:

- **By design: `cycleBreaking.strategy` `SCC_CONNECTIVITY` or `SCC_NODE_TYPE`
  on a connected graph with more than 128 nodes.** Java and elkjs do not
  finish (a chain of 129 nodes was stopped after 30 seconds in Java; a chain
  of 128 nodes is laid out at once), or finish with an edge of an acyclic
  graph reversed. `Tarjan.stronglyConnected` compares the id and the low
  link of a node as two `Integer` objects, which are not the same object
  above 127. elk-rs compares the values and lays the graph out. With 128
  nodes or fewer in every connected component, both agree.
- **Java does not finish: `STRETCH_WIDTH` layering with a node without
  height.** The normalized size of the other nodes is infinite, so no node
  fits into a layer, and Java widens the layers and starts again forever.
  elk-rs stops when a wider layer cannot change any decision and reports
  `UnsupportedGraphException` (`stretch_width_layering_of_a_node_without_height_fails`).
- **Java fails, elk-rs lays the graph out: deep graphs.** Java walks graphs
  recursively and fails with a `StackOverflowError` for a chain of about 5,000
  nodes with `radial` and 20,000 nodes with layered or `mrtree` (the limit
  depends on the stack size of the JVM). elk-rs continues such walks on new
  stack segments (`ensure_sufficient_stack`) and lays these graphs out in native
  code and NAPI. The WASM build has no stack segments and fails at the stack
  limit of the JS engine: in Node 24 from about 1,500 to 2,000 nodes with
  `radial`, 4,000 with `mrtree` and 5,000 to 8,000 with layered (the limit moves
  as V8 optimizes the functions). elkjs fails with a `RangeError` from 5,000
  nodes with `radial` and `mrtree` and 20,000 with layered. A nested hierarchy
  of 1,000 levels lays out in WASM with and without global layout options, and
  one of 1,500 levels fails. With global layout options, native code and NAPI
  read up to 100,000 levels of JSON nesting (about 50,000 levels of hierarchy;
  `layout_deeply_nested_json_into`). After such an error the JS wrappers replace
  the WASM instance with a new one, which lays out the next graph
  (`wasm-stack-guard.js`).
- **Java does not finish: `mrtree` with too many paths.** Java walks a node once
  for every path from the root. A DAG in which many nodes have more than one
  parent (a ladder, for example) has exponentially many paths: Java failed
  after 17 seconds for a ladder of depth 12 and did not finish for depth 16.
  elk-rs counts the paths first and reports `UnsupportedGraphException` (`... too
  many paths from its root ...`) above 10,000,000 visits.
- **Java does not finish: `radial` overlap removal of nodes that cannot
  separate.** Two overlapping nodes of a ring whose centres lie on one ray from
  the root move outwards together, and Java's
  `while (overlapLayer(nodes)) contractLayer(nodes, false)` does not end. elk-rs
  reports `UnsupportedGraphException` (`... because they move outwards
  together.`), and also when a step outwards no longer changes the coordinates.
  A share of a step that is below the rounding of a coordinate counts as no
  move, as in Java's rounds, and a jump over many rounds stops a coordinate
  where its share starts to be lost: two nodes on nearly one ray, such as a
  node with two parents and its child
  (`nodes_on_nearly_one_ray_below_the_rounding_fail`), fail too (until
  2026-12-09, the estimate of the rounds left added up that share and gave a
  layout with coordinates of about 4.8e18).
- **Only elkjs differs from Java, and elk-rs follows Java:** the order of the
  ports with `considerModelOrder.strategy` (the comparator answers "less" for
  both orders of two ports it cannot tell apart; Java's TimSort swaps such a
  pair and the sort of elkjs keeps it), widths that Java rounds to a `float`,
  the heap of `java.util.PriorityQueue` (`COFFMAN_GRAHAM`), `int` arithmetic
  that wraps around (graph wrapping, polyomino grids), the iteration order of
  `java.util.HashSet` (`sporeOverlap`, `sporeCompaction`), and graphs where
  Java fails with an `ArrayIndexOutOfBoundsException` that elkjs does not
  check. The JS test lists each case with its reason.
- **Platform of the JVM: `radial` with `optimizationCriteria: EDGE_LENGTH`.**
  Several rotations can have the same edge length to the last bit, which
  `Math.cos` and `Math.sin` decide. elk-rs computes them like the JVM on
  AArch64 (`java_trig`), on every platform. The JVM on x86_64 and elkjs (fdlibm
  in V8) can choose another of the equal rotations; the reference of
  `radial_edge_length_rotation_tie` is that of AArch64.
- **Open: node promotion with a label dummy that `BF_MODEL_ORDER` or
  `DF_MODEL_ORDER` leaves without a layer** (an edge with a label against the
  model order). Java keeps the dummy connected with a stale id. For most such
  graphs its `NodePromotion` does not finish, or it fails with a
  `NullPointerException`; elk-rs reports `UnsupportedGraphException` (`The node
  promotion found an edge without a source or a target node.`). In one of 600
  random graphs Java laid the graph out and left the two labelled edges
  without sections. Matching it would keep the stale dummy through every later
  processor.
- **Not comparable: node promotion with partitions.** `PartitionMidprocessor`
  of Java keeps the nodes in a `HashMultimap`, so their order depends on
  identity hash codes: the result changes between layouts in one JVM (one
  graph gave three different layouts in five) and between identical parts of
  one graph. A new JVM with default flags repeats the same hash codes and the
  same result. With a `LinkedHashMultimap`, Java gives the result of elk-rs.
- **Not comparable: the order of a ring in `radial` overlap removal.**
  `RadiusExtensionOverlapRemoval` takes the next ring from
  `RadialUtil.getNextLevelNodeSet`, a `HashSet` of nodes, so its order depends
  on identity hash codes (it changes between layouts in one JVM, not between
  new JVMs with default flags). The order decides which neighbours are tested for an
  overlap and whose movement the following ring takes. elk-rs takes the
  children in the order of their parents. Like Java, it does not use the order
  that a `sorter` gives (Java sorts a copy of the set). In 443 random radial
  graphs this changed the last bits of one.
- **By design (user decision): the last bits of `stress`.** The SIMD path of
  `StressMajorization` (`0.12.4`, Phase 2) divides the desired distance by the
  distance once and sums in parallel vector accumulators; Java computes
  `apsp * dx / eucDist` and adds one term after the other. Coordinates differ
  in the last bits (62 of 85 compared stress graphs; at most `3e-7`, at a
  coordinate of `1.66e9` from the `Integer.MAX_VALUE` distance of unconnected
  nodes), within the `1e-6` tolerance of model parity. Java's order matches
  all of them but is 7–19% slower.
- **By design (user decision): the last bits of `radial` overlap removal.**
  `RadiusExtensionOverlapRemoval` estimates the steps that a ring needs and
  jumps over all but the last two of them (at most 9,998 steps at first,
  `0.12.3`); Java moves one step at a time and computes the direction again from
  the rounded position. 7 of 443 random radial graphs differ in the last bits;
  moving one step at a time matches them but makes `radial_xlarge` about five
  times slower. After the first jump, elk-rs moves one step at a time like Java
  until the steps left would move more than 100,000,000 nodes, and then jumps
  again. There Java takes seconds or longer (for a ring of three nodes next to
  a sibling of size 3e8, 1e9 and 1e10: 2.3 s, 7.1 s and 68 s), and the
  positions differ from Java by up to `3e-8` of the coordinate, about as much as
  with the first jump and one step at a time after it: Java's own rounding
  builds up over the steps.
- **Debug builds only: `debug_assert!` of `BKNodePlacer`.** The two
  assertions of `ThresholdStrategy` are those of Java. Some graphs (one of the
  option sweep with `SPLINES` and `spacing.nodeNode: 0.5`, and eleven of
  3,000 random node promotion graphs) make a debug build panic where release
  builds, Java and elkjs (which run without assertions) lay the graph out the
  same; Java with `-ea` fails with an `AssertionError` on all twelve.
- **Not comparable: `randomSeed: 0`.** Java uses a time-based `new Random()`
  (layered, force, `random`), so its result changes from run to run. elk-rs
  uses a fixed seed of `0` in layered and force.
- **Not reproduced: the search by object of `ScanlineConstraintCalculator`**
  (common compaction), which a code review pointed out. No graph that shows a
  difference was found.
- **Open: one option under two keys of one element.** Java applies the
  options of an element in the order of the JSON text, so the last key with a
  value that it parses wins. The DOM path of `layout_json` reads the options
  from a `serde_json` map without `preserve_order`, in the order of the key
  names. For `{"hierarchyHandling": "SEPARATE_CHILDREN",
  "elk.hierarchyHandling": "INCLUDE_CHILDREN"}`, Java uses `INCLUDE_CHILDREN`
  and `layout_json` uses `SEPARATE_CHILDREN`, with and without global options
  (2026-12-09). With `preserve_order`, the keys of the JSON output would also
  come in another order.

---

## 5. Documentation Map

| Purpose | Document |
|---------|----------|
| Full verification system details (architecture, env vars, directory) | `tests/PARITY.md` |
| Script reference | `tests/README.md`, `scripts/README.md` |
| Baseline management | `tests/baselines/POLICY.md` |
| Java CI failure triage | `tests/java_parity_triage.md` |
| Versioning and porting policy | `VERSIONING.md` |
| Project status | `AGENTS.md` |
| Development history | `HISTORY.md` |
| Java determinism patches | `scripts/java/patches/README.md` |
| Defects of ELK Java and elkjs, upstream issue drafts | `UPSTREAM_ISSUES.md`, `tests/upstream_issues/` |
