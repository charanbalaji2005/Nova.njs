# Testing

```sh
cargo build --release                 # compiler, runtime, CLI
cargo test --release                  # unit tests, ABI check, kernel equivalence, fuzz tests
./target/release/nova test tests      # language conformance, runtime panics, diagnostics
./target/release/nova test examples   # documented examples
./target/release/nova test tests -O0  # optimisation-equivalence: same results at -O0/-O2/-O3
./scripts/http_test.sh                # HTTP server end-to-end (needs curl)
```

`nova test` file conventions (header comments):

| header | meaning |
|---|---|
| `// expect-error: text` | must fail to compile; stderr must contain `text` (repeatable) |
| `// exit: N` | expected exit code (default 0) |
| `// args: a b` | program arguments |
| `// env: K=V` | environment variable |
| `// test: skip reason` | skipped (reported) |

A sibling `name.out` must match stdout exactly; every line of `name.stderr`
must appear in stderr.

Fuzzing: `crates/nova-syntax/tests/fuzz.rs` (random bytes, random token
streams, mutated programs), `crates/nova-sema/tests/fuzz_check.rs`
(mutants through the type checker) and `crates/nova-llvm/tests/fuzz_codegen.rs`
(every type-correct mutant must lower to IR). A one-off run compiling 150
type-correct mutants to native binaries found no invalid IR.

## Integration scripts (v0.2)

| Script | Needs | Notes |
|---|---|---|
| `scripts/pm_test.sh` | git, curl, python3 | starts a local registry on a random port |
| `scripts/wasm_conformance.sh FILES...` | lld (`wasm-ld`), Node.js | GC-dependent tests are reported as LIMITATION, rejected ones as UNSUPPORTED |
| `scripts/wasm_browser_test.sh` | Chrome/Chromium | prints SKIPPED without a browser |
| `scripts/accel_adapter_test.sh` | a C compiler | uses the reference CPU adapter (not GPUX) |
| `scripts/cuda_kernel_logic_test.sh` | g++ | CPU emulation of the CUDA thread model, not a GPU test |
| `scripts/cuda_test.sh` | NVIDIA GPU + driver | prints SKIPPED without a GPU; never reports skipped tests as passed |
| `scripts/gc_server_test.sh` | curl | heap stays bounded under 3000 requests |
| `tests/debugger/dap_test.py` | gdb | DAP protocol end to end |
| `NOVA_GC=stress nova test tests/conformance` | | collection at every other allocation |
| `scripts/gen_ptx.sh` | clang | regenerates the embedded PTX |

Programs that need a GPU or an adapter library start with `// test: skip` and
are counted as skipped by `nova test`.
