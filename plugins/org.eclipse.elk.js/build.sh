#!/bin/bash
set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WASM_DIR="$SCRIPT_DIR/../org.eclipse.elk.wasm"
NAPI_DIR="$SCRIPT_DIR/../org.eclipse.elk.napi"
DIST_DIR="$SCRIPT_DIR/dist"

echo "=== elk-rs build ==="

# Clean
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR/wasm" "$DIST_DIR/wasm-node"

# 1. WASM build
echo "--- Building WASM ---"
if command -v wasm-pack >/dev/null 2>&1; then
  # Strip debug info only: stripping the symbols also removes the target_features section, and
  # without it wasm-bindgen writes glue without reference types, which
  # scripts/patch-wasm-glue.js does not patch (wasm-opt removes the names afterwards).
  (cd "$WASM_DIR" && CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=debuginfo RUSTFLAGS="-C target-feature=+simd128" wasm-pack build --target web --out-dir "$DIST_DIR/wasm" --release)
  (cd "$WASM_DIR" && CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=debuginfo RUSTFLAGS="-C target-feature=+simd128" wasm-pack build --target nodejs --out-dir "$DIST_DIR/wasm-node" --release)
  # wasm-pack generates .gitignore (containing "*") and package.json in the output dir.
  # Remove them so npm pack can include the WASM files.
  rm -f "$DIST_DIR/wasm/.gitignore" "$DIST_DIR/wasm/package.json"
  rm -f "$DIST_DIR/wasm-node/.gitignore" "$DIST_DIR/wasm-node/package.json"
  # Lets js/wasm-stack-guard.js replace the instance after a trap.
  node "$SCRIPT_DIR/scripts/patch-wasm-glue.js" "$DIST_DIR"
  echo "WASM build complete."
else
  echo "WARNING: wasm-pack not found. Skipping WASM build."
  echo "Install with: cargo install wasm-pack"
fi

# 2. Native addon build
echo "--- Building native addon ---"
# `napi` is @napi-rs/cli, pinned in mise.toml. Not `npx napi`: npx does not look on PATH and
# would fetch the unrelated npm package `napi`.
if command -v napi >/dev/null 2>&1 && [ -f "$NAPI_DIR/Cargo.toml" ]; then
  (cd "$NAPI_DIR" && CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_STRIP=symbols napi build --release --platform --output-dir "$DIST_DIR")
  # Copy to platform package directory for local dev/publish
  PLATFORM_DIR="$SCRIPT_DIR/npm"
  if [ -d "$PLATFORM_DIR" ]; then
    for f in "$DIST_DIR"/elk-layout.*.node; do
      [ -e "$f" ] || continue
      BASENAME=$(basename "$f" .node)
      TRIPLE=$(echo "$BASENAME" | sed 's/^elk-layout\.//')
      if [ -d "$PLATFORM_DIR/$TRIPLE" ]; then
        cp "$f" "$PLATFORM_DIR/$TRIPLE/"
        echo "Copied $BASENAME.node to npm/$TRIPLE/"
      fi
    done
  fi
  echo "Native addon build complete."
else
  echo "WARNING: napi (@napi-rs/cli) not found or napi crate missing. Skipping native build."
  echo "Install with: mise install (version pinned in mise.toml)"
fi

echo "=== Build complete ==="
echo "Output: $DIST_DIR/"
ls -la "$DIST_DIR/"
