// Generic data structures and structural interfaces.
interface Shape {
    func area(): float64
    func name(): string
}
struct Square { side: float64 }
struct Circle { radius: float64 }
func (s: Square) area(): float64 { return s.side * s.side }
func (s: Square) name(): string { return "square" }
func (c: Circle) area(): float64 { return math.PI * c.radius * c.radius }
func (c: Circle) name(): string { return "circle" }

struct Stack<T> { items: T[] }
func (s: Stack<T>) push(v: T) { s.items.push(v) }
func (s: Stack<T>) pop(): T? {
    if len(s.items) == 0 {
        return nil
    }
    return s.items.pop()
}

func largest<T: Comparable>(xs: T[]): T {
    let best = xs[0]
    for x in xs {
        if x > best { best = x }
    }
    return best
}

let shapes: Shape[] = [Square { side: 2 }, Circle { radius: 1 }]
for s in shapes {
    print(s.name(), math.round(s.area() * 100.0) / 100.0)
}
let st = Stack<string> { items: [] }
st.push("a")
st.push("b")
print(st.pop() ?? "-", st.pop() ?? "-", st.pop() ?? "empty")
print(largest([3, 9, 4]), largest(["kiwi", "apple"]))
