// expect-error: may finish without returning a value of type `int`
func f(x: int): int {
    if x > 0 {
        return 1
    }
}
