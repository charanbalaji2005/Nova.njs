let jobs = chan<int>(100)
spawn {
    for i := 0; i < 100; i++ {
        jobs.send(i)
    }
    jobs.close()
}
let total = 0
for value in jobs {
    total += value
}
print("total", total)

let results = chan<int>(10)
func square(n: int, out: chan<int>) {
    out.send(n * n)
}
for i in 1..6 {
    spawn square(i, results)
}
sync()
let got: int[] = []
for i in 0..5 {
    got.push(results.receive())
}
got.sort()
print(got)

let done = chan<string>()
group {
    spawn done.send("a")
    spawn {
        let msg = done.receive()
        print("received", msg)
    }
}
print("group finished")

async func slowAdd(a: int, b: int): int {
    time.sleep(10)
    return a + b
}
let f1 = slowAdd(1, 2)
let f2 = slowAdd(10, 20)
print(await f1 + await f2)

func pipeline(n: int): int {
    let src = chan<int>(4)
    let dst = chan<int>(4)
    spawn {
        for i in 0..n {
            src.send(i)
        }
        src.close()
    }
    spawn {
        for v in src {
            dst.send(v * 2)
        }
        dst.close()
    }
    let s = 0
    for v in dst {
        s += v
    }
    return s
}
print("pipeline", pipeline(1000))
