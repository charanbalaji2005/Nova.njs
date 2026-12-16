# NovaJS on WebAssembly

```sh
nova run   --target=wasm  examples/wasm/hello_wasm.njs        # runs under Node.js
nova build --target=wasm32 examples/wasm/hello_wasm.njs -o pkg # pkg/hello_wasm.{wasm,js,d.ts}
nova build --target=web    examples/wasm/hello_wasm.njs -o web # + index.html
nova serve --wasm web                                          # http://localhost:8080/
```

`export func` makes a function callable from JavaScript. Exported signatures may
use integers (`i32`, `int`/`i64`, ...), `f32`/`f64`, `bool` and `string`; 64-bit
integers cross as `BigInt` and come back as `number` when they fit exactly.

```js
import { add, greet } from "./pkg/hello_wasm.js";
add(2, 3);        // 5
greet("Ada");     // "Hello, Ada! (from NovaJS/wasm)"
```

Limitations of the wasm32 target (all rejected at compile time with a diagnostic,
except the last):

- no threads: `spawn`, `group`, channels, `async`/`await`, `sync()`
- no blocking: `time.sleep`
- no `fs`, `http` modules; no tensors / `accelerate` GPU paths
- **no garbage collector**: memory is bump-allocated and released only when the
  module instance is dropped. Long-running programs that allocate continuously
  will grow linear memory until it cannot grow.

Not implemented: the `wasm32-wasip1` (WASI) target and WebGPU.
