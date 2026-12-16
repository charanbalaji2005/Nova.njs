# Migrating to NovaJS

## From JavaScript / TypeScript

| JavaScript | NovaJS | note |
|---|---|---|
| `let x = 1` / `const y = 2` | same | values are statically typed (inferred) |
| `function f(a, b) { }` | `func f(a: int, b: int): int { }` | parameter types required |
| `(a, b) => a + b` | same (types inferred from context, or `(a: int) => ...`) | |
| `` `hi ${x}` `` | same | |
| `"n=" + 5` | `` `n=${5}` `` or `"n=" + string(5)` | no implicit string conversion |
| `class User { ... }` | `struct User { ... }` + `func (u: User) m() { }` | no inheritance; use interfaces |
| `arr.map / filter / reduce` | same | |
| `obj = { a: 1 }` | same (anonymous struct) or `map<string, T>` literal | |
| `x ?? d`, `x?.y` | `x ?? d`; `?.` is not available | |
| `null`/`undefined` | `nil` with optional types `T?` | |
| `throw` / `try/catch` | return `(T, error)`; `panic` for bugs | |
| `async`/`await` + `Promise` | `async func` / `await` (runs on a task) | no event loop |
| `switch` | `match` | exhaustive for enums |
| npm packages | not supported | no package manager yet |

Numbers: JS has one `number`; NovaJS separates `int` (64-bit, overflow
checked) and `float64`. `7 / 2` is `3` for ints. Convert with `float64(x)`.

## From Go

| Go | NovaJS |
|---|---|
| `x := 1`, `var x int` | `x := 1`, `let x: int` |
| `func f(a int) int` | `func f(a: int): int` |
| `[]int{1, 2}`, `append(xs, v)` | `[1, 2]`, `xs.push(v)` (arrays are references) |
| `map[string]int{}` | `let m: map<string, int> = {}` |
| `type User struct{}` | `struct User {}` |
| `func (u *User) M()` | `func (u: User) m()` — receivers always refer to the caller's value |
| `go f(x)` | `spawn f(x)` |
| `sync.WaitGroup` | `group { ... }` or `sync()` |
| `make(chan int, 10)`, `ch <- v`, `<-ch` | `chan<int>(10)`, `ch.send(v)`, `ch.receive()` |
| `select` | not available yet |
| `defer`, `panic` | same; no `recover` |
| `if err != nil { return err }` | same pattern |
| generics `func F[T any]` | `func f<T>(...)`; constraints `T: Comparable` |
| goroutines (M:N) | tasks are OS threads (1:1) — keep task counts moderate |
