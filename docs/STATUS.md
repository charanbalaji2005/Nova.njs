# NovaJS implementation status

This file is the source of truth for what NovaJS can and cannot do today.
A feature is **Implemented** only when the code exists, automated tests pass
and the behaviour is documented. Everything else is listed as Experimental
or Not implemented, with the reason.

Legend: ✅ implemented and tested · 🧪 experimental (works, limited tests or
known gaps) · ❌ not implemented · ⛔ blocked by an external factor

Current totals (v0.2.0): 60 language test programs (16 conformance, 11 runtime, 21 diagnostics, 7 GC, 2 debugger, 3 device programs that need external hardware/libraries and are skipped by `nova test`), 6 output-checked examples, 31 Rust tests (unit, ABI, kernel equivalence, package-manager safety, 3 fuzzers), plus integration scripts:

| Script | What it checks | Last result on the development machine |
|---|---|---|
| `scripts/pm_test.sh` | NovaPM end to end against a local registry | 42/42 passed |
| `scripts/wasm_conformance.sh` | test programs on wasm32 under Node.js vs native output | 19 passed, 0 failed, 9 rejected at compile time (unsupported features), 3 GC-dependent (known limitation) |
| `scripts/wasm_browser_test.sh` | `--target=web` build in headless Chrome | passed (Chrome for Testing 158) |
| `scripts/accel_adapter_test.sh` | GPUX/adapter contract with a **reference CPU adapter (not GPUX)** | 8/8 passed |
| `scripts/cuda_kernel_logic_test.sh` | CUDA kernel logic on a CPU emulation of the thread model (**not a GPU test**) | 94/94 checks passed |
| `scripts/cuda_test.sh` | CUDA results vs CPU on a real GPU (PTX, NVRTC, tiled matmul) | **SKIPPED — no NVIDIA GPU available** |
| `scripts/gc_server_test.sh` | bounded heap under 3000 HTTP requests | passed |
| `tests/debugger/dap_test.py` | DAP server driving gdb | 16/16 checks passed |
| `scripts/http_test.sh` | HTTP server routes/middleware | 4/4 passed |

Test locations: `tests/conformance` (expected stdout in `.out`),
`tests/runtime` (panics, exit codes, stderr), `tests/errors` (compile-error
diagnostics), `cargo test` (unit tests in each crate). Run everything with
`cargo test --release && ./target/release/nova test tests`.

Platform: developed and tested on Linux x86-64 (Ubuntu 24.04, LLVM 18, 2-core
Xeon with AVX2, **no GPU**). Windows/macOS and WSL are expected to work wherever Rust and
clang are available, but **have not been tested**.

## Compiler

| Feature | Status | Source | Tests | Notes |
|---|---|---|---|---|
| Unicode lexer, numeric literals (hex/bin/oct/`_`/exp), escapes, template literals | ✅ | `nova-syntax/src/lexer.rs` | lexer unit tests, `08_strings` | |
| Automatic semicolons (Go-style newline rule, ignored inside `()`/`[]`) | ✅ | `lexer.rs` | `tests/parse.rs` | rule in SPECIFICATION.md §2 |
| Recursive-descent + precedence-climbing parser with error recovery | ✅ | `parser.rs` | `tests/parse.rs`, `tests/errors/syntax_error.njs`, fuzz test | reports several errors per file |
| Diagnostics with source snippet, caret, help/"did you mean" | ✅ | `source.rs`, checker | `tests/errors/*` (21 files) | |
| Name resolution, lexical scoping, shadowing rules | ✅ | `nova-sema/src/check*.rs` | conformance | |
| Static typing with local inference | ✅ | checker | all | function signatures need parameter types |
| Generic functions and structs (monomorphisation, bounds, inference incl. lambda args) | ✅ | `check.rs`, `check_call.rs` | `15_generics`, `10_interfaces`, `errors/generic_bound` | bounds: Comparable, Numeric, Integer, Float, Equatable, any, interfaces |
| Structs, default field values, methods (by-reference receivers) | ✅ | | `04_structs` | |
| Interfaces (structural, compile-time validated, embedding, dynamic dispatch via vtables) | ✅ | | `10_interfaces`, `errors/iface_missing` | |
| Enums (C-like) | ✅ | | `06_match_enum` | no payload-carrying variants yet |
| `match` (literals, ranges, enum variants, `\|`, guards, binding patterns, exhaustiveness) | ✅ | `check_call.rs` | `06_match_enum`, `errors/nonexhaustive` | |
| Optionals `T?`, `??`, `nil`, flow-sensitive narrowing after `!= nil` / early return | ✅ | | `07_errors_optionals` | narrowing works for plain variables, not fields |
| Errors: `error(...)`, `(T, error)` returns, destructuring | ✅ | | `07_errors_optionals` | no `?`-style propagation operator yet |
| Closures with by-reference captures (heap cells), per-iteration loop bindings | ✅ | | `03_closures` | C-style `for` loop variables are shared across iterations |
| `defer` (LIFO, Go argument-evaluation semantics) | ✅ | | `12_defer` | defers do not run on panic |
| Tuples, multiple assignment / swap | ✅ | | `02_functions`, `09_collections` | |
| Integer types int8..int64, uint8..uint64, float32/64, explicit conversions | ✅ | | `01_basics` | |
| Checked integer arithmetic (overflow, div-by-zero, MIN/-1 panic); `--overflow=wrap` | ✅ | `nova-llvm/src/lib.rs` | `tests/runtime/*overflow*` | |
| Array bounds checks | ✅ | | `runtime/bounds` | |
| Typed HIR (`nova inspect hir`) | ✅ | `nova-sema/src/hir.rs` | | |
| NovaJS-level optimisation passes | 🧪 | `nova-sema/src/opt.rs`, `nova-llvm` | full suite at -O0/-O2/-O3 | global→local promotion; inline array-push fast path; TBAA. No own SSA IR: SSA comes from LLVM (`mem2reg`), and constant folding, inlining, LICM, unrolling and vectorisation are LLVM's |
| LLVM native code generation, -O0..-O3/-Os/-Oz | ✅ | `nova-llvm` | test suite runs at -O0, -O2, -O3 | emits textual IR, compiled with clang |
| Type-based alias metadata (TBAA) for array headers vs elements | ✅ | `nova-llvm/src/lib.rs` | perf only | |
| Optimisation report (`nova explain optimization`) | ✅ | `nova-cli/src/commands.rs` | manual | LLVM remarks mapped to NovaJS function names |
| Bounds-check elimination in loops / NovaJS-level vectorisation | ❌ | | | inner loops with indexing do not vectorise: `matmul_naive` is ~3× slower than C |
| Cranelift backend / JIT | ❌ | | | |
| WebAssembly (wasm32, JavaScript host): `--target=wasm32\|web`, `export func`, JS + TypeScript bindings, browser example, `nova run --target=wasm`, `nova serve --wasm` | ✅ | `nova-cli/src/wasm.rs`, `assets/nova_rt_wasm.c` | `wasm_conformance.sh`, `wasm_browser_test.sh`, `tsc --strict` on generated `.d.ts` (manual) | freestanding C runtime; **no GC on wasm32** (bump allocation); threads, channels, async, `time.sleep`, `fs`, `http`, tensors are rejected at compile time |
| WASI target (`wasm32-wasip1`) | ❌ | | | not implemented: no WASI sysroot in the development environment; float formatting relies on the JS host |
| WebGPU | ❌ | | | not implemented |
| Debug info (DWARF: lines, functions, locals, struct/array/string/optional types) — `nova build --debug` / `-g` | ✅ | `nova-llvm/src/debuginfo.rs` | `tests/debugger/*`, `dap_test.py` | gdb pretty-printers shipped (`nova-gdb.py`); source maps for wasm not implemented |
| Content-addressed build cache | ✅ | `driver.rs` | | keyed on IR, options, runtime |
| Incremental / parallel module compilation | ❌ | | | whole program compiled each time (fast for current sizes) |
| Multi-file programs (`import "./x.njs"`) | 🧪 | `driver.rs` | manual | flat namespace; no module privacy |
| NovaPM: `nova.toml`, `nova.lock` (sha256), semver, registry/git/path deps, `add/remove/install/update/lock/tree/search/vendor/package/publish/login/audit`, self-hosted REST registry | ✅ | `nova-cli/src/pm.rs`, `pmcmd.rs`, `registry.rs` | `pm_test.sh` (42 checks), 5 unit tests | safe extraction (no `..`, absolute paths, links, devices; size/count limits); package scripts are **never** executed. Limitations: packages share the importer's namespace; resolver picks one version per name (no backtracking); registry speaks plain HTTP (put TLS in front) |

## Runtime and standard library

| Feature | Status | Source | Tests | Notes |
|---|---|---|---|---|
| Native runtime in Rust (static library, C ABI) | ✅ | `crates/nova-runtime` | ABI consistency unit test | |
| Strings (UTF-8, methods, templates, comparison) | ✅ | `string.rs` | `08_strings` | `len(s)` counts bytes |
| Arrays (push/pop/slice/map/filter/reduce/sort/...) | ✅ | `array.rs`, `builtins.rs` | `09_collections` | |
| Maps (int/string/bool/enum keys, insertion-ordered) | ✅ | `map.rs` | `09_collections` | |
| JSON encoding (`json.encode`, `res.json`) | ✅ | `helpers.rs` | `14_json_fs_os` | decoding not implemented |
| fs (read/write/exists), os (args/env/exit), time, random (seedable xoshiro256**) | ✅ | `os.rs` | `14_json_fs_os` | |
| math module | ✅ | | `02_functions`, `10_interfaces` | |
| Garbage collection: non-moving mark-sweep, precise for heap objects, conservative for stacks/registers; stop-the-world with safepoints at calls and loop back-edges; `runtime.gc.collect()`, `runtime.memory.stats()`, `--gc=auto\|stress\|off`, `--gc-stats`, `--memory-limit` | ✅ | `gc.rs` | `tests/gc/*` (7), `gc_server_test.sh`, full suite under `--gc=stress` | not generational, not concurrent; costs 1.48× (strings) and 1.87× (JSON) vs the v0.1 never-free allocator on the same machine, nothing measurable on compute-bound benchmarks. Because stacks are scanned conservatively, NovaJS is **not** claimed to be memory-safe: no formal argument or sanitiser campaign backs that claim yet |
| `using x = expr { }` deterministic cleanup (`close()` / tensor `dispose()`) | ✅ | checker | `tests/gc/using_cleanup` | |
| Escape analysis / stack allocation / arenas | ❌ | | | |
| crypto, compression, regex, database, websocket, logging modules | ❌ | | | |

## Concurrency

| Feature | Status | Source | Tests | Notes |
|---|---|---|---|---|
| `spawn f(x)` / `spawn { }`, `sync()` | ✅ | `task.rs` | `11_concurrency` | **1:1 OS threads, not M:N**; fine for hundreds of tasks, not millions |
| `group { }` structured task groups | ✅ | | `11_concurrency` | |
| Typed channels (buffered/unbuffered, close, `for v in ch`) | ✅ | `chan.rs` | `11_concurrency`, `runtime/send_closed` | no `select` yet |
| `async func` / `await` (futures) | 🧪 | `task.rs` | `11_concurrency` | each async call runs on its own thread; no event loop / non-blocking I/O |
| Deadlock detection | ✅ | `task.rs`, `chan.rs` | `runtime/deadlock` | heuristic: all tasks blocked and no progress for ~200 ms |
| Mutexes, atomics, select, cancellation, timeouts | ❌ | | | |
| Race detector | ❌ | | | shared captured variables are not synchronised (like Go) |

## Adaptive acceleration

| Feature | Status | Source | Tests | Notes |
|---|---|---|---|---|
| `accelerate { }` / `accelerate(cpu\|simd\|parallel\|gpu)` | ✅ | checker + `planner.rs` | `13_tensors`, `runtime/gpu_explicit`, `errors/bad_accel_mode` | |
| Machine calibration (micro-benchmarks, cached per CPU) | ✅ | `planner.rs` | manual + research experiment | |
| Deterministic cost model + measured history (persisted) | ✅ | `planner.rs` | research experiment | |
| Explain report (`--explain-plan` / `--explain-acceleration`) incl. device estimates and residency | ✅ | `planner.rs` | `accel_adapter_test.sh` | device calibration measured at first use (transfer GB/s, launch µs, element rate, dgemm GFLOP/s) |
| Transfer-aware device cost model, residency (`t.to(dev)` keeps data on the device) | 🧪 | `planner.rs`, `tensor.rs` | adapter tests | validated only with the reference adapter; CUDA estimates untested on hardware |
| SIMD kernels (AVX2/FMA, runtime dispatch) | ✅ | `kernels.rs` | kernel equivalence unit tests | AVX-512 detected but unused |
| Multicore kernels (rayon work stealing) | ✅ | `kernels.rs` | kernel equivalence unit tests | |
| Effect analysis: only pure closures run in parallel | ✅ | checker | `errors/impure_parallel` | |
| Tensors: creation, broadcasting, matmul, reductions, activations, reshape, map | ✅ | `tensor.rs` | `13_tensors` | float64 only; no autodiff |
| CUDA backend (feature `cuda`, default on; driver/cuBLAS/NVRTC loaded with dlopen, so builds need no CUDA toolkit) | ⛔ 🧪 | `cuda.rs`, `kernels/nova_kernels.cu/.ptx` | kernel logic 94/94 on CPU emulation; PTX generation; no-GPU error paths | **never executed on NVIDIA hardware** (no GPU here). Ops: element-wise, scalar, relu/sqrt/abs, sum/max/min/mean, matmul (cuBLAS dgemm or tiled kernel), transpose. float64 only (consumer GPUs run FP64 at 1/32–1/64 of FP32). Results are copied back to the host after every op |
| Device API: `device.cpu()`, `device.cuda(i)`, `device.gpux(i)`, `device.available/count/info`, `t.to(dev)`, `t.device()`, `accelerate(device: "cuda")` | ✅ (CPU/adapter) ⛔ (CUDA) | `device.rs`, `accel.rs` | `accel_adapter_test.sh` | single device per process (`NOVA_CUDA_DEVICE`) |
| `kernel` functions written in NovaJS → NVPTX | ❌ | | | keyword reserved; only the built-in kernels exist |
| WebGPU / HIP / Metal | ❌ | | | |
| GPUX integration | ⛔ | `adapter.rs`, `include/nova_accel_adapter.h` | contract tests with a reference CPU adapter | **blocked: the GPUX repository was not reachable** (no GitHub account linked to this session). NovaJS defines and tests its side of an adapter ABI; no GPUX adapter exists, and nothing reports GPUX execution as successful |
| `kernel` functions / `gpu.launch` | ❌ | | | keyword reserved |
| Learned (ML) performance prediction | ❌ | | | history-based estimates only |

## Web

| Feature | Status | Source | Tests | Notes |
|---|---|---|---|---|
| HTTP/1.1 server: routes with `:params`, middleware, query, headers, body, JSON/text responses, status codes | ✅ | `http.rs` (tiny_http) | manual curl test (see docs/TESTING.md) | worker pool; plain HTTP only |
| HTTPS/TLS, HTTP/2, websockets, HTTP client, databases | ❌ | | | |

## Tooling

| Feature | Status | Notes |
|---|---|---|
| `nova run/build/check/test/bench/fmt/lint/inspect/explain/doctor/gpu info/new/init/clean/version` | ✅ | |
| `nova repl` | 🧪 | re-compiles and re-runs the session for each input |
| `nova lsp` (diagnostics + formatting over LSP) | 🧪 | see `crates/nova-cli/src/lsp.rs` |
| VS Code extension (syntax highlighting, LSP client config) | 🧪 | `vscode-extension/` — not published |
| Formatter | ✅ | re-indents and normalises whitespace; comment-preserving; does not reflow expressions |
| `nova debug` (gdb/lldb with NovaJS printers), DAP server (`nova dap`), VS Code launch config | ✅ | breakpoints, stepping, locals, structs, arrays, strings, panics as exceptions; conditional breakpoints/watchpoints not implemented |
| `nova profile --memory` (GC stats + phase timings) | ✅ | |
| `nova profile --cpu` (perf), flame graphs | ❌ | needs `perf`, not available here; not tested |
| PGO: `nova pgo`, `--pgo-gen`, `--pgo-use` | ✅ | measured: no speed-up on the benchmark suite (−4.5% … +1.9%, noise level; hot code is in the precompiled runtime). `research/results/pgo_vs_o3.csv` |
| Cross-language LTO (`--lto`) | ⛔ | needs clang ≥ rustc's LLVM (here: rustc LLVM 22, clang 18). `--lto` explains the mismatch; the bitcode path (`scripts/build_lto_runtime.sh`) is **untested** |
| Playground, documentation website | ❌ | |

## Known limitations worth reading before use

1. The garbage collector scans stacks conservatively and is not generational; allocation-heavy code is slower than in v0.1. wasm32 has no collector at all.
2. Tasks are OS threads, so very large numbers of concurrent tasks are expensive.
3. The CUDA backend has never run on a GPU; GPUX is not integrated (contract only).
6. Packages share one namespace with the importing program.
4. Integer-heavy code pays for overflow checks (see `nova-wrap` column in the benchmarks).
5. Loops that index arrays are not vectorised because bounds checks stay in the loop.
