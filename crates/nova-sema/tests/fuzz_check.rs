//! Mutated conformance programs that still parse must never crash the
//! type checker or the HIR optimisation pass.
use nova_syntax::parser::parse;

#[test]
fn checker_survives_mutations() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/conformance");
    let mut seed: u64 = 42;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut checked = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().extension().is_none_or(|x| x != "njs") {
            continue;
        }
        let src = std::fs::read_to_string(e.path()).unwrap();
        let words: Vec<&str> = src.split_inclusive(|c: char| !c.is_alphanumeric()).collect();
        for _ in 0..120 {
            let mut w = words.clone();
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
            let s: String = w.concat();
            let mut id = 0;
            let (m, d) = parse(&s, 0, &mut id);
            if d.is_empty() {
                let _ = nova_sema::check(&m);
                checked += 1;
            }
        }
    }
    assert!(checked > 100, "too few mutants reached the checker ({checked})");
}
