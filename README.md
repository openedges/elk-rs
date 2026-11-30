# elk-rs

[![npm](https://img.shields.io/npm/v/%40openedges%2Felk-layout)](https://www.npmjs.com/package/@openedges/elk-layout)
[![crates.io](https://img.shields.io/crates/v/elk-layout)](https://crates.io/crates/elk-layout)
[![CI](https://github.com/openedges/elk-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/openedges/elk-rs/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-EPL--2.0%20OR%20GPL--3.0--or--later-blue.svg)](LICENSE)

Pure Rust port of the [Eclipse Layout Kernel (ELK)](https://eclipse.dev/elk/), engineered for **1:1 layout parity with Java ELK 0.12.2** and high-throughput execution across native Rust, Node.js (NAPI), and WebAssembly (`simd128`).

`elk-rs` ships as:

- **`@openedges/elk-layout`** on npm — drop-in replacement for [elkjs](https://github.com/kieler/elkjs) with automatic prebuilt native NAPI addons and WebAssembly fallback for Node.js and browsers.
- **`elk-layout`** on crates.io — single facade crate re-exporting all ported `org-eclipse-elk-*` plugins and the elkjs-compatible JSON layout API.

## Highlights

- **1:1 Parity with Java ELK 0.12.2**: `1,989 / 1,989` comparable models match on the full `elk-models` corpus (`0` drift), `196,407` intermediate layered processor states verified across all `1,998` inputs, and `550 / 550` Java matches across NAPI, Web WASM, and Node.js WASM.
- **High Performance**: On Apple M1 across 26 synthetic benchmarks, **14.6x–16.0x faster** than Java ELK `0.12.2` (native/NAPI), **11.0x–11.2x faster** in WASM, and **138x–189x faster** than `elkjs 0.12.2`.
- **Drop-In `elkjs` API**: Compatible `layout()`, `knownLayoutAlgorithms()`, `knownLayoutOptions()`, `knownLayoutCategories()`, Web Worker, and Node.js `worker_threads` support with no GWT runtime overhead.
- **Cross-Platform Delivery**: Prebuilt native NAPI binaries for 6 platforms (macOS, Linux glibc/musl, Windows) with transparent WASM fallback for browsers and other targets.
- **Full Algorithm Coverage**: Layered, Stress, Force, MrTree, Radial, DisCo, Rect Packing, SPOrE (Overlap & Compaction), Top-down Packing, VertiFlex, Box, Fixed, and Random.

## JavaScript / TypeScript (`@openedges/elk-layout`)

### Installation

```bash
npm install @openedges/elk-layout
```

- **Node.js**: Requires **Node.js 18 or later**. On supported platforms, npm installs the matching native NAPI addon via `optionalDependencies`; other targets automatically fall back to the bundled Node.js WASM module.
- **Browsers**: Uses the bundled ESM WebAssembly module (`simd128` enabled; requires Chrome 96+, Firefox 89+, or Safari 16.4+).

### Usage

#### ESM / TypeScript

```ts
import ELK from '@openedges/elk-layout';

const elk = new ELK();

const graph = {
  id: 'root',
  layoutOptions: { 'elk.algorithm': 'layered' },
  children: [
    { id: 'n1', width: 30, height: 30 },
    { id: 'n2', width: 30, height: 30 },
  ],
  edges: [{ id: 'e1', sources: ['n1'], targets: ['n2'] }],
};

const laidOut = await elk.layout(graph);
```

#### CommonJS

```js
const ELK = require('@openedges/elk-layout');
const elk = new ELK();

elk.layout({
  id: 'root',
  layoutOptions: { 'elk.algorithm': 'layered' },
  children: [
    { id: 'n1', width: 30, height: 30 },
    { id: 'n2', width: 30, height: 30 },
  ],
  edges: [{ id: 'e1', sources: ['n1'], targets: ['n2'] }],
}).then(console.log);
```

#### Worker Mode (`worker_threads` / Web Worker)

```js
const ELK = require('@openedges/elk-layout');

const elk = new ELK({
  workerUrl: require.resolve('@openedges/elk-layout/js/elk-worker.js'),
});

elk.layout(graph).finally(() => elk.terminateWorker());
```

### Prebuilt Native NAPI Platforms

| Platform | Optional Package |
|---|---|
| macOS ARM64 (Apple Silicon) | `@openedges/elk-layout-darwin-arm64` |
| macOS x64 (Intel) | `@openedges/elk-layout-darwin-x64` |
| Linux x64 (glibc) | `@openedges/elk-layout-linux-x64-gnu` |
| Linux x64 (musl / Alpine) | `@openedges/elk-layout-linux-x64-musl` |
| Linux ARM64 (glibc) | `@openedges/elk-layout-linux-arm64-gnu` |
| Windows x64 (MSVC) | `@openedges/elk-layout-win32-x64-msvc` |

See [`plugins/org.eclipse.elk.js/README.md`](plugins/org.eclipse.elk.js/README.md) for the full JS/TS API reference and browser/worker details.

## Rust (`elk-layout`)

### Installation

```bash
cargo add elk-layout
```

### JSON String API

```rust
let graph = r#"{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "layered" },
  "children": [
    { "id": "n1", "width": 30, "height": 30 },
    { "id": "n2", "width": 30, "height": 30 }
  ],
  "edges": [{ "id": "e1", "sources": ["n1"], "targets": ["n2"] }]
}"#;

// Second argument supplies global default layout options as JSON.
let laid_out: String = elk_layout::layout_json(graph, "{}")?;
```

### `serde_json::Value` API

When you already hold a `serde_json::Value`, use `layout_value` to avoid a JSON text round trip:

```rust
let graph_value: serde_json::Value = serde_json::from_str(graph)?;
let laid_out_value = elk_layout::layout_value(graph_value, "{}")?;
```

All underlying ELK plugins (`org-eclipse-elk-graph`, `org-eclipse-elk-core`, `org-eclipse-elk-alg-*`, `org-eclipse-elk-graph-json`, `org-eclipse-elk-conn-gmf`) are also published individually at the same version with exact intra-workspace pins and re-exported under `elk_layout::graph`, `elk_layout::core`, `elk_layout::alg::*`, and `elk_layout::graph_json`. See [`crates/elk-layout/README.md`](crates/elk-layout/README.md).

## Supported Algorithms

| Algorithm | ELK ID |
|---|---|
| Layered | `org.eclipse.elk.layered` |
| Stress | `org.eclipse.elk.stress` |
| Force | `org.eclipse.elk.force` |
| MrTree | `org.eclipse.elk.mrtree` |
| Radial | `org.eclipse.elk.radial` |
| DisCo | `org.eclipse.elk.disco` |
| Rect Packing | `org.eclipse.elk.rectpacking` |
| SPOrE Overlap | `org.eclipse.elk.sporeOverlap` |
| SPOrE Compaction | `org.eclipse.elk.sporeCompaction` |
| Top-down Packing | `org.eclipse.elk.topdownpacking` |
| VertiFlex | `org.eclipse.elk.vertiflex` |
| Box / Fixed / Random | `org.eclipse.elk.box`, `org.eclipse.elk.fixed`, `org.eclipse.elk.random` |

## Performance (`0.12.3`)

Measured on a single machine (**Mac mini `Macmini9,1`, Apple M1 8-core 4P+4E, 8 GB RAM, macOS 27.2, Rust 1.97.1, Node.js 24**) across **26 synthetic scenarios** (10 iterations, 3 warmups, 3-round alternating medians):

| Engine | 26-Scenario Mean (ms) | vs `elk-rs 0.12.2` | vs Java ELK `0.12.2` (`115.28 ms`) | vs `elkjs 0.12.2` (`1,452.95 ms`) |
|---|---:|---:|---:|---:|
| **`rust_native`** (`mimalloc-alloc`) | **7.18** | **3.82x** (-73.8%) | **16.05x** | — |
| **`rust_api`** (`layout_json`, `mimalloc-alloc`) | **7.67** | **3.76x** (-73.4%) | **15.02x** | **189.4x** |
| **NAPI** (`darwin-arm64`, `mimalloc`, `fat LTO`) | **7.88** | **3.83x** (-73.9%) | **14.64x** | **184.5x** |
| **WASM** (`layout_json_bytes`, `simd128`, `fat LTO`) | **10.34** | **4.16x** (-76.0%) | **11.15x** | **140.5x** |
| **WASM** (`layout_json`, `simd128`, `fat LTO`) | **10.51** | **4.10x** (-75.6%) | **10.97x** | **138.2x** |

Selected scenarios (ms, lower is faster):

| Scenario | `rust_native` | NAPI | WASM (`layout_json_bytes`) | Java ELK `0.12.2` |
|---|---:|---:|---:|---:|
| `layered_medium` | 1.37 | 1.44 | 2.05 | 11.40 |
| `layered_xlarge` | 76.83 | 84.19 | 106.79 | 457.77 |
| `force_xlarge` | 30.74 | 32.63 | 43.59 | 1,059.44 |
| `stress_xlarge` | 45.62 | 46.72 | 60.72 | 1,122.14 |
| `radial_xlarge` | 1.15 | 2.64 | 4.02 | 17.41 |
| `mrtree_xlarge` | 2.68 | 4.36 | 5.78 | 31.81 |
| `rectpacking_xlarge` | 2.25 | 3.14 | 5.46 | 7.99 |

Every engine outperformed Java ELK `0.12.2` across all 26/26 scenarios. Full methodology, per-scenario CSVs, binary hashes, and end-to-end JS object API timings are published in [`tests/upgrade_0_12_2.md`](tests/upgrade_0_12_2.md).

## Parity & Quality Verification

Each release is validated against pinned upstream references (`external/elk` `v0.12.2`, `external/elkjs` `0.12.2`, `external/elk-models`):

- **Model Parity**: `1,989 / 1,989` comparable models match Java ELK `v0.12.2` (`0` drift, `0` errors).
- **Strict Phase-Step Trace**: `196,407` intermediate layered processor states match across all `1,998` corpus inputs (`1,997` layouts + `1` matching `UnsupportedGraphException`).
- **3-Way JS Parity**: `550 / 550` Java matches on NAPI, browser ESM WASM, and Node.js CJS WASM (`547 PASS` + `3 ELKJS_DRIFT`, `0` failures).
- **Static Metadata & Wiring**: `12 / 12` strict parity checks (`441` layout option pairs across `21` algorithms).
- **Memory & Lifetime Regression**: `1,998 / 1,998` full-corpus release `memory_allocations` pass with `0` retained bytes and `0` retained allocations (including exception unwind paths), plus `0` bytes WASM heap growth across 30 consecutive `layered_xlarge` runs.

See [`tests/upgrade_0_12_2.md`](tests/upgrade_0_12_2.md) and [`CHANGELOG.md`](CHANGELOG.md) for the complete `0.12.3` verification report and release notes.

## Building from Source

### Prerequisites

- **Rust `1.97.1`** (`rust-toolchain.toml` / `mise.toml`), with `wasm32-unknown-unknown` target for WASM builds
- **Node.js `24`** (`mise.toml`) for JS tests and NAPI/WASM packaging
- **[wasm-pack](https://rustwasm.github.io/wasm-pack/)** and **[@napi-rs/cli](https://napi.rs/)** (for building the npm package locally)
- Full parity runs against Java ELK require JDK 21 and Maven (see [`TESTING.md`](TESTING.md) § 1)

### Rust Workspace

```sh
git submodule update --init --recursive
cargo build --workspace
cargo clippy --workspace --all-targets
cargo test --workspace
```

### JS / NAPI / WASM Package

```sh
cd plugins/org.eclipse.elk.js
sh build.sh                    # Browser ESM WASM + Node.js CJS WASM + local NAPI addon
npm install --ignore-scripts
npm test
```

## Repository Layout & Documentation

- `crates/elk-layout/`: crates.io facade crate re-exporting all plugins and JSON APIs
- `plugins/org.eclipse.elk.*`: 1:1 Rust ports of ELK plugins, plus `org.eclipse.elk.napi`, `org.eclipse.elk.wasm`, and `org.eclipse.elk.js`
- `scripts/`: build, parity, benchmark, and release automation scripts
- `tests/`: parity reports, validation docs, and benchmarks
- `external/`: pinned upstream submodules (`elk`, `elkjs`, `elk-models`) — read-only reference trees; do not modify files under `external/`

| Document | Purpose |
|---|---|
| [`CHANGELOG.md`](CHANGELOG.md) | User-facing release history |
| [`VERSIONING.md`](VERSIONING.md) | Versioning, branching, submodule pinning, and publishing policy |
| [`TESTING.md`](TESTING.md) | Environment setup, verification gates, and release checklist |
| [`tests/upgrade_0_12_2.md`](tests/upgrade_0_12_2.md) | `0.12.3` (ELK `0.12.2`) porting, parity, and performance report |
| [`tests/PARITY.md`](tests/PARITY.md) | Parity verification architecture and rules |

## License

Eclipse Public License 2.0 (`EPL-2.0 OR GPL-3.0-or-later`). This Source Code may also be made available under GPL-3.0-or-later when the conditions for secondary licensing set forth in EPL-2.0 are satisfied, matching Java ELK 0.12.2. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).
