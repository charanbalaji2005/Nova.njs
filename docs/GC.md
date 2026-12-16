# Memory management

NovaJS v0.2 has a tracing garbage collector (`crates/nova-runtime/src/gc.rs`).

* **Heap:** 256 KiB chunks split into size classes, plus a large-object map.
  Thread-local allocation caches; no-scan allocations for strings and
  primitive arrays.
* **Marking:** precise for runtime objects (maps, channels, futures, tensors
  have trace functions; arrays know whether their elements are pointers);
  **conservative** for thread stacks and saved registers and for
  compiler-generated objects (structs, closures), which are scanned word by
  word for heap pointers. Objects are never moved.
* **Stop-the-world:** a collection sets `nova_gc_flag`; compiled code polls it
  at calls and loop back-edges (loops whose bodies make no calls skip the
  poll); blocking operations (channel waits, joins, sleep, HTTP receive) run
  in safe regions. Parallel tensor kernels hold a no-GC guard.
* **Policy:** collect when the heap grows past max(live, 8 MB); tensor data is
  accounted as external memory. `--memory-limit=512M` aborts when live data
  exceeds the limit.

Program API: `runtime.gc.collect()`, `runtime.memory.stats()`,
`runtime.memory.heapBytes()/liveBytes()/collections()`, and
`using f = fs.open(path) { ... }` (calls `close()` / tensor `dispose()` on exit).

Flags: `--gc=auto|stress|off`, `--gc-stats`, `--memory-limit=SIZE`
(env: `NOVA_GC`, `NOVA_GC_STATS`, `NOVA_MEMORY_LIMIT`).

**Safety statement.** Bounds and overflow checks, nil checks and the collector
remove the common sources of memory errors, but conservative stack scanning,
`unsafe` runtime code and the absence of a sanitiser/fuzzing campaign over the
collector mean NovaJS is not claimed to be memory-safe.
