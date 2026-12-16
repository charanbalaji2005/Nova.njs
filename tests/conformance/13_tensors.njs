let a = tensor.from([1.0, 2.0, 3.0, 4.0], [2, 2])
let b = tensor.eye(2)
print(a, a.shape, a.size, a.rank)
print(a @ b, a + b, a - 1.0, 2.0 * a, a / 2.0)
print(a.transpose(), a.sum(), a.mean(), a.max(), a.min(), a.argmax())
print(tensor.from([1.0, 2.0, 3.0], [3]) + tensor.from([10.0, 20.0, 30.0, 40.0, 50.0, 60.0], [2, 3]))
print(a.map(x => x * x), a.get(1, 0), a.reshape(4), a.toArray())
print(tensor.zeros(2, 3), tensor.ones([2]), tensor.full(7.0, 2), tensor.arange(4))
print(tensor.from([1.0, -2.0, 3.0], [3]).relu(), tensor.from([0.0, 0.0], [2]).softmax())
let v = tensor.from([1.0, 2.0, 3.0], [3])
print(v.dot(v), v @ tensor.from([1.0, 0.0, 0.0, 1.0, 1.0, 1.0], [3, 2]))
random.seed(1)
let r = tensor.random(100, 50)
print(r.shape, r.min() >= 0.0, r.max() < 1.0)
let big = tensor.ones(300, 200)
let w = tensor.ones(200, 100)
let cpu = accelerate(cpu) { big @ w }
let par = accelerate(parallel) { big @ w }
let simd = accelerate(simd) { big @ w }
let auto = accelerate { big @ w }
print(cpu.sum(), par.sum(), simd.sum(), auto.sum(), (cpu - par).abs().max())
let m = accelerate(parallel) { tensor.arange(10).map(x => x * 2.0 + 1.0) }
print(m)
let arr: float64[] = [1.0, 4.0, 9.0]
print(accelerate { arr.map(x => math.sqrt(x)) })
