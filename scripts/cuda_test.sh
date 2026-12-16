#!/usr/bin/env bash
# CUDA backend tests. Requires an NVIDIA GPU + driver; otherwise prints
# SKIPPED and exits 0 (skipped tests are never reported as passed).
#   1. kernel logic on the CPU thread-model emulation (always runs)
#   2. language-level results on the GPU vs the CPU (embedded PTX path)
#   3. the same with NVRTC-compiled kernels (if libnvrtc is installed)
#   4. the same with the tiled matmul kernel instead of cuBLAS
#   5. a small GPU vs CPU timing table (informational)
set -u
NOVA=${NOVA:-$(pwd)/target/release/nova}
scripts/cuda_kernel_logic_test.sh || exit 1
printf 'println(device.available("cuda"))\n' > /tmp/nova_cuda_probe.njs
if [ "$($NOVA run /tmp/nova_cuda_probe.njs 2>/dev/null)" != "true" ]; then
  echo "SKIPPED: CUDA device tests (no usable NVIDIA GPU: $($NOVA gpu info 2>&1 | grep -m1 CUDA))"
  exit 0
fi
$NOVA gpu info
fail=0
run_case() { # label env...
  local label=$1; shift
  out=$(env "$@" $NOVA run tests/devices/cuda_contract.njs 2>&1 | grep -v '^device:')
  if [ "$out" == "$(cat tests/devices/cuda_contract.expected)" ]; then echo "PASS: $label"; else echo "FAIL: $label"; diff <(echo "$out") tests/devices/cuda_contract.expected; fail=1; fi
}
run_case "CUDA results match CPU (embedded PTX, cuBLAS)" NOVA_CUDA=1
if ldconfig -p 2>/dev/null | grep -q libnvrtc; then run_case "CUDA results match CPU (NVRTC kernels)" NOVA_CUDA_NVRTC=1; else echo "SKIPPED: NVRTC path (libnvrtc not installed)"; fi
run_case "CUDA results match CPU (tiled matmul kernel, no cuBLAS)" NOVA_CUBLAS=0
cat > /tmp/nova_cuda_bench.njs <<'NJS'
for n in [256, 1024, 2048] {
    let a = tensor.random(n, n)
    let b = tensor.random(n, n)
    let t0 = time.now()
    let c1 = accelerate(cpu) { a.matmul(b) }
    let t1 = time.now()
    let c2 = accelerate(parallel) { a.matmul(b) }
    let t2 = time.now()
    let c3 = accelerate(cuda) { a.matmul(b) }
    let t3 = time.now()
    let g = device.cuda(0)
    let ad = a.to(g)
    let bd = b.to(g)
    let t4 = time.now()
    let c4 = ad.matmul(bd)
    let t5 = time.now()
    println("matmul", n, "cpu", (t1 - t0) / 1000000, "ms  parallel", (t2 - t1) / 1000000, "ms  cuda(incl. transfers)", (t3 - t2) / 1000000, "ms  cuda(resident)", (t5 - t4) / 1000000, "ms  max|diff|", (c3 - c2).abs().max())
}
NJS
echo "timings (float64; informational, single run):"
$NOVA run /tmp/nova_cuda_bench.njs || fail=1
exit $fail
