enum Color { Red, Green, Blue }
func describe(c: Color): string {
    return match c {
        Color.Red => "warm"
        Color.Green | Color.Blue => "cool"
    }
}
print(describe(Color.Red), describe(Color.Blue), Color.Green)
let status = 404
match status {
    200 => print("Success")
    404 => print("Not found")
    _ => print("Unknown")
}
func classify(n: int): string {
    return match n {
        0 => "zero"
        1..10 => "small"
        x if n < 0 => "negative"
        _ => "large"
    }
}
print(classify(0), classify(5), classify(-3), classify(100))
let word = "nova"
let kind = match word { "js" => 1, "nova" => 2, _ => 0 }
print(kind)
let flag = true
print(match flag { true => "yes", false => "no" })
let colors = [Color.Red, Color.Blue]
print(colors, int(Color.Blue))
