random.seed(7)
let a = tensor.random(1024, 1024)
let b = tensor.random(1024, 1024)
let c = accelerate { a @ b }
print(c.shape, c.sum() > 0.0)
