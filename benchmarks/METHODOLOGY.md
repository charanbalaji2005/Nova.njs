# Benchmark methodology

Run: `python3 benchmarks/run.py` (env `RUNS`, `SLOW_RUNS`; optional benchmark
names as arguments). Output: `results/results.{csv,json}`, `results/RESULTS.md`,
`results/chart.png`. Requires the tools you want compared on `PATH`; missing
ones are skipped.

* **Same algorithm everywhere.** Each benchmark is written once per language
  with the same algorithm, input sizes, data types (64-bit integers,
  float64) and pseudo-random generator. Every program prints a checksum; the
  harness marks any output that differs from the reference (✗).
* **Build settings.** NovaJS `nova build --release --native-cpu` (-O3, host
  CPU); C `gcc -O2 -march=native`; Rust `rustc -C opt-level=3 -C
  target-cpu=native`; Go `go build`; Node and Bun run the `.js` file; Python
  runs the `.py` file. `nova-wrap` is NovaJS with `--overflow=wrap`, to show
  the cost of overflow checking.
* **Measurement.** One warm-up run, then `RUNS` (default 5; Python
  `SLOW_RUNS`, default 2) timed runs. Wall-clock time of the whole process
  (start-up included) via `time.perf_counter`; peak RSS via `wait4`. Reported:
  median, mean, standard deviation, variance, p95, p99, min. With 5 runs,
  p95/p99 equal the maximum — treat them as "worst of 5".
* **Cold vs warm.** `hello` measures cold start. Others report steady
  repeated runs of fresh processes (warm OS caches), which includes runtime
  start-up for Node/Bun/Python.
* **Library vs language.** `sort`, `hashmap`, `strings`, `json` mostly measure
  each language's standard library (e.g. C's `qsort` with a comparator call
  vs Rust's `sort_unstable`, which NovaJS's runtime also uses). `fib`,
  `sum_loop`, `sieve`, `matmul_naive` measure generated code.
* **Accelerated workloads.** `tensor_matmul` compares NovaJS `accelerate`
  (CPU backends) against NumPy (OpenBLAS, multithreaded) and a naive C
  loop. No GPU comparisons were possible: the benchmark machine has no GPU
  and NovaJS has no GPU backend.
* **Not measured:** energy (no reliable instrumentation), GPU utilisation,
  HTTP throughput (no load generator in the environment), compile time of
  large programs.
* **Machine noise.** Results were produced on a shared 2-vCPU cloud VM;
  expect ±10% run-to-run variation. Re-run on your hardware before quoting.
