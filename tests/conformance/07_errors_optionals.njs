func divide(a: float64, b: float64): (float64, error) {
    if b == 0 {
        return 0, error("Division by zero")
    }
    return a / b, nil
}
let q, err = divide(10, 4)
print(q, err)
let _, e2 = divide(1, 0)
if e2 != nil {
    print("failed:", e2, e2.message())
}
func parse(s: string): (int, error) {
    let v, err = s.toInt()
    if err != nil {
        return 0, err
    }
    return v * 2, nil
}
print(parse("21"))
let bad, perr = parse("x1")
print(bad, perr)
let username: string? = nil
print(username ?? "Guest", username == nil)
username = "nova"
print(username ?? "Guest")
func find(xs: int[], target: int): int? {
    for i, x in xs {
        if x == target {
            return i
        }
    }
    return nil
}
let idx = find([5, 6, 7], 7)
if idx != nil {
    print("found at", idx + 0)
}
let missing = find([1], 9)
if missing == nil {
    print("not found")
}
func firstChar(s: string?): string {
    if s == nil {
        return "?"
    }
    return s.charAt(0)
}
print(firstChar(nil), firstChar("zeta"))
