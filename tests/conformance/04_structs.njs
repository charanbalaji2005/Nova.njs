struct Point {
    x: float64
    y: float64
}
struct User {
    id: uint64
    name: string
    active: bool = true
    tags: string[]
    home: Point
}
func (p: Point) len(): float64 {
    return math.sqrt(p.x * p.x + p.y * p.y)
}
func (p: Point) scale(f: float64) {
    p.x *= f
    p.y *= f
}
func (u: User) greet(): string {
    return `Hello ${u.name}`
}
let p = Point { x: 3, y: 4 }
print(p, p.len())
p.scale(2)
print(p.x, p.y)
let u = User { id: 7, name: "Charan" }
print(u.greet(), u.active, u.tags, u.home)
u.tags.push("admin")
u.home.x = 1.5
print(u)
let users = [User { id: 1, name: "a" }, User { id: 2, name: "b", active: false }]
users[1].name = "bee"
users[0].home.scale(0)
for usr in users {
    print(usr.id, usr.name, usr.active)
}
// value semantics: copies are independent
let q = p
q.x = 100
print(p.x, q.x)
struct Box<T> {
    value: T
}
func (b: Box<T>) get(): T {
    return b.value
}
let bi = Box { value: 42 }
let bs = Box<string> { value: "hi" }
print(bi.get(), bs.get(), bi)
let anon = { kind: "point", x: 1, y: 2.5 }
print(anon.kind, anon.x + 1, anon)
