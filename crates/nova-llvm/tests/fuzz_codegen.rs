//! Every mutant that type-checks must also lower to LLVM IR without a
//! backend panic, and the conformance programs themselves must lower.
use nova_syntax::parser::parse;

#[test]
fn codegen_survives_mutations() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/conformance");
    let mut seed: u64 = 4242;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut lowered = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().extension().is_none_or(|x| x != "njs") {
            continue;
        }
        let src = std::fs::read_to_string(e.path()).unwrap();
        let words: Vec<&str> = src.split_inclusive(|c: char| !c.is_alphanumeric()).collect();
        for k in 0..150 {
            let mut w = words.clone();
            if k > 0 {
                for _ in 0..1 + (next() % 3) {
                    let i = (next() as usize) % w.len();
                    let j = (next() as usize) % w.len();
                    match next() % 3 {
                        0 => w[i] = w[j],
                        1 => {
                            w.remove(i);
                        }
                        _ => w.swap(i, j),
                    }
                }
            }
            let s: String = w.concat();
            let mut id = 0;
            let (m, d) = parse(&s, 0, &mut id);
            if !d.is_empty() {
                continue;
            }
            let (p, d) = nova_sema::check(&m);
            if d.iter().any(|d| d.level == nova_syntax::Level::Error) {
                assert!(k > 0, "conformance program {:?} failed to check", e.path());
                continue;
            }
            let ir = nova_llvm::generate(&p, Default::default());
            assert!(ir.contains("define i32 @main"));
            lowered += 1;
        }
    }
    assert!(lowered > 20, "too few programs lowered ({lowered})");
}
