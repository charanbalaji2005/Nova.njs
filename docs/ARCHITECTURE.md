# NovaJS architecture

```
 .njs source
     │  nova-syntax: lexer.rs (Unicode, automatic semicolons) → parser.rs (recursive descent +
     │               precedence climbing, error recovery) → ast.rs
     ▼
 AST ──────────────────────────────────── nova inspect ast
     │  nova-sema: check.rs / check_expr.rs / check_call.rs
     │    name resolution, scopes, type inference, generic monomorphisation,
     │    closure capture analysis (heap cells), method/interface resolution,
     │    exhaustiveness, effect (purity) analysis for parallel offload
     ▼
 typed HIR (hir.rs) ───────────────────── nova inspect hir
     │  opt.rs: promote_globals (top-level-only globals → locals)
     ▼
 nova-llvm: textual LLVM IR ───────────── nova inspect llvm
     │  values: scalars in registers, structs/tuples/optionals as LLVM aggregates,
     │  heap objects as `ptr`; TBAA metadata (array header vs element storage);
     │  checked arithmetic via llvm.*.with.overflow; branch weights on panics
     ▼
 clang/LLVM -O0..-O3 (+ -march=native for `nova run`) ── nova inspect ir / assembly
     │  links libnova_runtime.a (Rust staticlib)            nova explain optimization
     ▼
 native executable (cached by content hash in ~/.cache/novajs/build)
```

## Crates

| crate | role |
|---|---|
| `nova-syntax` | source map, diagnostics renderer, lexer, AST, parser, AST printer, formatter |
| `nova-sema` | checker → HIR, HIR printer, HIR passes |
| `nova-llvm` | HIR → LLVM IR; runtime ABI table (`runtime_abi.rs`) |
| `nova-runtime` | runtime linked into every program: allocation, strings, arrays, maps, channels, tasks, futures, tensors, kernels, planner, HTTP |
| `nova-cli` | the `nova` binary: driver, commands, lint, LSP |

## Runtime ABI

Every runtime entry point is an `extern "C"` function listed with its LLVM
signature in `crates/nova-llvm/src/runtime_abi.rs`. The runtime unit test
`abi_names_exist` fails if a declared function is missing.

Object layouts:

| value | layout |
|---|---|
| string | `ptr` → `{ i64 len, ptr bytes }` (null = "") |
| array | `ptr` → `{ i64 len, i64 cap, ptr data, i64 elem_size }` |
| closure | `ptr` → `{ ptr fn, ptr env }`; `fn(ptr env, args...)` |
| interface | `{ ptr data, ptr vtable }`; vtable = `[tostr, method0, method1, ...]` |
| optional `T?` | `{ i1 present, T value }` |
| error | `ptr` to message string (null = nil) |
| map, chan, tensor, future | opaque `ptr` |

Methods take their receiver as a pointer to the caller's storage. Captured
variables that are not constants live in heap cells shared between the
enclosing function and every closure (`LocalDecl::boxed`).

## Concurrency runtime

`spawn` starts an OS thread per task (1:1). `sync()` joins all tasks,
`group` joins the tasks it started. Channels are a mutex-protected ring
buffer with separate "not empty"/"not full" condition variables, a short
spin before sleeping, and wake-up hysteresis. Blocking operations register
with a global counter used for deadlock detection.

## Acceleration

See `docs/ACCELERATE.md` and `research/PAPER.md`.

## Design decisions (and why)

* **Textual LLVM IR + clang** instead of linking LLVM as a library: no
  LLVM development headers or version-locked bindings are needed, any
  clang ≥ 15 works, and the IR is inspectable. Cost: one extra process
  (~200 ms per build, hidden by the build cache).
* **Rust runtime as a static library**: safe Rust for the runtime with a C
  ABI, and access to maintained crates (rayon, tiny_http).
* **Mostly-precise, non-moving collector (v0.2)**: heap objects are traced
  precisely where the runtime knows their layout; stacks and registers are
  scanned conservatively because textual IR + clang gives no stack maps
  (LLVM statepoints would require linking LLVM). Non-moving keeps
  conservative roots sound. See `docs/GC.md`.
* **dlopen for CUDA**: no CUDA toolkit at build time; a missing driver is a
  run-time condition with a clear message (see `docs/GPU.md`).
* **Checked integer arithmetic by default**: correctness first; measured
  cost is shown by the `nova-wrap` benchmark column.
