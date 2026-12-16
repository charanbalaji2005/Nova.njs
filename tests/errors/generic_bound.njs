// expect-error: does not satisfy constraint `Comparable`
func max<T: Comparable>(a: T, b: T): T { return a > b ? a : b }
print(max(true, false))
