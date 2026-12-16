func add(a: int, b: int): int {
    return a + b
}
let multiply = (a: int, b: int) => a * b
func fib(n: int): int {
    if n < 2 {
        return n
    }
    return fib(n - 1) + fib(n - 2)
}
func isEven(n: int): bool {
    if n == 0 { return true }
    return isOdd(n - 1)
}
func isOdd(n: int): bool {
    if n == 0 { return false }
    return isEven(n - 1)
}
func sum(...xs: int): int {
    let s = 0
    for x in xs {
        s += x
    }
    return s
}
func apply(f: func(int): int, v: int): int {
    return f(v)
}
func compose(f: func(int): int, g: func(int): int): func(int): int {
    return x => f(g(x))
}
func minmax(xs: int[]): (int, int) {
    let lo = xs[0]
    let hi = xs[0]
    for x in xs {
        lo = math.min(lo, x)
        hi = math.max(hi, x)
    }
    return lo, hi
}
print(add(10, 20), multiply(6, 7), fib(20))
print(isEven(10), isOdd(7))
print(sum(), sum(1), sum(1, 2, 3, 4))
print(apply(x => x * x, 9), apply(add(1, 2) > 2 ? (x: int) => x + 1 : (x: int) => x - 1, 10))
let inc = (x: int) => x + 1
let dbl = (x: int) => x * 2
print(compose(inc, dbl)(5), compose(dbl, inc)(5))
let lo, hi = minmax([4, -2, 9, 3])
print(lo, hi)
let f = add
print(f(2, 3))
func nested(): int {
    func helper(v: int): int {
        return v * 3
    }
    return helper(4)
}
print(nested())
