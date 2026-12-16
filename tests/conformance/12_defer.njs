func work(name: string): int {
    defer print("first deferred registered, runs last", name)
    defer print("second deferred registered, runs first")
    print("working")
    if name == "early" {
        return 1
    }
    for i in 0..2 {
        defer print("loop defer", i)
    }
    return 2
}
print(work("early"))
print(work("full"))
func args(): int {
    let x = 1
    defer print("deferred sees evaluated arg", x)
    x = 2
    return x
}
print(args())
