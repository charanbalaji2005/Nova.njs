// Planner evaluation workload: every operation is timed under each explicit
// backend and under the planner (auto). Output: CSV on stdout.
//   op,size,mode,median_ns
let reps = 5
let modes = ["cpu", "simd", "parallel", "auto"]

func median(xs: int[]): int {
    xs.sort()
    return xs[len(xs) / 2]
}

func timeMatmul(n: int, mode: string): int {
    let a = tensor.random(n, n)
    let b = tensor.random(n, n)
    let ts: int[] = []
    for r in 0..reps {
        let t0 = time.now()
        let c = match mode {
            "cpu" => accelerate(cpu) { a @ b }
            "simd" => accelerate(simd) { a @ b }
            "parallel" => accelerate(parallel) { a @ b }
            _ => accelerate { a @ b }
        }
        ts.push(time.now() - t0)
        assert(c.size == n * n)
    }
    return median(ts)
}

func timeAdd(n: int, mode: string): int {
    let a = tensor.random(n)
    let b = tensor.random(n)
    let ts: int[] = []
    for r in 0..reps {
        let t0 = time.now()
        let c = match mode {
            "cpu" => accelerate(cpu) { a + b }
            "simd" => accelerate(simd) { a + b }
            "parallel" => accelerate(parallel) { a + b }
            _ => accelerate { a + b }
        }
        ts.push(time.now() - t0)
        assert(c.size == n)
    }
    return median(ts)
}

func timeSum(n: int, mode: string): int {
    let a = tensor.random(n)
    let ts: int[] = []
    for r in 0..reps {
        let t0 = time.now()
        let s = match mode {
            "cpu" => accelerate(cpu) { a.sum() }
            "simd" => accelerate(simd) { a.sum() }
            "parallel" => accelerate(parallel) { a.sum() }
            _ => accelerate { a.sum() }
        }
        ts.push(time.now() - t0)
        assert(s >= 0.0)
    }
    return median(ts)
}

func heavy(x: float64): float64 {
    let s = x
    for i in 0..40 {
        s = math.sin(s) + math.sqrt(s * s + 1.0)
    }
    return s
}

func timeMap(n: int, mode: string, expensive: bool): int {
    let a = tensor.random(n)
    let ts: int[] = []
    for r in 0..reps {
        let t0 = time.now()
        let c = expensive ? match mode {
            "cpu" => accelerate(cpu) { a.map(x => heavy(x)) }
            "simd" => accelerate(simd) { a.map(x => heavy(x)) }
            "parallel" => accelerate(parallel) { a.map(x => heavy(x)) }
            _ => accelerate { a.map(x => heavy(x)) }
        } : match mode {
            "cpu" => accelerate(cpu) { a.map(x => x * 2.0 + 1.0) }
            "simd" => accelerate(simd) { a.map(x => x * 2.0 + 1.0) }
            "parallel" => accelerate(parallel) { a.map(x => x * 2.0 + 1.0) }
            _ => accelerate { a.map(x => x * 2.0 + 1.0) }
        }
        ts.push(time.now() - t0)
        assert(c.size == n)
    }
    return median(ts)
}

random.seed(1)
for n in [8, 16, 32, 64, 96, 128, 192, 256, 384, 512, 768] {
    for m in modes {
        print(`matmul,${n},${m},${timeMatmul(n, m)}`)
    }
}
for n in [1000, 10000, 100000, 1000000, 4000000] {
    for m in modes {
        print(`add,${n},${m},${timeAdd(n, m)}`)
        print(`sum,${n},${m},${timeSum(n, m)}`)
    }
}
for n in [1000, 10000, 100000, 1000000] {
    for m in modes {
        print(`map_cheap,${n},${m},${timeMap(n, m, false)}`)
        print(`map_heavy,${n / 10},${m},${timeMap(n / 10, m, true)}`)
    }
}
