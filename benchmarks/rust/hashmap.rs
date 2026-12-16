use std::collections::HashMap;
fn main(){ let mut c:HashMap<i64,i64>=HashMap::new(); for i in 0..1_000_000i64 { *c.entry((i*7919)%100003).or_insert(0)+=1; } let mut hits=0i64; for i in 0..1_000_000i64 { if let Some(v)=c.get(&i) { hits+=v; } } println!("{} {}", c.len(), hits); }
