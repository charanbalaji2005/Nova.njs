const n = 20000000; const c = new Uint8Array(n + 1); let count = 0;
for (let i = 2; i <= n; i++) { if (!c[i]) { count++; for (let j = i * i; j <= n; j += i) c[j] = 1; } }
console.log(count);
