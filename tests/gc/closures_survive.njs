// closures and their captured cells must survive many collections intact
func makeCounter(start: int): func(): int {
    let n = start
    return () => {
        n += 1
        return n
    }
}
let counters: (func(): int)[] = []
for i in 0..100 {
    counters.push(makeCounter(i * 1000))
}
let junk = ""
for round in 0..50 {
    for i in 0..2000 {
        junk = `garbage ${round} ${i}`
    }
    runtime.gc.collect()
    for c in counters {
        c()
    }
}
let sum = 0
for c in counters {
    sum += c()
}
print(sum, junk)
print(runtime.memory.collections() >= 50)
