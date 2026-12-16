let parts: string[] = []
for i in 0..300000 {
    parts.push(`item-${i}`)
}
let s = parts.join(",")
let upper = s.toUpper()
print(len(s), upper.contains("ITEM-299999"), s.split(",").length)
