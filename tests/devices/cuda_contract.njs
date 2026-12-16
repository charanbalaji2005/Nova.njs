// test: skip (needs an NVIDIA GPU; run by scripts/cuda_test.sh)
// CUDA backend test through the public language API (needs an NVIDIA GPU).
// Run by scripts/cuda_test.sh; it reports SKIPPED when no GPU is available.
func close(a: float, b: float): bool {
    return math.abs(a - b) <= 1e-9 * (1.0 + math.abs(b))
}
func same(a: tensor, b: tensor): bool {
    let x = a.toArray()
    let y = b.toArray()
    if len(x) != len(y) {
        return false
    }
    for i in 0..len(x) {
        if !close(x[i], y[i]) {
            return false
        }
    }
    return true
}

random.seed(42)
let a = tensor.randn(37, 23)
let b = tensor.randn(23, 41)
let v = tensor.randn(37, 23)

println("available:", device.available("cuda"), "count:", device.count("cuda"))
let g = device.cuda(0)
println("device:", g.name())

// explicit device mode, host-resident inputs
let mm = accelerate(device: "cuda") { a.matmul(b) }
println("matmul:", same(mm, a.matmul(b)), mm.device())
let ew = accelerate(device: "cuda") { (a + v) * 2.0 - v / 3.0 }
println("elementwise:", same(ew, (a + v) * 2.0 - v / 3.0))
let r = accelerate(cuda) { a.relu() }
println("relu:", same(r, a.relu()), "abs:", same(accelerate(cuda) { a.abs() }, a.abs()))
println("sum:", close(accelerate(cuda) { a.sum() }, a.sum()), "max:", accelerate(cuda) { a.max() } == a.max(), "min:", accelerate(cuda) { a.min() } == a.min(), "mean:", close(accelerate(cuda) { a.mean() }, a.mean()))
println("transpose:", same(accelerate(cuda) { a.T }, a.T))
// unsupported on the device: runs on the CPU (reported, not an error)
println("tanh (cpu fallback):", same(accelerate(cuda) { a.tanh() }, a.tanh()))

// residency: data moved to the device stays there across operations
let ad = a.to(g)
let bd = b.to(g)
let chain = (ad.matmul(bd) + 1.0).relu()
println("resident chain:", same(chain, (a.matmul(b) + 1.0).relu()), chain.device())
ad.set(5.0, 0, 0)
let a2 = a.copy()
a2.set(5.0, 0, 0)
println("mutation invalidates device copy:", same(ad.matmul(bd), a2.matmul(b)))
let back = chain.to(device.cpu())
println("back on:", back.device())
