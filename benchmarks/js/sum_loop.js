let s = 0; for (let i = 0; i < 50000000; i++) { const m = i % 1000; s += m * m % 7; } console.log(s);
