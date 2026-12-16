# Standard library reference (v0.1)

Standard modules are always in scope; `import "tensor"` etc. is optional.

## Global functions

| function | description |
|---|---|
| `print(a, b, ...)` | prints values separated by spaces, then a newline |
| `len(x)` | length of array, string (bytes), map, channel buffer, tensor (elements) |
| `error(msg)` | creates an error value |
| `panic(msg)` | aborts with exit code 2 |
| `assert(cond, msg?)` | panics if `cond` is false |
| `sync()` | waits for all spawned tasks |
| `string(x)` | formats any value |
| `int(x)`, `int8..int64`, `uint..uint64`, `byte`, `float64`, `float32` | numeric conversions |

## string methods

`length`, `contains(s)`, `startsWith(s)`, `endsWith(s)`, `indexOf(s)` (byte index or -1),
`toUpper()`, `toLower()`, `trim()`, `split(sep)` (`""` splits into characters),
`replace(a, b)` (all occurrences), `substring(lo, hi)` / `s[lo:hi]` (byte offsets, snapped
to character boundaries), `charAt(i)` (i-th character), `repeat(n)`, `chars()`,
`toInt()` → `(int, error)`, `toFloat()` → `(float64, error)`, `s[i]` → byte.

## arrays `T[]`

`length`, `push(x)`, `pop()`, `slice(lo, hi?)` / `a[lo:hi]` (copy), `copy()`, `map(f)`,
`filter(f)`, `forEach(f)`, `reduce(f, init)`, `sort()` (numbers, strings), `reverse()`,
`join(sep)` (`string[]`), `contains(x)`, `indexOf(x)`, `sum()`.

## maps `map<K, V>`

`m[k]` (zero value if missing), `m[k] = v`, `m[k] += 1`, `has(k)`, `delete(k)`,
`keys()`, `values()`, `get(k)`, `length`; `for k, v in m` (insertion order).
Literal: `let m: map<string, int> = { a: 1, b: 2 }`.

## channels `chan<T>`

`chan<T>(capacity)`, `send(v)`, `receive()`, `close()`, `len()`, `for v in ch`.

## math

`sqrt sin cos tan asin acos atan exp log log2 log10 floor ceil round trunc tanh sinh cosh cbrt`
(float64 → float64), `pow atan2 hypot fmod` (2 args), `abs min max` (ints or floats),
constants `PI E Inf NaN`.

## time, random, fs, os, json

| function | description |
|---|---|
| `time.now()` | monotonic nanoseconds |
| `time.millis()` | monotonic milliseconds |
| `time.sleep(ms)` | sleep |
| `random.float()`, `random.int(lo, hi)`, `random.seed(n)` | xoshiro256** per thread; `NOVA_SEED` env seeds it |
| `fs.read(path)` → `(string, error)`, `fs.write(path, s)` → `error`, `fs.exists(path)` | files |
| `os.args()`, `os.env(name)`, `os.exit(code)` | process |
| `json.encode(x)` / `json.stringify(x)` | JSON text for numbers, strings, bools, arrays, structs, anonymous objects, maps, optionals, enums (as names), tensors |

## tensor (float64)

Creation: `tensor.random(dims...)`, `tensor.randn`, `tensor.zeros`, `tensor.ones`,
`tensor.full(v, dims...)`, `tensor.from(data, shape)`, `tensor.arange(n)`, `tensor.eye(n)`
(dims may be given as numbers or one `int[]`).
Operators: `+ - * /` (tensor⊕tensor with broadcasting, tensor⊕scalar), `@` matmul, unary `-`.
Methods: `shape`, `size`, `rank`, `T`, `sum() mean() max() min() argmax()`,
`transpose() copy() relu() sigmoid() tanh() exp() sqrt() abs() softmax()`,
`matmul(t) dot(t) reshape(dims) get(i...) set(v, i...) map(f) toArray()`.

Device methods: `to(device)` (copy living on that device), `device()` (`"cpu"`, `"cuda:0"`, `"gpux:0"`),
`dispose()` (frees the data now).

## gpu, device

`gpu.available()` (a CUDA device or a configured GPUX adapter is usable), `gpu.info()` (hardware, calibration and device report).
`device.cpu()`, `device.cuda(i = 0)`, `device.gpux(i = 0)` → `Device` (panics with the reason if unavailable);
`device.available(kind)`, `device.count(kind)` (kind: `"cpu"`, `"cuda"`, `"gpux"`), `device.info()`; `Device.name()`.
See [GPU.md](GPU.md).

## runtime

`runtime.gc.collect()`, `runtime.memory.stats()` (string report), `runtime.memory.heapBytes()`,
`runtime.memory.liveBytes()`, `runtime.memory.collections()`. See [GC.md](GC.md).

## fs files

`fs.open(path)` → `File`, opened for reading and writing (created if missing, not truncated;
read-only if it cannot be opened for writing). `read(): string` (whole file from the start),
`write(s: string): error`, `close()`, `error(): error` (nil when the open succeeded). Use with `using`.

## http

`http.server()` → server; `server.get/post/put/delete/patch(path, (req, res) => ...)`
(paths may contain `:param`), `server.use((req, res) => bool)` middleware,
`server.listen(port)` (blocks; `NOVA_HTTP_MAX_REQUESTS=n` stops after n requests).
Request: `path`, `method`, `body`, `query(name)`, `header(name)`, `param(name)`.
Response: `send(text)`, `json(value)`, `status(code)`, `header(k, v)`.
