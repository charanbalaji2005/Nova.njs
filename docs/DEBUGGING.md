# Debugging and profiling

* `nova build --debug` (or `-g`) emits DWARF: line tables, functions with
  NovaJS names, local variables (including captured ones), and types for
  structs, tuples, optionals, enums, arrays and strings. Debug builds use -O0.
* `nova debug app.njs [-- args]` starts gdb (or lldb) with the NovaJS
  pretty-printers (`assets/nova-gdb.py`) and a breakpoint on panics.
* `nova dap` is a Debug Adapter Protocol server (over gdb/MI) used by the VS
  Code extension (`"type": "novajs"` launch configurations): breakpoints,
  continue/next/step in/out, stack traces, scopes, variables with children,
  panics reported as exceptions. Tested by `tests/debugger/dap_test.py`.
* `nova profile --memory app.njs` prints GC statistics and phase timings.
  `nova profile --cpu` wraps `perf` (not available in the development
  environment; untested).
* `nova trace` / `--explain-plan` show acceleration decisions.
