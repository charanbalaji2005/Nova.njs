const n = 2000000; const a = new Float64Array(n); let x = 12345;
// (x * 1103515245 + 12345) mod 2^31, computed exactly with 32-bit integer math
for (let i = 0; i < n; i++) { x = (Math.imul(x, 1103515245) + 12345) & 0x7fffffff; a[i] = x; }
a.sort(); console.log(a[0] + a[n >> 1] + a[n - 1]);
