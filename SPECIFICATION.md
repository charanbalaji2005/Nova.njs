# NovaJS Language Specification (v0.1)

This document specifies the language as implemented by the reference
compiler in this repository. Where behaviour is not yet implemented, the
section says so; see `docs/STATUS.md` for the complete feature matrix.

## 1. Source files

* Source files are UTF-8 text with the extension `.njs`.
* A program is an entry file plus the local files it imports with
  `import "./path.njs"`. Imported files share one namespace with the
  importer; their top-level code runs first (depth-first, in import order).
* `import "tensor"` (and the other standard module names: `math`, `fs`,
  `time`, `json`, `http`, `random`, `os`, `gpu`) is accepted and validated;
  standard modules are always in scope, so the import is documentation.

## 2. Lexical structure

* **Identifiers**: a Unicode letter or `_`, followed by Unicode letters,
  digits or `_`. Identifiers are case-sensitive.
* **Keywords**: `let const func return if else for in while break continue
  struct interface enum spawn async await chan defer accelerate match true
  false nil import kernel group`. (`kernel` is reserved.)
* **Comments**: `// line` and `/* block */` (block comments nest).
* **Integer literals**: decimal `123`, hex `0x1F`, binary `0b1010`, octal
  `0o17`, with optional `_` separators. Literals are untyped until used:
  they take the type the context expects (any integer or float type) and
  default to `int`. A literal that does not fit its type is a compile error.
* **Float literals**: `3.14`, `1e9`, `2.5e-3`. Default type `float64`.
* **Strings**: `"..."` or `'...'` with escapes `\n \t \r \0 \\ \" \' \$`
  and `\u{1F600}`. **Template literals**: `` `Hello ${expr}` `` — any value
  can be interpolated and is converted with the same rules as `print`.
* **Automatic semicolons.** A newline acts as a statement terminator when
  (a) the innermost open bracket is `{` or there is none, and (b) the last
  token on the line is an identifier, literal, `)`, `]`, `}`, `++`, `--`,
  `?`, `>`, or one of `return break continue true false nil`. Newlines
  inside `(...)` and `[...]` are ignored, so argument lists and array
  literals may span lines. Explicit `;` is always allowed.

## 3. Grammar (EBNF)

```ebnf
program     = { item [";"] } ;
item        = funcDecl | structDecl | interfaceDecl | enumDecl | importDecl | stmt ;
importDecl  = "import" (STRING | IDENT) ["as" IDENT] ;
funcDecl    = ["async"] "func" [ "(" param ")" ] IDENT [typeParams] params [":" type] block ;
typeParams  = "<" IDENT [":" IDENT] { "," IDENT [":" IDENT] } ">" ;
params      = "(" [ param { "," param } ] ")" ;
param       = ["..."] IDENT [":" type] ;
structDecl  = "struct" IDENT [typeParams] "{" { field (";" | ",") } "}" ;
field       = IDENT ":" type ["=" expr] ;
interfaceDecl = "interface" IDENT "{" { ("func" IDENT params [":" type] | IDENT) ";" } "}" ;
enumDecl    = "enum" IDENT "{" IDENT { ("," | ";") IDENT } "}" ;

type        = baseType { "[]" | "?" } ;
baseType    = IDENT ["<" type {"," type} ">"]        (* int, User, Box<int>, map<string,int> *)
            | "chan" "<" type ">"
            | "[" "]" type                             (* []int, same as int[] *)
            | "(" type { "," type } ")"                (* tuple; one element = grouping *)
            | "func" "(" [type {"," type}] ")" [":" type] ;

block       = "{" { stmt [";"] } "}" ;
stmt        = ("let" | "const") IDENT {"," IDENT} [":" type] ["=" expr]
            | "if" expr block ["else" (ifStmt | block)]
            | "while" expr block
            | "for" block                                   (* infinite *)
            | "for" IDENT ["," IDENT] "in" expr block       (* arrays, strings, maps, channels, a..b *)
            | "for" [simple] ";" [expr] ";" [simple] block  (* C-style *)
            | "for" expr block                              (* while-style *)
            | "return" [expr {"," expr}]
            | "break" | "continue"
            | "defer" (expr | block)
            | "spawn" (expr | block)
            | "group" block
            | "func" IDENT params [":" type] block          (* local function *)
            | block
            | simple ;
simple      = exprList ( ":=" exprList | "=" exprList | assignOp expr | "++" | "--" )
            | expr ;
assignOp    = "+=" | "-=" | "*=" | "/=" | "%=" ;
exprList    = expr { "," expr } ;

expr        = ternary ;
ternary     = binary [ "?" ternary ":" ternary ] ;
binary      = unary { binop unary } ;              (* precedence table below *)
unary       = ("-" | "!" | "~" | "await") unary | postfix ;
postfix     = primary { "(" args ")" | "[" expr "]" | "[" [expr] ":" [expr] "]"
                      | "." (IDENT | INT) ["<" types ">" "(" args ")"] } ;
primary     = INT | FLOAT | STRING | TEMPLATE | "true" | "false" | "nil"
            | IDENT ["<" types ">"] [ "{" fieldInits "}" ]   (* struct literal: name starts upper-case *)
            | IDENT "=>" body | params [":" type] "=>" body  (* arrow functions *)
            | "func" params [":" type] block
            | "async" primary
            | "(" expr ")" | "(" expr "," expr {"," expr} ")"
            | "[" [expr {"," expr}] "]"
            | "{" [IDENT ":" expr {"," IDENT ":" expr}] "}"  (* object / map literal *)
            | "chan" "<" type ">" "(" [expr] ")"
            | "accelerate" ["(" IDENT ")"] block
            | "match" expr "{" { pattern ["if" expr] "=>" body [","|";"] } "}" ;
pattern     = single { "|" single } ;
single      = "_" | IDENT {"." IDENT} | literal [".." literal] ;
body        = block | expr ;
```

Binary operator precedence (higher binds tighter; all left-associative):

| level | operators |
|---|---|
| 1 | `??` |
| 2 | `\|\|` |
| 3 | `&&` |
| 4 | `\|` |
| 5 | `^` |
| 6 | `&` |
| 7 | `==` `!=` |
| 8 | `<` `<=` `>` `>=` |
| 9 | `..` (ranges, only in `for ... in`, non-associative) |
| 10 | `<<` `>>` |
| 11 | `+` `-` |
| 12 | `*` `/` `%` `@` |

The ternary `?:` binds looser than every binary operator and is
right-associative.

**Struct literal disambiguation.** `Name { ... }` is a struct literal only
when `Name` starts with an upper-case letter, and never directly in the
condition of `if`, `while`, `for`, `match` (write `(User { ... })` there).

## 4. Types

| Type | Description |
|---|---|
| `int` (`int64`), `int8`, `int16`, `int32` | signed two's-complement integers |
| `uint` (`uint64`), `uint8` (`byte`), `uint16`, `uint32` | unsigned integers |
| `float64` (`float`), `float32` | IEEE-754 |
| `bool` | `true` / `false` |
| `string` | immutable UTF-8 text |
| `T[]` | growable array (reference type) |
| `map<K, V>` | hash map, insertion-ordered; K is an integer, `string`, `bool` or enum |
| `(A, B, ...)` | tuple (value type) |
| `struct` types | records (value types) with optional default field values |
| `enum` types | named constants |
| `interface` types | structural method sets, dynamically dispatched |
| `func(A, B): R` | function values (closures) |
| `T?` | optional: either `nil` or a `T` |
| `error` | an error message or `nil` |
| `chan<T>` | channel |
| `future<T>` | result of calling an `async func` |
| `tensor` | n-dimensional float64 array |

Generic functions and structs are written `func f<T: Bound>(...)` and
`struct Box<T> { ... }` and are monomorphised. Type arguments are inferred
from arguments (including the parameter types of lambdas) or given
explicitly: `f<int>(x)`, `Box<int> { ... }`. Bounds: `Comparable`
(numbers, strings), `Numeric`, `Integer`, `Float`, `Equatable`, `any`, or an
interface name.

### 4.1 Value semantics

Numbers, booleans, strings (immutable), structs, tuples, enums and optionals
are **values**: assignment copies them. Arrays, maps, channels, tensors,
functions and futures are **references**: assignment shares the object.
`a.copy()` copies an array.

### 4.2 Conversions and numeric rules

* There are **no implicit conversions** between different numeric types,
  except that untyped literals adopt the type the context needs.
* Explicit conversions: `int(x)`, `float64(x)`, `uint8(x)`, ...; float →
  integer truncates toward zero and saturates at the target range; integer
  → narrower integer truncates (wraps). `string(x)` formats any value.
* Integer `+ - *` are **checked**: overflow panics (`--overflow=wrap`
  selects two's-complement wrapping at build time). Integer `/` and `%`
  truncate toward zero; division by zero panics; `MIN / -1` panics.
* Shifts by an amount ≥ the bit width produce 0 (or −1 for negative
  values with `>>` on signed types).
* Floating-point follows IEEE-754; `NaN != NaN`.
* `==`/`!=` are defined for numbers, strings, bools, enums; ordering
  `< <= > >=` for numbers and strings (byte-wise). Optionals, errors and
  handles compare with `nil` only.

## 5. Declarations and scope

* `let x = e`, `let x: T = e`, `let x: T` (zero value), `x := e`
  (short form), `const X = e` (cannot be reassigned).
* `let a, b = f()` destructures a tuple; `_` discards.
* Top-level declarations are globals visible in every function regardless
  of order; a global read before its initialiser has run yields its zero
  value. Functions may be called before their declaration.
* Redeclaring a name in the same block is an error; inner blocks may shadow.
* Zero values: `0`, `0.0`, `false`, `""`, empty array/map, `nil` for
  optionals/errors/channels/tensors/functions, structs field-wise.

## 6. Functions and closures

* Parameters require types (lambdas may omit them when the expected
  function type is known). Variadic `...xs: int` receives an `int[]`.
* A function with a non-void return type must return on every path.
* Arrow functions `(a: int) => a * 2` and `func (a: int): int { ... }`
  expressions create closures. Closures capture variables **by
  reference** (captured variables live in heap cells), like JavaScript.
  Each iteration of `for x in ...` creates a fresh binding.
* Methods: `func (u: User) greet(): string`. The receiver refers to the
  caller's value (assigning `u.name = ...` updates the caller's struct).
  Closures may not capture the receiver (copy it to a local first).

## 7. Statements

`if/else`, `while`, the four `for` forms, `break`, `continue`, `return`
behave as in Go/JavaScript. `for k, v in map` iterates entries in insertion
order; `for i, x in array` gives index and element; `for ch in string`
yields one-character strings; `for v in channel` receives until the channel
is closed.

`defer call(args)` evaluates the arguments immediately and runs the call when
the enclosing function returns, in LIFO order. `defer { ... }` defers a block.
Deferred calls do not run when the program panics.

## 8. Pattern matching

`match e { pattern [if guard] => body ... }` tests arms in order. Patterns:
`_`; literals; ranges `lo..hi` (half-open); enum variants `Color.Red` or
`Red`; alternatives `a | b`; a fresh identifier binds the value. `match`
on an enum or bool must be exhaustive; a `match` used as a value must be
exhaustive (use `_`).

## 9. Errors and optionals

Errors are values: `error("message")` creates one, `nil` means "no error",
`err.message()` returns the text. Functions conventionally return
`(T, error)`. `T?` holds `nil` or a `T`; `x ?? d` supplies a default; after
`if x != nil { ... }` (or `if x == nil { return }`) the variable `x` has type
`T` in the guarded region. `panic(msg)` aborts the program with exit
code 2.

## 10. Concurrency

* `spawn f(x)` evaluates `x` then runs `f(x)` concurrently; `spawn { ... }`
  runs a block (capturing variables by reference). `sync()` waits for every
  spawned task. `group { ... }` waits for the tasks spawned inside it.
* `chan<T>(n)` creates a channel with capacity `n` (0 = unbuffered:
  `send` waits for a receiver). `send` on a closed channel panics;
  `receive` on a closed, empty channel returns the zero value.
* `async func f(): T` — calling `f` starts it concurrently and returns a
  `future<T>`; `await fut` waits for the value.
* **Memory model.** Tasks share memory. Channel operations, `sync()`,
  `group` exit and `await` are synchronisation points: writes made before a
  send/close/task end are visible after the corresponding receive/join.
  Unsynchronised concurrent access to the same variable or element is a data
  race with unspecified results (no race detector yet).
* If every task is blocked on channels/`sync`/`await` and nothing progresses,
  the runtime reports a deadlock and exits with code 2.
* Implementation note: each task is an OS thread (1:1 scheduling).

## 11. Adaptive acceleration

```
let c = accelerate { a @ b }            // planner chooses
let d = accelerate(parallel) { xs.map(x => x * x) }
```

The value of `accelerate` is the value of its block's last expression.
Inside the block, tensor operations and `map` over `int[]`/`float64[]` are
executed by the backend the planner chooses:

| mode | meaning |
|---|---|
| (none) / `auto` | cost model + measured history choose cpu, simd or parallel |
| `cpu` | single-threaded portable kernels |
| `simd` | single-threaded AVX2/FMA kernels (falls back to `cpu` without AVX2) |
| `parallel` | multicore kernels (work-stealing thread pool) |
| `gpu` | any available device: operands' device, else CUDA, else the GPUX adapter; panics with each device's reason when none is usable |
| `cuda`, `gpux` (also `accelerate(device: "cuda")`) | that device only; panics with the reason when it is unavailable |

Operations without a device kernel (e.g. `exp`, `map` with closures) run on
the CPU even in a device block, and the explain report says so. Tensors moved
with `t.to(device.cuda(0))` are *resident*: operations on them run on that
device even outside `accelerate` (results are also kept on the host).

A closure is only executed in parallel if the compiler proves it pure (no
I/O, no writes to captured or global variables, arrays or maps, no calls to
impure or unknown functions). Requesting `parallel`/`simd` for an impure
closure is a compile error; `auto` silently keeps it sequential. Results are
identical across backends except for floating-point summation order in
reductions. Outside `accelerate`, all operations run on the `cpu` path.

## 11a. Resource cleanup: `using`

```
using f = fs.open("data.txt") {
    print(f.read())
}               // f.close() runs here, also on early return/break
```

`using name = expr { body }` binds `name` for `body` and calls
`name.close()` (or `dispose()` for tensors) when the block exits, like a
`defer` registered at the start of the block. Memory is otherwise managed by
the garbage collector; `using` is for resources whose release time matters.

## 11b. WebAssembly exports

`export func name(params): R { ... }` marks a top-level function as callable
from JavaScript on the wasm32 target (on native targets `export` has no
effect). Parameters and result must be integers, floats, `bool` or `string`;
the function must not be generic.

## 12. Program execution

Top-level statements run in order (imported files first); then, if a
function `main()` exists, it is called. The process exits with code 0, the
code passed to `os.exit(n)`, or 2 after a panic.
