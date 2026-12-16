# Benchmark results

Measured 2026-12-17T00:13:46 on Intel(R) Xeon(R) Processor @ 2.30GHz (2 logical cores), Linux-6.18.44-fc-v2641-x86_64-with-glibc2.39.
Median wall-clock time in ms over 5 runs (3 for Python) after one warm-up run; includes process start-up.
`✗` marks an output that does not match the reference checksum. Empty cell: no implementation.

| benchmark | what it measures | nova | nova-wrap | c | rust | go | node | bun | python |
|---|---|---|---|---|---|---|---|---|---|
| hello | cold start: print one line | 1.5 | 1.3 | 1.0 | 1.2 | 1.4 | 22.7 | 3.7 | 13.9 |
| fib | recursive fib(32): call overhead | 10.4 | 6.7 | 5.3 | 7.5 | 11.0 | 43.1 | 19.6 | 202.5 |
| sum_loop | 50M-iteration integer loop | 67.5 | 34.1 | 66.5 | 55.4 | 70.3 | 133.2 | 97.9 | 4193.3 |
| sieve | sieve of Eratosthenes to 2e7 (array writes) | 160.3 | 159.6 | 138.1 | 137.6 | 129.6 | 200.6 | 153.0 | 2700.8 |
| sort | sort 2M pseudo-random int64 | 59.4 | 55.5 | 266.7 | 45.3 | 302.2 | 197.9 | 86.0 | 1151.1 |
| hashmap | 1M increments + 1M lookups in an int map | 45.3 | 43.4 |  | 40.9 | 64.0 | 125.2 | 111.7 | 239.3 |
| strings | build/join/upper/split 300k strings | 103.9 | 92.6 |  | 36.2 | 70.1 | 109.9 | 89.4 | 93.5 |
| matmul_naive | 256^3 triple-loop float64 matmul (codegen) | 16.3 | 16.6 | 4.7 | 5.4 | 12.8 | 60.8 | 37.4 | 1476.9 |
| json | serialise 100k records to JSON | 149.3 | 150.2 |  |  | 86.4 | 92.1 | 57.3 | 248.9 |
| channels | 1M ints through a 1024-slot channel | 430.8 | 378.0 |  | 32.7 | 57.1 |  |  | 1017.1 |
| tensor_matmul | 1024^3 float64 matmul: nova accelerate vs numpy/BLAS vs naive C | 160.7 | 175.0 | 502.7 |  |  |  |  | 154.2 |

Compile times (ms) and binary sizes (KiB) for compiled languages:

| benchmark | nova build ms / KiB | c build ms / KiB | rust build ms / KiB | go build ms / KiB |
|---|---|---|---|---|
| hello | 210 / 6627 | 61 / 16 | 94 / 4257 | 110 / 2157 |
| fib | 203 / 6627 | 69 / 16 | 108 / 4257 | 44 / 2157 |
| sum_loop | 274 / 6627 | 63 / 16 | 242 / 4258 | 90 / 2157 |
| sieve | 211 / 6627 | 47 / 16 | 139 / 4257 | 44 / 2157 |
| sort | 195 / 6627 | 41 / 16 | 213 / 4262 | 42 / 2183 |
| hashmap | 232 / 6627 |  | 275 / 4279 | 41 / 2157 |
| strings | 345 / 6627 |  | 470 / 4268 | 130 / 2194 |
| matmul_naive | 241 / 6627 | 105 / 16 | 167 / 4258 | 56 / 2157 |
| json | 207 / 6627 |  |  | 60 / 2537 |
| channels | 227 / 6627 |  | 577 / 4342 | 46 / 2157 |
| tensor_matmul | 214 / 6627 | 84 / 16 |  |  |

Versions: nova: nova 0.2.0 (NovaJS compiler), gcc: gcc (Ubuntu 13.3.0-6ubuntu2~24.04.1) 13.3.0, rustc: rustc 1.97.0 (2d8144b78 2026-07-07), go: go version go1.24.7 linux/amd64, node: v22.23.5, bun: 1.4.4, python: 3.13.18
