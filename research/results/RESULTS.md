# Planner evaluation results

hardware: cpu: Intel(R) Xeon(R) Processor @ 2.30GHz | 2 logical cores | simd: AVX2+FMA, AVX-512F (detected, not used) | gpu: no NVIDIA driver found
calibration: elementwise: cpu 4.83 ns/elem, simd 3.88 ns/elem, parallel 2.48 ns/elem (+13.7 µs dispatch); matmul: cpu 11.64 GFLOP/s, simd 34.69 GFLOP/s, parallel 69.41 GFLOP/s; transcendental 3.6 ns/elem; sum: cpu 0.52, simd 0.13, parallel 0.10 ns/elem (measured now)

Ratio = policy time / oracle time (oracle = fastest explicit backend measured for that operation and size, in the same run). Lower is better; 1.00 is optimal.

| condition | policy | geomean ratio | within 10% of oracle | worst case |
|---|---|---|---|---|
| model | planner | 1.19 | 48% | 4.43 |
| model | cpu-only | 2.23 | 17% | 11.74 |
| model | simd-only | 1.17 | 66% | 1.92 |
| model | parallel-only | 1.23 | 59% | 6.96 |
| model | static | 1.39 | 45% | 4.42 |
| history-cold | planner | 1.17 | 62% | 6.36 |
| history-warm | planner | 1.18 | 59% | 2.68 |

Break-even size where `parallel` first beats `cpu` (from the warm run):

- add: 1000
- map_cheap: 100000
- map_heavy: 100
- matmul: 16
- sum: 1000

Per-size measurements: `results/eval_*.csv`; planner decisions of the warm run: `results/planner_report_warm.txt`.
