# Changelog

## 0.2.0 — 2026-12-17

Added
* Garbage collector: non-moving mark-sweep, precise heap tracing,
  conservative stack/register scanning, safepoints at calls and loop
  back-edges, safe regions around blocking calls; `runtime.gc.collect()`,
  `runtime.memory.stats()`; `--gc=auto|stress|off`, `--gc-stats`,
  `--memory-limit`; `using` blocks; `fs.open` file handles.
* WebAssembly: `--target=wasm32|web`, `export func`, generated ES-module
  bindings, `.d.ts`, browser page, `nova run --target=wasm` (Node.js),
  `nova serve --wasm`; freestanding C runtime; type aliases `i8..u64`, `f32`,
  `f64`.
* NovaPM: `add/remove/install/update/lock/tree/search/vendor/package/
  publish/login/audit`, `nova registry serve|add-user`; `import "package"`.
* Debugging: DWARF (`--debug`/`-g`), `nova debug`, gdb pretty-printers,
  `nova dap` (Debug Adapter Protocol), VS Code debugger contribution,
  `nova profile --memory`, `nova trace`.
* Devices: CUDA backend (dlopen of driver/cuBLAS/NVRTC; embedded PTX from
  clang NVPTX), `device` module, `t.to(dev)`, `t.device()`,
  `accelerate(device: "cuda"|"gpux")`, residency, transfer-aware planner with
  device calibration, `--explain-plan`; accelerator adapter ABI for GPUX.
* PGO: `nova pgo`, `--pgo-gen`, `--pgo-use`; `--lto` with version check.

Changed
* Allocation-heavy programs are slower (GC): strings 1.48×, JSON 1.87× vs
  0.1.0 on the same machine.
* `accelerate(gpu)` now means "any available device" and fails with the
  per-device reasons when none is usable.

Not done (see docs/STATUS.md): CUDA never run on a GPU; GPUX adapter (repo
unavailable); WASI; WebGPU; GC on wasm32; cross-language LTO (toolchain
mismatch); NovaJS-written kernels; `nova profile --cpu` untested.


## 0.1.0 — 2026-12-16

First working release.

* Compiler: Unicode lexer with automatic semicolons, error-recovering parser,
  type checker with inference, generics (monomorphised), structs, methods,
  interfaces, enums, pattern matching with exhaustiveness, optionals with
  flow narrowing, closures with by-reference captures, `defer`, tuples.
* Backend: LLVM IR via clang (-O0..-O3, -Os, -Oz), checked integer
  arithmetic, bounds checks, TBAA, global-to-local promotion, inline array
  push fast path; content-addressed build cache.
* Runtime: strings, arrays, maps, JSON encoding, fs/os/time/random, tasks,
  groups, channels, futures, deadlock detection, HTTP server.
* Acceleration: `accelerate` with calibrated cost model, persistent history,
  explain report; AVX2/FMA and multicore kernels; tensors with broadcasting.
* Tooling: `nova run/build/check/test/bench/fmt/lint/inspect/explain/doctor/
  gpu info/new/init/clean/repl/lsp`; VS Code extension (unpublished).
* Not included: GPU backends, GPUX adapter, WebAssembly, garbage collector,
  package manager, debugger. See `docs/STATUS.md`.
