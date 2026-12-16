// variables, constants, short declarations, arithmetic
let name = "Charan"
let age: int = 21
let temperature: float64 = 36.5
const PI = 3.141592653589793
counter := 0
counter += 1
counter *= 10
counter -= 3
counter /= 2
counter %= 4
print(name, age, temperature, PI, counter)
print(7 / 2, 7 % 3, -7 / 2, -7 % 3, 7.0 / 2.0)
print(1 + 2 * 3 - 4 / 2, (1 + 2) * 3, 2 * 3 % 4)
print(0x1F, 0b1010, 1_000_000, 1e3, 2.5e-3)
print(10 & 6, 10 | 6, 10 ^ 6, 1 << 10, -16 >> 2, ~0)
print(true && false, true || false, !true, 3 > 2 == true)
let x: int8 = 100
let y: uint8 = 255
let z: uint = 18446744073709551615
print(x, y, z, int(x) + 100)
print(float64(7) / 2.0, int(3.99), int(-3.99), uint8(300 - 45))
