// env: NOVA_MEMORY_LIMIT=20000000
// exit: 2
// keeping everything alive must hit the configured limit, not exhaust the machine
let keep: string[] = []
for i in 0..10000000 {
    keep.push(`retained string number ${i}`)
}
print(len(keep))
