func makeCounter(): func(): int {
    let n = 0
    return () => {
        n += 1
        return n
    }
}
let a = makeCounter()
let b = makeCounter()
a()
a()
print(a(), b())

// closures share captured variables by reference
let total = 0
let add = (x: int) => {
    total += x
}
add(5)
add(10)
print(total)
total = 100
add(1)
print(total)

// each loop iteration has its own binding
let fs: (func(): int)[] = []
for i in 0..3 {
    fs.push(() => i * 10)
}
for f in fs {
    print(f())
}

// nested capture through two levels
func outer(): func(): func(): string {
    let msg = "deep"
    return () => () => msg + "!"
}
print(outer()()())
