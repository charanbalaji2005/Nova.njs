// several tasks allocate concurrently and send strings through a channel;
// the collector runs while they work and must not corrupt anything
let out = chan<string>(64)
func producer(id: int, n: int, ch: chan<string>) {
    for i in 0..n {
        let s = `p${id}:${i}:` + "x".repeat(i % 50)
        ch.send(s)
    }
}
let n = 20000
spawn {
    group {
        for p in 0..4 {
            spawn producer(p, n, out)
        }
    }
    out.close()
}
let count = 0
let bad = 0
for s in out {
    let parts = s.split(":")
    let i, err = parts[1].toInt()
    if err != nil || len(parts[2]) != i % 50 {
        bad += 1
    }
    count += 1
}
print(count, bad)
print("collected:", runtime.memory.collections() > 0)
