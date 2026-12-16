# WebAssembly

```sh
nova run   --target=wasm   app.njs           # build + run under Node.js
nova build --target=wasm32 app.njs -o pkg    # pkg/app.wasm, app.js, app.d.ts, package.json
nova build --target=web    app.njs -o web    # + index.html
nova serve --wasm web --port=8080            # static server with application/wasm
```

`export func` exposes a function to JavaScript. Allowed signature types:
integers (`i32`, `u32`, `int`/`i64`, ...; aliases `i8..i64`, `u8..u64`,
`f32`, `f64` exist on every target), floats, `bool`, `string`. 64-bit integers
are passed as `BigInt` and returned as `number` when exact (`number | bigint`
in the `.d.ts`). Strings are UTF-8 in linear memory, converted by the glue.

The module runs the program's top-level code when imported (`nova_start`),
then the exports can be called any number of times. Output goes to
`process.stdout` in Node and `console.log` in browsers; `setOutput(fn)`
redirects it. Panics throw `NovaPanic`, `os.exit(n)` throws `NovaExit`.

## Implementation

The same HIR → LLVM IR code generator targets `wasm32` (with `-msimd128`).
The runtime is a freestanding C file (`crates/nova-cli/assets/nova_rt_wasm.c`)
implementing the runtime ABI subset: bump allocator over linear memory,
strings, arrays, insertion-ordered maps, sorting, defer, random, JSON quoting.
Number formatting/parsing and math functions come from the JS host so that
output matches the native build (`scripts/wasm_conformance.sh` compares them).

## Limitations

* **No garbage collector.** Memory is reclaimed only when the instance is
  dropped. A precise collector would need a shadow stack (wasm locals cannot
  be scanned); not implemented.
* Rejected at compile time with a diagnostic: `spawn`, `group`, channels,
  `async`/`await`, `sync()`, `time.sleep`, `fs`, `http`, tensors.
* Not implemented: `wasm32-wasip1` (WASI) and WebGPU.
* `export func` cannot take arrays, structs or closures (use JSON strings).
