// expect-error: closures cannot capture the method receiver `p`
struct P { x: int }
func (p: P) f(): func(): int { return () => p.x }
