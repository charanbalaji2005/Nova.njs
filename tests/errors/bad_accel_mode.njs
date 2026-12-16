// expect-error: unknown acceleration mode `quantum`
// expect-error: valid modes: auto, cpu, simd, parallel, gpu
let r = accelerate(quantum) { 1 + 1 }
