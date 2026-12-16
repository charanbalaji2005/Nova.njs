# NovaJS

[SDK website and live demo](https://charanbalaji2005.github.io/Nova.njs/) · [Download installers and checksums](https://github.com/charanbalaji2005/Nova.njs/releases/latest)

**Write simply. Run natively. Accelerate intelligently.**

NovaJS is a statically typed, compiled programming language with
JavaScript-style syntax, Go-style concurrency and error handling, and an
`accelerate` block whose execution backend (sequential, SIMD or multicore)
is chosen at run time by a calibrated cost model. Programs compile to native
executables through LLVM. This is not a JavaScript transpiler: there is no
JavaScript engine anywhere in the pipeline.

```js
struct User {
    name: string
    age: int
}

func (u: User) greet(): string {
    return `Hello ${u.name}`
}

func divide(a: float64, b: float64): (float64, error) {
    if b == 0 {
        return 0, error("division by zero")
    }
    return a / b, nil
}

let users = [User { name: "Ada", age: 36 }, User { name: "Linus", age: 21 }]
for u in users {
    print(u.greet())
}

let q, err = divide(1, 0)
if err != nil {
    print("error:", err)
}

let results = chan<int>(10)
group {
    for i in 1..4 {
        spawn { results.send(i * i) }
    }
}

let a = tensor.random(512, 512)
let b = tensor.random(512, 512)
let c = accelerate { a @ b }      // planner picks cpu / simd / parallel
print(c.shape)
```

## Status: version 0.2, honestly

What works today, with tests: a complete compiler (lexer → parser → type
checker → typed HIR → LLVM IR → native binary or WebAssembly). The language
has generics, structs and methods, interfaces, enums, `match`, optionals,
error values, closures, `defer` and `using`. The runtime has a tracing garbage
collector, tasks, channels and `async`/`await`, an HTTP server, tensors, and
`accelerate` with an explainable planner. Version 0.2 adds:

* **WebAssembly** (`--target=wasm32|web`, `export func`, JS/TypeScript
  bindings, browser example, `nova run --target=wasm`, `nova serve --wasm`);
* **a garbage collector** (precise heap, conservative stacks, safepoints,
  `--gc=stress`, `--gc-stats`, `--memory-limit`, `runtime.gc/memory`);
* **NovaPM**: `nova.toml`/`nova.lock`, semver, registry/git/path dependencies,
  sha256 verification, safe extraction, a self-hosted registry, audit;
* **debugging**: DWARF (`--debug`), `nova debug` (gdb/lldb printers), a DAP
  server for VS Code, `nova profile --memory`, `nova trace`;
* **a CUDA backend and device API** (`device.cuda(0)`, `t.to(gpu)`,
  `accelerate(device: "cuda")`, cuBLAS/NVRTC via dlopen) and a
  **transfer-aware planner** (`--explain-plan`);
* **PGO** (`nova pgo`).

What is **not** done, and why:

* The CUDA backend has **never run on a GPU** — the development machine has
  none. Kernel logic, PTX generation and all no-GPU paths are tested;
  `scripts/cuda_test.sh` runs the GPU tests and prints `SKIPPED` without one.
* **GPUX is not integrated**: its repository was not reachable. NovaJS ships
  and tests an adapter ABI (`include/nova_accel_adapter.h`) for it instead;
  nothing simulates GPUX execution.
* No WASI target, no WebGPU, no GC on wasm32, no cross-language LTO (rustc's
  LLVM 22 is newer than the available clang 18), no NovaJS-written GPU
  kernels, no M:N scheduler.

The full feature matrix, with source files, tests and limitations, is in
[`docs/STATUS.md`](docs/STATUS.md).

## Quick start

The [SDK download page](https://charanbalaji2005.github.io/Nova.njs/#downloads)
offers a Windows x64 MSI, a universal macOS PKG, and Linux x64 DEB and tar.gz
packages. Windows and macOS use Node.js and WebAssembly. Linux includes the
native runtime. Check the release notes for dependencies before installing.

After installing, open a new terminal and run

```sh
nova --version
nova new demo
nova run demo/src/main.njs
```

On Windows x64, macOS Intel or Apple silicon, and Linux x64, install the [npm SDK](npm-sdk/README.md) with `npm install -g @novanjs/sdk` using Node.js 20+ and the platform prerequisites above.

### Build the Windows CLI from source

Install Rust with MSVC build tools, LLVM with clang and wasm-ld, and Node.js.
From the directory containing Cargo.toml, run these PowerShell commands.

```powershell
cargo install --path crates/nova-cli --locked
nova check examples/hello.njs
nova examples/hello.njs
nova compile examples/hello.njs -o target/hello
node target/hello/hello.js
```

On Windows, `run` and `build` default to WebAssembly. The native runtime
requires Unix APIs. Use a dedicated output directory because the compiler
writes a package.json alongside the Wasm module and JS/TS bindings.

### Native build

Requirements: Rust ≥ 1.80, clang ≥ 15 (Linux x86-64 is the tested
platform; others are untested).

```sh
cargo build --release
export PATH="$PWD/target/release:$PATH"
nova doctor                          # checks clang and the runtime library
nova run examples/hello.njs
nova run examples/accelerate.njs --explain-plan
nova run --target=wasm examples/wasm/hello_wasm.njs
nova new myapp && cd myapp && nova run && nova test
```

## Performance (measured, not estimated)

Median wall-clock ms over 5 runs (3 for Python), including process
start-up, on a shared 2-vCPU Xeon VM, NovaJS 0.2.0. All implementations print
identical checksums. Full table, compile times, RSS and method:
[`benchmarks/results/RESULTS.md`](benchmarks/results/RESULTS.md),
[`benchmarks/METHODOLOGY.md`](benchmarks/METHODOLOGY.md).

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
| 1024³ matmul (`accelerate` vs NumPy/BLAS vs naive C) | 160.7 | 502.7 | – | – | – | – | 154.2 |

C `qsort` and Go `sort.Slice` call a comparator per comparison; NovaJS
uses Rust's `sort_unstable`. Weak spots: loops that index arrays don't
vectorise yet (naive matmul ≈3× C), overflow checks cost up to 2× in tight
integer loops (`--overflow=wrap` removes them), allocation-heavy code pays
for the garbage collector, and channels are slow and **very noisy** on this
2-vCPU VM (the same binary ranges 80–620 ms between runs).

**Cost of the garbage collector**, v0.1 (never frees) vs v0.2 built and run on
the same machine, median of 7 alternating runs: strings 1.48×, JSON 1.87×,
fib 1.12×, tensor matmul 1.07×, channels 1.08×; sieve, sort, hash map, integer
loop and naive matmul unchanged (0.91–1.00×)
([data](research/results/v01_vs_v02_same_machine.csv)). Note: these VMs
vary between sessions, so compare numbers only within one table.

**PGO** (`nova pgo`) gave no measurable speed-up on these benchmarks
(−4.5% … +1.9%; [data](research/results/pgo_vs_o3.csv)): the hot code is in
the precompiled runtime, which the profile does not reach.

**No GPU numbers exist**: no GPU was available.

The planner evaluation is in [`research/`](research/): over three runs of
0.2.0, `auto` is 1.09–1.24× the per-operation optimum (geometric mean),
against 1.39–1.44× for a static threshold rule and 1.21–1.29× for always
using the parallel backend ([data](research/results/v02_three_runs.md)).

## Documentation

* [Language specification and formal grammar](SPECIFICATION.md)
* [Standard library](docs/STDLIB.md)
* [Architecture and runtime ABI](docs/ARCHITECTURE.md)
* [`accelerate` and the planner](docs/ACCELERATE.md)
* [WebAssembly](docs/WASM.md) · [Packages (NovaPM)](docs/PACKAGES.md) · [GPUs, CUDA and GPUX](docs/GPU.md) · [Memory management](docs/GC.md) · [Debugging](docs/DEBUGGING.md)
* [Paper (IEEE-style)](research/PAPER.md)
* [Migrating from JavaScript and Go](docs/MIGRATION.md)
* [Testing](docs/TESTING.md) · [Security model](SECURITY.md) · [Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md)

## Repository layout

```
crates/nova-syntax   lexer, parser, AST, diagnostics, formatter
crates/nova-sema     type checker → typed HIR, HIR passes
crates/nova-llvm     HIR → LLVM IR, runtime ABI table
crates/nova-runtime  native runtime (Rust staticlib): GC, collections, tasks, channels,
                     tensors, SIMD/parallel kernels, planner, HTTP, CUDA (dlopen),
                     accelerator adapter ABI (include/), kernels/ (CUDA source + PTX)
crates/nova-cli      the `nova` command, wasm target + runtime, NovaPM + registry,
                     DAP server, lint, language server
tests/               conformance (.out), runtime panics, diagnostics, gc, debugger,
                     accel_adapter (reference adapter), cuda (kernel logic), devices
scripts/             integration tests (pm, wasm, browser, adapter, cuda, gc server, http)
examples/            runnable, output-checked examples
benchmarks/          equivalent programs in 7 languages + harness + measured results
research/            planner evaluation workload, analysis script, results, PAPER.md (IEEE-style)
vscode-extension/    syntax highlighting + LSP client (unpublished)
```

License: MIT.
