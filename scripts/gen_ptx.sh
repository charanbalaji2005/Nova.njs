#!/usr/bin/env bash
# Regenerate the embedded PTX from crates/nova-runtime/kernels/nova_kernels.cu
# with clang's NVPTX backend (no CUDA toolkit required). sm_75 PTX is JIT-compiled
# by the driver for newer GPUs (e.g. sm_89 RTX 40xx).
set -e
cd "$(dirname "$0")/../crates/nova-runtime/kernels"
${CLANG:-clang} -x cuda --cuda-device-only -nocudainc -nocudalib --cuda-gpu-arch=sm_75 -O3 -S nova_kernels.cu -o nova_kernels.ptx
echo "wrote $(pwd)/nova_kernels.ptx ($(grep -c '^.visible .entry' nova_kernels.ptx) kernels)"
