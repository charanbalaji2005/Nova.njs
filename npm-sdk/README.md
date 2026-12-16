# @novanjs/sdk

SDK 0.2.1 includes the NovaJS 0.2.0 compiler. Use Node.js 20+.

- Windows x64 requires LLVM with clang and wasm-ld.
- macOS Intel and Apple silicon require Homebrew llvm and lld.
- Linux x64 requires glibc 2.35+, clang 15+ and C development headers. Install lld for WebAssembly.

Windows and macOS default to WebAssembly. Linux defaults to native executables.
The package bundles all three compilers and the Linux runtime. No Rust installation is required.

## Install the CLI

```powershell
npm install -g @novanjs/sdk
nova new demo
nova run demo/src/main.njs
nova compile demo/src/main.njs -o dist/nova
node dist/nova/main.js
```

## Node.js

Run the install command above without `-g` in your Node project to use the SDK.
Save the following as demo.mjs and run it with Node after creating the demo above.

```js
import { check, run, compile } from '@novanjs/sdk';

const file = 'demo/src/main.njs';
await check(file);
const { stdout } = await run(file);
console.log(stdout);
const build = await compile(file, { target: 'web', outDir: 'dist/site' });
console.log(build.html);
```

CommonJS callers can use require('@novanjs/sdk'). All methods accept a cwd
option and return promises with stdout and stderr. Compiler failures reject
with diagnostics on error.stderr. Output is buffered up to 16 MiB per stream.
Run accepts args as a string array. Compile defaults to wasm32 in dist/nova
and returns absolute wasm, js and types paths, plus html for web builds.
Use a dedicated output folder because the compiler writes its own package.json.
Only run trusted code. Native Unix runtime features are unavailable on Windows.

## Maintainers

The npm SDK workflow packs on macOS and tests the same archive on all three operating systems.
