#!/usr/bin/env bash
# Checks the CUDA kernels' logic (indexing, tiling, barriers, reductions) by
# compiling nova_kernels.cu for the CPU with an emulation of the CUDA thread
# model. This is NOT a GPU test.
set -e
cd "$(dirname "$0")/.."
${CXX:-g++} -std=c++17 -O1 -pthread -Itests/cuda tests/cuda/kernel_logic_test.cpp -o /tmp/nova_kernel_logic_test
/tmp/nova_kernel_logic_test
