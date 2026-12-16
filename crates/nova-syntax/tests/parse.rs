use nova_syntax::parser::parse;
use nova_syntax::printer::dump_module;

fn ok(src: &str) -> String {
    let mut id = 0;
    let (m, d) = parse(src, 0, &mut id);
    assert!(d.is_empty(), "unexpected diagnostics for {src:?}: {d:#?}");
    dump_module(&m)
}

fn errs(src: &str) -> usize {
    let mut id = 0;
    parse(src, 0, &mut id).1.len()
}

#[test]
fn spec_examples_parse() {
    ok("let name = \"Charan\"\nlet age: int = 21\nconst PI = 3.14159\ncount := 100\ncount += 10\n");
    ok("func add(a: int, b: int): int {\n    return a + b\n}\nlet square = (x: int) => x * x\nprint(add(10, 20))\nprint(square(5))\n");
    ok("for i := 0; i < 10; i++ {\n print(i)\n}\nfor value in [10, 20, 30] {\n print(value)\n}\nif age >= 18 {\n print(\"Adult\")\n} else {\n print(\"Minor\")\n}\n");
    ok("struct User {\n name: string\n age: int\n active: bool = true\n}\nlet user = User {\n name: \"Charan\",\n age: 21,\n active: true\n}\n");
    ok("interface Drawable {\n func draw()\n}\n");
    ok("let data, err = fs.read(\"data.txt\")\nif err != nil {\n print(err)\n}\n");
    ok("let channel = chan<int>(10)\nspawn {\n channel.send(100)\n}\nlet value = channel.receive()\n");
    ok("let result = accelerate(gpu) {\n a @ b\n}\nlet r2 = accelerate {\n a @ b\n}\n");
    ok("func max<T: Comparable>(a: T, b: T): T {\n return a > b ? a : b\n}\nprint(max<int>(1, 2))\n");
    ok("func (user: User) greet(): string {\n return `Hello ${user.name}`\n}\n");
    ok("match status {\n 200 => print(\"Success\")\n 404 => print(\"Not found\")\n _ => print(\"Unknown\")\n}\n");
    ok("let username: string? = nil\nlet displayName = username ?? \"Guest\"\n");
    ok("func divide(a: float64, b: float64): (float64, error) {\n if b == 0 {\n  return 0, error(\"Division by zero\")\n }\n return a / b, nil\n}\n");
    ok("app.get(\"/\", (req, res) => {\n res.json({\n  message: \"Hello NovaJS\",\n  status: 200\n })\n})\n");
    ok("a, b = b, a\nx := y >> 2\nlet c: chan<chan<int>> = nil\n");
    ok("for i in 0..10 {\n}\nwhile running {\n process()\n}\ngroup {\n spawn a()\n}\n");
}

#[test]
fn precedence() {
    let d = ok("x := 1 + 2 * 3 - 4 / 2\n");
    assert!(d.contains("(- (+ 1 (* 2 3)) (/ 4 2))"), "{d}");
    let d = ok("x := a < b && c || !d\n");
    assert!(d.contains("(|| (&& (< a b) c) (! d))"), "{d}");
    let d = ok("x := 0..n + 1\n");
    assert!(d.contains("(.. 0 (+ n 1))"), "{d}");
    let d = ok("x := a ?? b ? 1 : 2\n");
    assert!(d.contains("(? (?? a b) 1 2)"), "{d}");
}

#[test]
fn error_recovery_reports_multiple_errors() {
    assert!(errs("let = 5\nlet y = )\nlet z = 3\n") >= 2);
    assert_eq!(errs("func f() {\n let x = 1 +\n}\n"), 1);
}
