// Worker pool with channels, structured groups and async/await.
func worker(id: int, jobs: chan<int>, results: chan<int>) {
    for n in jobs {
        results.send(n * n)
    }
}

let jobs = chan<int>(100)
let results = chan<int>(100)
group {
    for w in 1..5 {
        spawn worker(w, jobs, results)
    }
    for i in 1..21 {
        jobs.send(i)
    }
    jobs.close()
}
results.close()
let total = 0
for r in results {
    total += r
}
print("sum of squares 1..20 =", total)

async func fetchScore(name: string): int {
    time.sleep(5)
    return len(name) * 10
}
let a = fetchScore("nova")
let b = fetchScore("accelerate")
print("scores:", await a, await b)
