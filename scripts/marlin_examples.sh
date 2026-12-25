#!/usr/bin/env bash
# rSVsim: run Marlin's verilog example tests against the rSVsim fork.
#
# The examples carry GPL-3 headers, so they are not copied into the crates.
# This script copies marlin-main/examples/verilog-project to a temp folder,
# renames `marlin::` to `rsvsim::`, points it at crates/rsvsim and runs
# `cargo test`. The Marlin tree is only read. Needs a native Verilator on PATH.
#
# Usage: bash scripts/marlin_examples.sh [extra cargo test args]
# MARLIN=/path/to/marlin (a checkout of https://github.com/ethanuppal/marlin,
# version 0.21.1) when it isn't next to this folder as ../marlin-main.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${MARLIN:-$ROOT/../marlin-main}/examples/verilog-project"
WORK="${TMPDIR:-/tmp}/rsvsim-marlin-examples"
[ -d "$SRC" ] || { echo "not found: $SRC (set MARLIN=/path/to/marlin)" >&2; exit 1; }
command -v verilator_bin >/dev/null || command -v verilator >/dev/null \
  || { echo "verilator_bin not on PATH" >&2; exit 1; }

rm -rf "$WORK/verilog-project"
mkdir -p "$WORK"
rsync -a --exclude 'artifacts*' --exclude '*.vcd' --exclude '*.fst' \
  "$SRC/" "$WORK/verilog-project/"
cd "$WORK/verilog-project"
cat > Cargo.toml <<EOF
[package]
name = "example-verilog-project"
version = "0.0.0"
edition = "2024"
publish = false

[[bin]]
name = "tutorial"
path = "src/tutorial.rs"

[dependencies]
snafu = { version = "0.8.5", default-features = false, features = ["std"] }
rsvsim = { path = "$ROOT/crates/rsvsim", features = ["verilog"] }

[workspace]
EOF
grep -rl 'marlin' src tests | while read -r f; do
  sed -i.bak 's/marlin::/rsvsim::/g' "$f" && rm -f "$f.bak"
done
if grep -rn 'marlin' src tests; then
  echo "marlin references left (see above)" >&2; exit 1
fi

if command -v brew >/dev/null && [ -d "$(brew --prefix lz4 2>/dev/null)" ]; then
  export LZ4_INCLUDE_PATH="$(brew --prefix lz4)/include"
  export LZ4_LIBRARY_PATH="$(brew --prefix lz4)/lib"
fi
export CARGO_TARGET_DIR="$WORK/target"
echo "Verilator: $(verilator_bin --version 2>/dev/null || verilator --version)"
cargo test --no-fail-fast "$@"
cargo run -q --bin tutorial
