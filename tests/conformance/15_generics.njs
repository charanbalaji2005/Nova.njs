func identity<T>(x: T): T {
    return x
}
func mapAll<T, U>(xs: T[], f: func(T): U): U[] {
    let out: U[] = []
    for x in xs {
        out.push(f(x))
    }
    return out
}
struct Pair<A, B> {
    first: A
    second: B
}
func swap<A, B>(p: Pair<A, B>): Pair<B, A> {
    return Pair<B, A> { first: p.second, second: p.first }
}
struct Stack<T> {
    items: T[]
}
func (s: Stack<T>) push(v: T) {
    s.items.push(v)
}
func (s: Stack<T>) pop(): T {
    return s.items.pop()
}
func (s: Stack<T>) size(): int {
    return len(s.items)
}
print(identity(5), identity("s"), identity(true))
print(mapAll([1, 2, 3], x => `#${x}`), mapAll(["a", "bb"], s => len(s)))
let p = Pair { first: 1, second: "one" }
print(swap(p), swap(swap(p)).first)
let st = Stack<int> { items: [] }
st.push(1)
st.push(2)
st.push(3)
print(st.pop(), st.size())
func sumAll<T: Numeric>(xs: T[]): T {
    let s: T = xs[0] - xs[0]
    for x in xs {
        s += x
    }
    return s
}
print(sumAll([1, 2, 3]), sumAll([0.5, 0.25]))
