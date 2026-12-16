const n = 256; const a = new Float64Array(n * n), b = new Float64Array(n * n), c = new Float64Array(n * n);
for (let i = 0; i < n * n; i++) { a[i] = (i % 13) * 0.5; b[i] = (i % 7) * 0.25; }
for (let i = 0; i < n; i++) for (let k = 0; k < n; k++) { const aik = a[i * n + k]; for (let j = 0; j < n; j++) c[i * n + j] += aik * b[k * n + j]; }
let s = 0; for (const v of c) s += v; console.log(Math.trunc(s));
