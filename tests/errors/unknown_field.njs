// expect-error: struct `User` has no field `nmae`
// expect-error: did you mean `name`?
struct User { name: string }
let u = User { name: "x" }
print(u.nmae)
