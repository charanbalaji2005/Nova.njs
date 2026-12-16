//! Deterministic fuzzing: random byte soup, random token soup and mutated
//! real programs must never crash the lexer or parser (errors are fine).
use nova_syntax::parser::parse;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const TOKENS: &[&str] = &[
    "let",
    "const",
    "func",
    "return",
    "if",
    "else",
    "for",
    "in",
    "while",
    "struct",
    "interface",
    "enum",
    "match",
    "spawn",
    "accelerate",
    "chan",
    "async",
    "await",
    "defer",
    "group",
    "(",
    ")",
    "{",
    "}",
    "[",
    "]",
    "<",
    ">",
    ",",
    ".",
    "..",
    ":",
    ":=",
    "=",
    "=>",
    "+",
    "-",
    "*",
    "/",
    "@",
    "?",
    "??",
    "!",
    "&&",
    "||",
    "\n",
    ";",
    "x",
    "User",
    "1",
    "2.5",
    "\"s\"",
    "`t ${x} `",
    "nil",
    "true",
    "int",
    "_",
    "|",
];

fn corpus() -> Vec<String> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/conformance");
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "njs") {
                v.push(std::fs::read_to_string(e.path()).unwrap());
            }
        }
    }
    v
}

#[test]
fn random_bytes_do_not_crash() {
    let mut r = Rng(0x9E3779B97F4A7C15);
    for _ in 0..3000 {
        let n = r.below(200);
        let bytes: Vec<u8> = (0..n).map(|_| (r.next() % 128) as u8).collect();
        let s = String::from_utf8_lossy(&bytes);
        let mut id = 0;
        let _ = parse(&s, 0, &mut id);
    }
}

#[test]
fn random_tokens_do_not_crash() {
    let mut r = Rng(12345);
    for _ in 0..3000 {
        let n = r.below(80);
        let s: Vec<&str> = (0..n).map(|_| TOKENS[r.below(TOKENS.len())]).collect();
        let mut id = 0;
        let _ = parse(&s.join(" "), 0, &mut id);
    }
}

#[test]
fn mutated_programs_do_not_crash() {
    let mut r = Rng(777);
    for src in corpus() {
        for _ in 0..150 {
            let mut b = src.clone().into_bytes();
            for _ in 0..1 + r.below(4) {
                if b.is_empty() {
                    break;
                }
                let i = r.below(b.len());
                match r.below(3) {
                    0 => {
                        b.remove(i);
                    }
                    1 => b.insert(i, b"{}()[];:=,.\"`"[r.below(13)]),
                    _ => {
                        let j = r.below(b.len());
                        b.swap(i, j);
                    }
                }
            }
            let s = String::from_utf8_lossy(&b);
            let mut id = 0;
            let _ = parse(&s, 0, &mut id);
        }
    }
}
