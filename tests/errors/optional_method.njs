// expect-error: cannot call `toUpper` on an optional value
func f(s: string?) { print(s.toUpper()) }
