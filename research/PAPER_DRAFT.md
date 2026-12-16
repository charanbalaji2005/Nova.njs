# Adaptive CPU Backend Selection Inside a Compiled Language: A First Evaluation of NovaJS `accelerate`

*Draft. All numbers come from `research/analyze.py` on the machine described below; re-run it to reproduce. GPU experiments were not possible (see Limitations).*

## 1. Question

Can a compiled general-purpose language choose a good execution backend for numeric operations (sequential, SIMD, multicore) **at run time, per operation**, from a cheap deterministic cost model refined by measured history, and how close does that get to the best backend chosen in hindsight?

## 2. System

`accelerate { ... }` marks a region. Inside it, every tensor operation and every `map` over a numeric array asks the planner (`crates/nova-runtime/src/planner.rs`) for a backend:

1. **Calibration.** On first use the runtime measures this machine: per-element cost of an elementwise op (including first-touch page faults of a fresh output buffer), reduction cost, matmul GFLOP/s for each backend, and the fixed cost of entering a parallel region. Results are cached on disk per CPU model (≈15 ms when measured).
2. **Cost model.** Estimated time per backend = fixed overhead + work units × measured unit cost (elementwise elements, reduction elements, 2mkn FLOPs for matmul). For closures (`map`), the first 256 elements run sequentially to measure the closure's per-element cost; the rest is planned from that sample.
3. **History.** After each planned operation the measured time per work unit updates an exponential moving average keyed by (operation, ⌊log₂ work⌋, backend). With ≥2 samples the history replaces the model estimate for that backend. History persists across runs.
4. **Safety.** The compiler's effect analysis allows only pure closures to run in parallel. A request for `parallel`/`simd` on an impure closure is a compile error; `auto` keeps it sequential.

No GPU backend exists in this version; the model contains a documented GPU term (PCIe transfer + launch + compute) that is never selected.

## 3. Method

Workload (`research/planner_eval.njs`): matmul n ∈ {8 … 768}, elementwise add and sum over n ∈ {10³ … 4·10⁶}, a cheap map (`x*2+1`) and an expensive map (40 iterations of `sin`/`sqrt`) over n ∈ {10² … 10⁶}. Each (operation, size) is timed under `cpu`, `simd`, `parallel` and `auto`, median of 5 repetitions, all in the same process.

Policies: **oracle** = fastest explicit backend for that (op, size); **cpu-only**, **simd-only**, **parallel-only**; **static** = parallel if matmul n ≥ 128 or elementwise n ≥ 10⁵, else cpu; **planner** = measured `auto` time, which includes planner overhead and, on its first call, calibration.

Conditions: *model* (history disabled, `NOVA_PLANNER_NO_HISTORY=1`), *history-cold* (history learned within the run), *history-warm* (second run reusing persisted history).

Machine: 2-vCPU Intel Xeon @ 2.30 GHz (AVX2+FMA; AVX-512 present but unused), Linux, LLVM 18. A shared cloud VM, so timings have visible noise.

## 4. Results

Ratio = policy time / oracle time; geometric mean over 32 (op, size) points.

| condition | policy | geomean | within 10% of oracle | worst |
|---|---|---|---|---|
| model | cpu-only | 2.37 | 14% | 15.49 |
| model | simd-only | 1.37 | 41% | 2.52 |
| model | parallel-only | 1.22 | 76% | 8.17 |
| model | static threshold | 1.37 | 55% | 5.05 |
| model | **planner** | 1.23 | 45% | 3.59 |
| history-cold | **planner** | 1.19 | 52% | 2.75 |
| history-warm | **planner** | **1.11** | 62% | 2.21 |

Observations:

* The planner beats every fixed policy on geometric mean once history exists (1.11 vs 1.22 for the best fixed policy), and its worst case (2.21) is far smaller than always-parallel (8.17) or the static rule (5.05).
* Always-parallel is a strong baseline on this 2-core machine because the parallel kernels also use the AVX2 inner kernel, so "parallel" is rarely much worse than "simd" except for very small inputs, where its dispatch overhead dominates (worst case 8.17×).
* History matters: geometric-mean regret falls from 23% (model only) to 11% (warm). The model's main error is in memory-bound elementwise operations, where bandwidth on a shared VM differs from calibration.
* Break-even sizes where parallel first beats sequential: add 10⁵ elements, sum 10³, cheap map 10³, expensive map 10², matmul n = 8 (because the parallel path also uses SIMD).

Worst planner cases in the warm run (ratio): cheap map at n = 10⁴ (2.21; the sampling prefix plus a wrong parallel decision on a ~45 µs operation), sum at n = 10³ (1.87; ~0.5 µs fixed planner overhead on a 0.5 µs operation), matmul n = 256 (1.78; noise between repetitions or a wrong history estimate — not yet diagnosed).

## 5. Limitations and threats to validity

* **No GPU.** The central motivation (CPU vs GPU, transfer costs, reuse-aware kernel tuning) could not be tested: the development machine has no GPU and NovaJS has no GPU code generator yet. The GPUX integration is blocked until its repository is available for inspection.
* **Two cores only.** The parallel/sequential trade-off is much sharper on many-core machines; results may not transfer.
* **Noise.** A shared cloud VM; 5 repetitions per point. Confidence intervals are not reported yet.
* **Planner overhead.** A mutex-protected global state and decision log cost ~0.5 µs per operation, which dominates sub-microsecond operations. A lock-free fast path for tiny operations is an obvious improvement.
* **Workload breadth.** Only four operation kinds; no fused operations, no data-layout changes.
* **Related work not yet reviewed.** Runtime backend selection has a long history (e.g. autotuning systems, heterogeneous schedulers such as StarPU, Qilin, and adaptive libraries). **No novelty claim is made** until that review is done.

## 6. Next experiments

1. Repeat on an 8+ core machine and a GPU machine (after a CUDA backend exists).
2. Add a reuse-aware term: amortise one-off costs (kernel compilation/tuning) over the expected number of executions, learned from call-site history.
3. Ablate sampling for closures; compare against a learned regressor only where data suffices.
4. Report bootstrap confidence intervals.
