struct Rec { id: int, name: string, score: float64, tags: string[] }
let rs: Rec[] = []
for i in 0..100000 {
    rs.push(Rec { id: i, name: `user${i}`, score: float64(i % 100) * 0.5, tags: ["a", "b"] })
}
print(len(json.encode(rs)))
