#!/usr/bin/env bash
# Build the runtime as LLVM bitcode for `nova build --lto`. clang must be at
# least as new as rustc's LLVM (`rustc -vV`), otherwise it cannot read the
# bitcode; `nova build --lto` checks this and explains a mismatch.
set -e
cd "$(dirname "$0")/.."
RUSTFLAGS="-C linker-plugin-lto -C embed-bitcode=yes" cargo build --release -p nova-runtime --target-dir target/lto
cp target/lto/release/libnova_runtime.a target/release/libnova_runtime_lto.a
echo "wrote target/release/libnova_runtime_lto.a"
