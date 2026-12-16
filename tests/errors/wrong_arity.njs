// expect-error: function `add` expects 2 arguments, found 3
func add(a: int, b: int): int { return a + b }
print(add(1, 2, 3))
