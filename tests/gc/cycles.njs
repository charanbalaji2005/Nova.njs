// cyclic garbage: nodes that reference each other through arrays, maps and closures
struct Node { id: int, next: Node[], tags: map<string, int> }
func makeCycle(n: int): int {
    let a = Node { id: n, next: [], tags: {} }
    let b = Node { id: n + 1, next: [a], tags: { x: 1 } }
    a.next.push(b)
    let f = () => a.next[0].id + b.next[0].id
    return f()
}
let total = 0
for i in 0..300000 {
    total += makeCycle(i)
}
runtime.gc.collect()
print(total)
print("live after collect < 2 MiB:", runtime.memory.liveBytes() < 2 * 1024 * 1024)
