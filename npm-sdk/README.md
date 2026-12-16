# @novajs/sdk

NovaJS 0.2.0 for Windows x64. Requires Node.js 20+ and LLVM with clang and
wasm-ld on PATH or in C:\Program Files\LLVM\bin. The archive includes the
compiler. No Rust installation or npm dependencies are needed to use it.

## Install the CLI

```powershell
npm install -g https://github.com/charanbalaji2005/Nova.njs/releases/download/v0.2.0/novajs-sdk-0.2.0.tgz
nova new demo
nova run demo/src/main.njs
nova compile demo/src/main.njs -o dist/nova
node dist/nova/main.js
```

## Node.js

Run the install command above without `-g` in your Node project to use the SDK.
Save the following as demo.mjs and run it with Node after creating the demo above.

```js
import { check, run, compile } from '@novajs/sdk';

const file = 'demo/src/main.njs';
await check(file);
const { stdout } = await run(file);
console.log(stdout);
const build = await compile(file, { target: 'web', outDir: 'dist/site' });
console.log(build.html);
```

CommonJS callers can use require('@novajs/sdk'). All methods accept a cwd
option and return promises with stdout and stderr. Compiler failures reject
with diagnostics on error.stderr. Output is buffered up to 16 MiB per stream.
Run accepts args as a string array. Compile defaults to wasm32 in dist/nova
and returns absolute wasm, js and types paths, plus html for web builds.
Use a dedicated output folder because the compiler writes its own package.json.
Only run trusted code. Native Unix runtime features are unavailable on Windows.

## Maintainers

From npm-sdk in the source tree, run npm test to pack and verify the archive
in a temporary project. npm pack rebuilds the Windows release CLI using Cargo.
