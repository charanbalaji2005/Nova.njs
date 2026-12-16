# NovaJS: A Compiled Language with Explainable Adaptive Acceleration — Design, Implementation and an Honest First Evaluation

*IEEE-style manuscript, draft v0.2 (2026-12-17). Every number in this paper was measured
with the scripts named in the text, on the machine in Section VII-A. No GPU was
available; GPU-related claims are limited to what was tested without one. References were
written from memory without database access and must be verified before submission.*

---

**Abstract** — NovaJS is a statically typed language with JavaScript-like syntax and
Go-like concurrency that compiles through LLVM to native code and WebAssembly. Its
distinguishing construct, `accelerate { … }`, delegates the choice of execution backend
for tensor and array operations to a run-time planner that combines a per-machine
calibrated cost model, measured history and, for accelerators, an explicit host–device
transfer term with data residency. The planner records every decision with its estimates
and reasons. We describe the language, compiler, a mark-sweep collector with precise heap
and conservative stack scanning, a WebAssembly target, a package manager with verified
and sandboxed extraction, DWARF/DAP debugging, a CUDA backend loaded at run time and an
adapter ABI for external accelerator runtimes. On a 2-vCPU machine, the planner's
per-operation time is 1.09–1.24× that of the best backend chosen in hindsight (geometric
mean over 32 operation/size points, three runs), compared with 1.39–1.44× for a static
threshold rule and 1.21–1.29× for always running in parallel. Garbage collection costs
1.48–1.87× on allocation-heavy benchmarks relative to a never-freeing allocator and has
no measurable cost on compute-bound ones. Profile-guided optimisation gave no speed-up.
The CUDA backend could not be executed on a GPU; we report precisely what was and was
not validated.

**Index Terms** — programming languages, compilers, LLVM, garbage collection, heterogeneous
computing, cost models, WebAssembly, package management.

---

## I. Introduction

Developers who write data-parallel code in general-purpose languages face a recurring
choice: run an operation sequentially, vectorised, across cores, or on an accelerator. The
best choice depends on operation size, the machine, whether data already resides on the
device, and the cost of moving it. Libraries usually hard-code thresholds; frameworks
expose explicit device placement. NovaJS makes this choice a language-level, explainable
run-time decision: the programmer marks a region with `accelerate`, may constrain it
(`accelerate(parallel)`, `accelerate(device: "cuda")`), and can always ask *why* a
backend was chosen (`--explain-plan`).

This paper's contributions are engineering ones, stated with their limits:

1. A complete, tested implementation of a compiled language (front end, typed HIR,
   LLVM code generation for x86-64 and wasm32, runtime, tooling).
2. An explainable planner whose candidate set includes CPU backends and accelerators,
   with a transfer- and residency-aware device term calibrated at first use.
3. Integration of a tracing collector, package manager, debugger and WebAssembly target
   into the same toolchain, each with automated tests.
4. An evaluation that reports negative and non-reproducing results alongside positive
   ones.

We make **no novelty claim** for adaptive backend selection as such; related systems are
discussed in Section IX.

## II. Language Overview

NovaJS programs consist of functions, structs with methods, interfaces (structural,
statically checked, dispatched through vtables), C-like enums, generics (monomorphised,
with bounds), closures with by-reference capture, optionals with flow narrowing, and
Go-style `(T, error)` results. Integer arithmetic is overflow-checked by default.
Concurrency uses `spawn`, structured `group` blocks, typed channels and `async`/`await`.
Resource lifetimes can be made deterministic with `using x = e { … }`, which calls
`close()`/`dispose()` on exit. `export func` exposes functions to JavaScript on the
WebAssembly target. The full grammar is given in the repository's `SPECIFICATION.md`.

## III. Compiler

The pipeline is: Unicode lexer with Go-style automatic semicolons → error-recovering
recursive-descent/precedence parser → type checker with local inference → typed HIR →
HIR passes (global-to-local promotion, statement locations for debug info) → textual LLVM
IR → clang. Strings, arrays, maps, channels and tensors are runtime objects behind a C ABI
(`nova-llvm/src/runtime_abi.rs`); a unit test checks that every declared runtime symbol
exists. The code generator emits TBAA metadata separating array headers from elements,
inlines the array-append fast path, and inserts GC safepoint polls at calls and loop
back-edges (omitted in call-free loops). With `--debug`, it emits DWARF line tables,
subprograms, variables (with `DW_OP_deref` for heap-boxed captures) and composite types.
The effect analysis that marks closures pure gates parallel execution: requesting
`parallel` for an impure closure is a compile-time error.

For wasm32 the same IR generator is used with a freestanding C runtime; features that
need threads, blocking, the file system or sockets are rejected at compile time with
diagnostics. JavaScript bindings and TypeScript declarations are generated from exported
signatures.

## IV. Runtime and Memory Management

The runtime is a Rust static library. The collector (`gc.rs`) is non-moving mark-sweep
over 256 KiB chunks with size classes and thread-local allocation caches. Runtime objects
(maps, channels, futures, tensors) carry trace functions; arrays record whether elements
are pointers; compiler-generated objects and thread stacks/registers are scanned
conservatively. Collection is stop-the-world: a global flag is polled at safepoints, and
blocking operations execute in safe regions. Closures handed to other threads are pinned;
globals are registered as roots; parallel kernels inhibit collection. Tensor storage is
accounted as external memory so that large numeric workloads trigger collections.

Because roots are scanned conservatively and no sanitiser or fuzzing campaign has
targeted the collector, **we do not claim memory safety**.

Tasks are 1:1 OS threads; channels use condition variables with bounded spinning.

## V. The Planner

### A. Candidates and calibration

For each operation inside `accelerate`, the planner estimates the time of: sequential,
AVX2/FMA SIMD, multicore (work-stealing) and, when available, CUDA and an external
adapter. CPU backends are calibrated with micro-benchmarks cached per CPU model.
Devices are calibrated once per process, on first consideration, by measuring host–device
transfer bandwidth, kernel launch latency, element-wise throughput and 512³ `dgemm`
throughput; a device whose calibration produces wrong results is excluded.

### B. Cost model

For CPU backends: fixed overhead + work units × calibrated unit cost (elements, or 2mkn
flops for matrix multiplication). For a device *d*:

  T_d = L_d + (B_in·[inputs not resident on d] + B_out) / BW_d + W / R_d

where L_d is launch latency, BW_d transfer bandwidth, W the work and R_d the device's
rate for that operation class. Results are copied back eagerly (B_out is always paid);
inputs moved with `t.to(device)` are resident and skip B_in. When inputs are resident on
a device, CPU candidates are charged the download instead. Operations below 2^16 units
never initialise a device. A measured-history term (exponential moving average per
operation, size bucket and backend) replaces the model once two samples exist.

### C. Explicit requests and failure semantics

Explicit modes are contracts: `accelerate(device: "cuda")` fails with the driver's reason
if no device is usable; an operation without a device kernel runs on the CPU and is
reported as such. In auto mode a device error falls back to the CPU with a warning. Every
decision is logged with all estimates, the source of each estimate (model or history) and
a reason string.

## VI. Toolchain Components

**CUDA.** The driver API, cuBLAS and NVRTC are loaded with `dlopen`, so NovaJS builds and
runs without a CUDA toolkit. Kernels (element-wise, scalar, relu/sqrt/abs, partial
reductions, 16×16 tiled matmul, transpose) are written once in a CUDA subset and compiled
(a) by clang's NVPTX backend into embedded sm_75 PTX, (b) by NVRTC at run time if the
driver rejects that PTX, and (c) by a host C++ compiler against an emulation of the CUDA
thread model (pthreads with per-block barriers) to test their logic.

**Accelerator adapter.** A versioned C ABI (`nova_accel_adapter.h`) lets an external
runtime provide buffers and the same operations. It was designed as the integration point
for the GPUX project, whose source was not accessible during this work.

**NovaPM.** Manifests and lock files in TOML; registry, git and path dependencies;
a fixpoint resolver choosing the highest version satisfying all requirements; sha256
verification against both the registry index and the lock file; extraction that rejects
absolute paths, parent references, links and devices and enforces size limits;
install scripts are never executed; a self-hosted REST registry with hashed tokens,
ownership and immutable versions.

**Debugging.** gdb/lldb with NovaJS pretty-printers; a Debug Adapter Protocol server
over gdb/MI used by the VS Code extension.

## VII. Evaluation

### A. Setup

Shared cloud VM, 2 vCPUs (Intel Xeon @ 2.30 GHz, AVX2+FMA), Linux 6.18, LLVM/clang 18,
rustc 1.97 (LLVM 22), Go 1.24, Node 22, Bun 1.4, Python 3.13 with NumPy. **No GPU.**
Timings include process start-up; medians of 5 runs (3 for Python) unless stated.
Inter-session variation of the VM is large (Section VIII), so comparisons are made only
within one table.

### B. Correctness

All tests below were run on this machine for the 0.2.0 release:

| Suite | Result |
|---|---|
| Language tests at -O0/-O2/-O3 (conformance, runtime panics, diagnostics, GC, debugger) | 57 passed, 3 skipped (need GPU or adapter) |
| Same, with GC stress (collection at every other allocation): conformance, runtime | 27/27 |
| Rust unit/ABI/kernel-equivalence/fuzz tests | 31/31 |
| wasm32 under Node.js vs native output | 19 identical, 0 different, 9 rejected at compile time, 3 GC-dependent |
| wasm32 in headless Chrome (exports, Unicode strings) | passed |
| NovaPM end-to-end (tampering, traversal, symlinks, scripts, ownership, semver, git/path) | 42/42 |
| DAP over gdb | 16/16 |
| Adapter contract with a reference CPU adapter (not GPUX) | 8/8 |
| CUDA kernel logic on thread-model emulation | 94/94 |
| CUDA on a GPU | **not run (no GPU)** |

### C. Planner quality

Workload: matrix multiplication (n = 8…768), element-wise addition and sum (10³…4·10⁶),
a cheap and an expensive closure `map` (10²…10⁶). Each (operation, size) is timed under
every explicit backend and under `auto`; the oracle is the fastest explicit backend for
that point. Three independent runs:

| policy (model condition unless noted) | run 1 | run 2 | run 3 |
|---|---|---|---|
| planner | 1.09 | 1.17 | 1.19 |
| always parallel | 1.29 | 1.21 | 1.23 |
| always SIMD | 1.20 | 1.31 | 1.17 |
| static threshold | 1.44 | 1.39 | 1.39 |
| planner, history learned in-run | 1.21 | 1.22 | 1.17 |
| planner, warm history | 1.24 | 1.23 | 1.18 |

The planner is consistently better than the static rule and slightly better than or
equal to the best fixed policy, but not always (run 3: always-SIMD 1.17 vs 1.19). Worst
cases (2.5–5×) occur on sub-millisecond operations, where planner overhead and a wrong
parallel decision dominate. An earlier single run (v0.1) showed warm history reducing the
ratio to 1.11; **this did not reproduce** in 0.2.0, so we do not claim that history helps.

The device term was exercised only with the reference adapter, whose calibration
correctly rated it slower than the CPU: with resident inputs, the planner still chose the
CPU for a 400³ matmul (adapter estimate 73.5 ms vs 2.5 ms measured on the parallel
backend). This shows the mechanism, not GPU performance.

### D. Cross-language performance

| benchmark | NovaJS | C | Rust | Go | Node | Bun | Python |
|---|---|---|---|---|---|---|---|
| fib(32) | 10.4 | 5.3 | 7.5 | 11.0 | 43.1 | 19.6 | 202.5 |
| 50M-iteration integer loop | 67.5 | 66.5 | 55.4 | 70.3 | 133.2 | 97.9 | 4193.3 |
| sieve to 2·10⁷ | 160.3 | 138.1 | 137.6 | 129.6 | 200.6 | 153.0 | 2700.8 |
| sort 2M int64 | 59.4 | 266.7 | 45.3 | 302.2 | 197.9 | 86.0 | 1151.1 |
| hash map 1M ops ×2 | 45.3 | – | 40.9 | 64.0 | 125.2 | 111.7 | 239.3 |
| naive 256³ matmul | 16.3 | 4.7 | 5.4 | 12.8 | 60.8 | 37.4 | 1476.9 |
| JSON 100k records | 149.3 | – | – | 86.4 | 92.1 | 57.3 | 248.9 |
| string building | 103.9 | – | 36.2 | 70.1 | 109.9 | 89.4 | 93.5 |
| channel, 1M messages | 430.8 | – | 32.7 | 57.1 | – | – | 1017.1 |
| 1024³ matmul (`accelerate` / naive C / NumPy) | 160.7 | 502.7 | – | – | – | – | 154.2 |

(ms, median of 5; C `qsort` and Go `sort.Slice` use comparators.) NovaJS matches C on the
integer loop (1.0×), is 1.16× C on the sieve, 1.3× Rust on sorting and 1.1× Rust on the hash
map; recursive calls (fib) are 2.0× C and 1.4× Rust but on par with Go. It is 3.5× slower than
C on naive indexed loops (bounds checks prevent vectorisation), 1.7× Go on JSON, 1.5× Go and
2.9× Rust on string building, and an order of magnitude slower than Go on channels, whose
timings are also bimodal on this VM (80–620 ms for the same binary).

### E. Cost of garbage collection

v0.1 (bump allocation, never freed) and v0.2 built and run alternately on the same machine,
median of 7: strings 1.48×, JSON 1.87×, fib 1.12×, tensor matmul 1.07×, channels 1.08×;
sieve, sort, hash map, integer loop and naive matmul 0.91–1.00×. In exchange, peak memory
becomes bounded: e.g. 34.5 MiB instead of 1530 MiB for a tensor-churn test, 12 MiB peak heap
after 3000 HTTP requests that allocated 60 MB.

### F. Profile-guided optimisation

`nova pgo` (instrumented build, training run, merged profile, -O3 rebuild) changed run time
by −4.5% to +1.9% across nine benchmarks — within noise. Most hot code is in the
precompiled runtime, which the profile does not cover; cross-language LTO, which could
address this, was not possible because rustc's LLVM (22) is newer than the available
clang (18).

## VIII. Limitations and Threats to Validity

* **No GPU.** The CUDA backend, NVRTC fallback and cuBLAS path are untested on hardware;
  float64-only kernels would in any case run at a small fraction of consumer GPUs' FP32
  rate. GPUX is not integrated.
* **Small, noisy machine.** Two vCPUs make the parallel/sequential trade-off mild; the VM's
  speed varied between sessions (cached calibration from an earlier session overestimated
  SIMD matmul throughput by ~3× at n = 1024 — calibration at small sizes misses cache
  effects).
* **Few repetitions**; no confidence intervals.
* **Single implementer and evaluator**; benchmarks written by the authors in each language.
* **Conservative GC** may retain garbage; not generational or concurrent; no GC on wasm32.

## IX. Related Work

Adaptive and heterogeneous scheduling has been studied extensively, e.g. StarPU's
performance-model-driven task scheduling [1], Qilin's adaptive CPU/GPU mapping [2], and
autotuning compilers and DSLs such as Halide [3] and TVM [4]. NovaJS's planner is simpler
than these: per-operation, greedy, with a hand-written model. The collector follows the
mark-sweep, conservative-root tradition of Boehm and Weiser [5]. The compiler builds on
LLVM [6]; the WebAssembly target follows the standard's linear-memory model [7]. Go's
goroutines and channels [8] inspired the concurrency model.

## X. Conclusion

NovaJS demonstrates that an explainable, calibrated planner can be integrated into a
compiled language's runtime alongside a collector, packages, debugging and multiple targets,
and that on a small machine it consistently beats a static rule. Whether the device term
pays off on real accelerators is the most important open question; the test scripts to
answer it on an NVIDIA GPU are included.

## References

*(Written from memory; verify before citing.)*

[1] C. Augonnet, S. Thibault, R. Namyst, P.-A. Wacrenier, "StarPU: A unified platform for
task scheduling on heterogeneous multicore architectures," *Concurrency and Computation:
Practice and Experience*, 2011.
[2] C.-K. Luk, S. Hong, H. Kim, "Qilin: Exploiting parallelism on heterogeneous
multiprocessors with adaptive mapping," *MICRO*, 2009.
[3] J. Ragan-Kelley et al., "Halide: A language and compiler for optimizing parallelism,
locality, and recomputation in image processing pipelines," *PLDI*, 2013.
[4] T. Chen et al., "TVM: An automated end-to-end optimizing compiler for deep learning,"
*OSDI*, 2018.
[5] H.-J. Boehm, M. Weiser, "Garbage collection in an uncooperative environment,"
*Software: Practice and Experience*, 1988.
[6] C. Lattner, V. Adve, "LLVM: A compilation framework for lifelong program analysis &
transformation," *CGO*, 2004.
[7] A. Haas et al., "Bringing the web up to speed with WebAssembly," *PLDI*, 2017.
[8] A. A. A. Donovan, B. W. Kernighan, *The Go Programming Language*, Addison-Wesley, 2015.
