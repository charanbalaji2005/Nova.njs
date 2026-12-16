const c = new Map(); for (let i = 0; i < 1000000; i++) { const k = (i * 7919) % 100003; c.set(k, (c.get(k) || 0) + 1); }
let hits = 0; for (let i = 0; i < 1000000; i++) { const v = c.get(i); if (v !== undefined) hits += v; }
console.log(c.size, hits);
