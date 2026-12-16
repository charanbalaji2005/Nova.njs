fn main(){ let n = std::hint::black_box(50_000_000i64); let mut s: i64 = 0; for i in 0..n { let m = i % 1000; s += m * m % 7; } println!("{}", s); }
