// The example from README.md (kept in sync by hand; tested by `nova test examples`).
struct User {
    name: string
    age: int
}

func (u: User) greet(): string {
    return `Hello ${u.name}`
}

func divide(a: float64, b: float64): (float64, error) {
    if b == 0 {
        return 0, error("division by zero")
    }
    return a / b, nil
}

let users = [User { name: "Ada", age: 36 }, User { name: "Linus", age: 21 }]
for u in users {
    print(u.greet())
}

let q, err = divide(1, 0)
if err != nil {
    print("error:", err)
}

let results = chan<int>(10)
group {
    for i in 1..4 {
        spawn { results.send(i * i) }
    }
}

let a = tensor.random(512, 512)
let b = tensor.random(512, 512)
let c = accelerate { a @ b }      // planner picks cpu / simd / parallel
print(c.shape)
