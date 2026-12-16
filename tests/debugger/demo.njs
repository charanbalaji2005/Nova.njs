struct Point { x: float64, y: float64 }

func scale(p: Point, k: float64): Point {
    let result = Point { x: p.x * k, y: p.y * k }
    return result
}

func total(xs: int[]): int {
    let sum = 0
    for v in xs {
        sum += v
    }
    return sum
}

let name = "nova"
let p = scale(Point { x: 1.5, y: 2 }, 3)
let t = total([10, 20, 30])
print(name, p, t)
