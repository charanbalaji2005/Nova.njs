// NovaJS compiled to WebAssembly: exported functions are callable from JavaScript.
struct Point {
    x: float
    y: float
}

func dist(a: Point, b: Point): float {
    let dx = a.x - b.x
    let dy = a.y - b.y
    return math.sqrt(dx * dx + dy * dy)
}

export func add(a: i32, b: i32): i32 {
    return a + b
}

export func fib(n: int): int {
    if n < 2 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}

export func greet(name: string): string {
    return "Hello, " + name + "! (from NovaJS/wasm)"
}

export func wordCount(text: string): int {
    let counts: map<string, int> = {}
    for w in text.split(" ") {
        if w != "" {
            counts[w] = counts[w] + 1
        }
    }
    return len(counts)
}

let xs = [5, 3, 9, 1, 7]
xs.sort()
println("sorted:", xs)
println("dist:", dist(Point{x: 0.0, y: 0.0}, Point{x: 3.0, y: 4.0}))
println("sqrt(2) =", math.sqrt(2.0), "f32:", float32(0.1))
let m: map<string, int> = {"a": 1, "b": 2}
m["c"] = 3
for k, v in m {
    println(k, "=>", v)
}
println("fib(20) =", fib(20))
