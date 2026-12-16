// expect-error: does not implement interface `Shape`: missing method `area`
interface Shape { func area(): float64 }
struct Sq { s: float64 }
let s: Shape = Sq { s: 1 }
