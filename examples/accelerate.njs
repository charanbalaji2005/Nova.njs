// Adaptive hardware acceleration. Run with --explain-acceleration to see
// which backend the planner picked for each operation and why.
random.seed(42)
let a = tensor.random(256, 256)
let b = tensor.random(256, 256)

let auto = accelerate { a @ b }              // planner decides
let cpu = accelerate(cpu) { a @ b }          // force sequential
let par = accelerate(parallel) { a @ b }     // force multicore
print("shape:", auto.shape)
print("backends agree:", (auto - cpu).abs().max() < 1e-9 && (par - cpu).abs().max() < 1e-9)

// only pure closures may run in parallel; the compiler checks this
let xs: float64[] = []
for i in 0..100000 {
    xs.push(float64(i))
}
let roots = accelerate { xs.map(x => math.sqrt(x)) }
print("sqrt(99999) =", math.round(roots[99999] * 1000.0) / 1000.0)

let activations = accelerate { (a @ b).relu().mean() }
print("mean activation > 0:", activations > 0.0)
