let s = 0
for i in 0..50000000 {
    let m = i % 1000
    s += m * m % 7
}
print(s)
