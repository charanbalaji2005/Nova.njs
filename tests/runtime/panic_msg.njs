// exit: 2
func check(v: int) {
    if v < 0 {
        panic(`negative value: ${v}`)
    }
}
check(3)
print("ok")
check(-1)
