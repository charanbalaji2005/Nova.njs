# Security policy

## Security model

* **Compiled programs run with ordinary operating-system permissions.**
  NovaJS executables are native programs: they can read and write files,
  open network ports and start threads like any other binary. Do not run
  untrusted NovaJS code outside a sandbox (container, VM, seccomp, etc.).
* **Memory safety.** Safe NovaJS code cannot read or write out of bounds:
  array and string indexing is bounds-checked, integer overflow and division
  by zero panic (unless built with `--overflow=wrap`, which wraps), `nil`
  optionals cannot be dereferenced without a check, and memory is managed by
  a tracing garbage collector. The collector scans stacks conservatively and
  has not been through a sanitiser or fuzzing campaign, so NovaJS is **not**
  claimed to be memory-safe (see docs/GC.md).
* **Concurrency.** Data races on shared variables are possible (as in Go)
  and have unspecified results. There is no race detector yet.
* **No unsafe surface yet.** NovaJS has no FFI, no raw pointers and no
  `unsafe` blocks in this version.
* **HTTP.** The built-in server speaks plain HTTP/1.1 (no TLS). Request
  bodies are capped at 16 MiB. Put it behind a TLS-terminating proxy.
* **Packages (NovaPM).** Archives are verified against sha256 checksums from
  the registry index and `nova.lock`; extraction rejects absolute paths,
  `..`, links and devices and enforces size limits; package scripts are never
  executed; git runs without hooks. Package *code* is compiled into your
  program and runs with its permissions — review dependencies.
  Registry tokens are stored with mode 0600; the registry stores only token
  hashes and speaks plain HTTP (use TLS in front).
* **Devices.** CUDA and adapter libraries are loaded with `dlopen` from the
  standard search path or `NOVA_GPUX_LIB`; only point it at libraries you trust.
* **WebAssembly.** wasm32 modules run in the host's sandbox; there is no GC
  on this target, so untrusted input can exhaust linear memory.
* **No playground.** There is no hosted code-execution service, so no
  remote-execution sandbox exists to attack.
* **Runtime `unsafe` Rust** is confined to the C-ABI boundary
  (`crates/nova-runtime`) and to explicit SIMD intrinsics guarded by
  run-time CPU feature detection.

## Reporting

Please report vulnerabilities privately to the maintainers rather than in a
public issue, with a minimal NovaJS program that reproduces the problem.
