// test: skip (needs NOVA_GPUX_LIB; run by scripts/accel_adapter_test.sh)
// Exercises the accelerator adapter contract through the public language API.
// Run by scripts/accel_adapter_test.sh with NOVA_GPUX_LIB set to the
// reference adapter (CPU memory, not GPUX).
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

println("available:", device.available("gpux"), "count:", device.count("gpux"))
let g = device.gpux(0)
println("device:", g.name())

// explicit device mode, host-resident inputs
let mm = accelerate(device: "gpux") { a.matmul(b) }
println("matmul:", same(mm, a.matmul(b)), mm.device())
let ew = accelerate(device: "gpux") { (a + v) * 2.0 - v / 3.0 }
println("elementwise:", same(ew, (a + v) * 2.0 - v / 3.0))
let r = accelerate(gpux) { a.relu() }
println("relu:", same(r, a.relu()), "abs:", same(accelerate(gpux) { a.abs() }, a.abs()))
println("sum:", close(accelerate(gpux) { a.sum() }, a.sum()), "max:", accelerate(gpux) { a.max() } == a.max(), "min:", accelerate(gpux) { a.min() } == a.min(), "mean:", close(accelerate(gpux) { a.mean() }, a.mean()))
println("transpose:", same(accelerate(gpux) { a.T }, a.T))
// unsupported on the device: runs on the CPU (reported, not an error)
println("tanh (cpu fallback):", same(accelerate(gpux) { a.tanh() }, a.tanh()))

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
