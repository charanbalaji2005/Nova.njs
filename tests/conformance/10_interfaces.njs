interface Named {
    func name(): string
}
interface Shape {
    Named
    func area(): float64
}
struct Rect { w: float64, h: float64 }
struct Circle { r: float64 }
func (r: Rect) area(): float64 { return r.w * r.h }
func (r: Rect) name(): string { return "rect" }
func (c: Circle) area(): float64 { return 3.0 * c.r * c.r }
func (c: Circle) name(): string { return "circle" }
func describe(s: Shape): string {
    return `${s.name()} with area ${s.area()}`
}
let shapes: Shape[] = [Rect { w: 2, h: 3 }, Circle { r: 2 }]
for s in shapes {
    print(describe(s))
}
print(shapes)
let n: Named = Circle { r: 1 }
print(n.name())
func largest<T: Comparable>(xs: T[]): T {
    let best = xs[0]
    for x in xs {
        if x > best {
            best = x
        }
    }
    return best
}
print(largest([3, 8, 1]), largest(["b", "z", "a"]), largest([1.5, 0.5]))
