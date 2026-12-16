let xs = [5, 3, 9, 1]
xs.push(7)
print(xs, len(xs), xs[0], xs.pop(), xs)
xs.sort()
print(xs, xs.contains(9), xs.indexOf(5), xs.indexOf(100))
print(xs.map(x => x * 2), xs.filter(x => x % 2 == 1), xs.reduce((acc, x) => acc + x, 0), xs.sum())
xs.reverse()
print(xs, xs.slice(1, 3), xs[1:], xs[:2])
let ys = xs.copy()
ys[0] = 99
print(xs[0], ys[0])
let matrix = [[1, 2], [3, 4]]
matrix[1][0] = 30
print(matrix, matrix[1][0] + matrix[0][1])
let fl = [3.5, -1.0, 2.25]
fl.sort()
print(fl, fl.sum())
let words = ["pear", "apple", "fig"]
words.sort()
print(words)
let ages: map<string, int> = { alice: 30, bob: 25 }
ages["carol"] = 41
ages["alice"] += 1
print(ages, len(ages), ages["bob"], ages["nobody"], ages.has("carol"))
ages.delete("bob")
print(ages.keys(), ages.values())
for k, v in ages {
    print(k, "=>", v)
}
let byId: map<int, string> = {}
byId[10] = "ten"
byId[2] = "two"
print(byId, byId[10])
let counts: map<string, int> = {}
for w in "a b a c b a".split(" ") {
    counts[w] += 1
}
print(counts)
let empty: int[] = []
print(empty, len(empty))
