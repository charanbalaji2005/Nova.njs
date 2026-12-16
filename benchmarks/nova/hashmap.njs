let counts: map<int, int> = {}
for i in 0..1000000 {
    let k = (i * 7919) % 100003
    counts[k] += 1
}
let hits = 0
for i in 0..1000000 {
    if counts.has(i) {
        hits += counts[i]
    }
}
print(len(counts), hits)
