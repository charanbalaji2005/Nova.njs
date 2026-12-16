let n = 256
let a: float64[] = []
let b: float64[] = []
let c: float64[] = []
for i in 0..n * n {
    a.push(float64(i % 13) * 0.5)
    b.push(float64(i % 7) * 0.25)
    c.push(0.0)
}
for i in 0..n {
    for k in 0..n {
        let aik = a[i * n + k]
        for j in 0..n {
            c[i * n + j] += aik * b[k * n + j]
        }
    }
}
let s = 0.0
for v in c {
    s += v
}
print(int(s))
