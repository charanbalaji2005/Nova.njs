let s = "Hello, NovaJS"
print(len(s), s.length, s.toUpper(), s.toLower())
print(s.contains("Nova"), s.startsWith("Hell"), s.endsWith("x"), s.indexOf("Nova"))
print(s.substring(7, 11), s[0:5], s.charAt(1), s[1])
print("a,b,,c".split(","), "  pad  ".trim() + "|", "ab".repeat(3))
print(s.replace("l", "L"), "日本語".chars(), len("日本語"))
let n, err = "42".toInt()
let f, ferr = "2.5".toFloat()
print(n + 1, err, f * 2.0, ferr)
print("abc" < "abd", "b" > "a", "x" == "x", "x" != "y")
let name = "world"
print(`Hello ${name}! 2+3=${2 + 3} ${[1, 2]} ${true} ${1.5}`)
print(string(42) + string(1.25) + string(false))
let quote = "say \"hi\"\tnow\\"
print(quote, "\u{1F600}")
let parts: string[] = []
for i in 0..3 {
    parts.push(`p${i}`)
}
print(parts.join("+"))
