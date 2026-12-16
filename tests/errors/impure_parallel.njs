// expect-error: cannot run this closure in parallel: it has side effects (prints output)
let xs = [1, 2, 3]
let ys = accelerate(parallel) { xs.map(x => { print(x); return x * 2 }) }
