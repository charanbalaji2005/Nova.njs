// expect-error: non-exhaustive match
// expect-error: missing variant(s): Blue
enum Color { Red, Green, Blue }
let c = Color.Red
let n = match c { Color.Red => 1, Color.Green => 2 }
