let ch = chan<int>(1024)
let n = 1000000
spawn {
    for i in 0..n {
        ch.send(i)
    }
    ch.close()
}
let s = 0
for v in ch {
    s += v
}
print(s)
