# `accelerate` and the adaptive execution planner

```
let c = accelerate { a @ b }                 // planner chooses
let d = accelerate(parallel) { xs.map(f) }   // explicit backend
```

Run any program with `nova run file.njs --explain-acceleration` (or
`nova explain acceleration file.njs`) to get a report like:

```
== NovaJS acceleration report ==
hardware: cpu: Intel Xeon @ 2.30GHz | 2 logical cores | simd: AVX2+FMA | gpu: no GPU detected
calibration: elementwise: cpu 3.36 ns/elem, simd 3.20, parallel 2.44 (+7.0 µs dispatch); matmul: cpu 11.7 GFLOP/s, simd 42.4, parallel 57.7 ...
#   op      operands               mode  backend   calls  avg time  estimates (cpu / simd / parallel / gpu) and reason
4   matmul  [512, 512]@[512, 512]  auto  parallel      1     9.9ms  33.5ms / 10.9ms / 4.8ms / n/a(unavailable); auto: lowest estimated time (model)
```

## What is accelerated

Inside an `accelerate` block: tensor `+ - * /` (with broadcasting),
`@`/`matmul`, reductions (`sum`, `mean`, `max`, `min`), activations
(`relu`, `sigmoid`, `tanh`, `exp`, `sqrt`, `abs`), `tensor.map(f)`, and
`array.map(f)` over `int[]` / `float64[]`. Outside a block everything runs
on the sequential path.

## Backends

| backend | implementation |
|---|---|
| cpu | single-threaded portable Rust kernels |
| simd | single-threaded AVX2/FMA kernels chosen at run time (`kernels.rs`); register-tiled 4×8 matmul micro-kernel with K-blocking |
| parallel | rayon work-stealing pool; each chunk runs the SIMD kernel |
| cuda | CUDA backend (driver/cuBLAS/NVRTC loaded at run time); **untested on hardware** — see `docs/GPU.md` |
| gpux | external accelerator adapter (`NOVA_GPUX_LIB`); no GPUX adapter exists yet |
| gpu | any available device; panics with each device's reason when none is usable |

## Decision procedure

1. Explicit modes are honoured (simd falls back to cpu without AVX2).
2. `auto`: estimate each available backend's time with the calibrated cost
   model; replace the estimate with measured history when ≥2 samples exist
   for (operation, ⌊log₂ work⌋, backend); pick the minimum.
3. Closures: the first 256 elements run sequentially to measure cost per
   element, then the rest is planned.
4. Only closures the compiler proves **pure** may run in parallel.

Calibration and history live in `~/.cache/novajs/planner-<cpu>.txt`
(`NOVA_CACHE_DIR` overrides; `NOVA_RECALIBRATE=1` re-measures;
`NOVA_PLANNER_NO_HISTORY=1` disables history for ablation).

## Evaluation

See `research/results/v02_three_runs.md`: over three runs the planner is
1.09–1.24× the per-operation oracle (geometric mean), against 1.39–1.44× for
a static threshold rule. Use `--explain-plan` (or `nova trace`) to see every
decision with all estimates.

## GPU and GPUX status

Devices are planner candidates with a transfer- and residency-aware cost
term, calibrated at first use. The CUDA backend exists but has never run on a
GPU; GPUX integration is limited to an adapter ABI because the GPUX source was
unavailable. Details, environment variables and test scripts: `docs/GPU.md`.
