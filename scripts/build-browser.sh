#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname -- "${BASH_SOURCE[0]}")/.."

target_dir="${ZAK_RADIO_BROWSER_TARGET_DIR:-${CARGO_TARGET_DIR:-$PWD/browser/target}}"
export PATH="$PWD/target/browser-tools/bin:$PATH"
bindgen_version="$(sed -n 's/^wasm-bindgen = "=\([^"]*\)"/\1/p' browser/Cargo.toml)"
if [[ "${1:-}" == --setup ]]; then
  rustup target add wasm32-unknown-unknown
  if [[ "$(wasm-bindgen --version 2>/dev/null || true)" != "wasm-bindgen $bindgen_version" ]]; then
    cargo install --locked --root "$PWD/target/browser-tools" wasm-bindgen-cli --version "=$bindgen_version"
  fi
fi
if [[ "$(wasm-bindgen --version 2>/dev/null || true)" != "wasm-bindgen $bindgen_version" ]]; then
  echo "Run npm run setup to install wasm-bindgen $bindgen_version for this checkout." >&2
  exit 1
fi
[[ -x node_modules/.bin/wasm-opt ]] || {
  echo "Run npm ci to install the WebAssembly optimizer." >&2
  exit 1
}
# Keep local paths out of public Wasm diagnostics and release identities.
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS:-} --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$PWD=/zak-radio"
cargo build --locked --release --manifest-path browser/Cargo.toml \
  --target-dir "$target_dir" --target wasm32-unknown-unknown

scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
wasm-bindgen --remove-name-section --remove-producers-section --target web \
  --no-typescript --out-dir "$scratch" --out-name radio \
  "$target_dir/wasm32-unknown-unknown/release/zak_radio_browser.wasm"
node_modules/.bin/wasm-opt -Oz "$scratch/radio_bg.wasm" -o "$scratch/radio_bg.wasm"
for asset in "$scratch"/radio{.js,_bg.wasm}; do
  gzip -9 -n -c "$asset" >"$asset.gz"
  node -e 'const fs=require("node:fs"), z=require("node:zlib");
    fs.writeFileSync(process.argv[1]+".br", z.brotliCompressSync(fs.readFileSync(process.argv[1])))' "$asset"
done
install -d static/wasm
install -m 0644 "$scratch"/radio* static/wasm/
