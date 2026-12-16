use std::sync::mpsc::sync_channel;
fn main(){ let (tx,rx)=sync_channel::<i64>(1024); let n=1_000_000i64; let h=std::thread::spawn(move||{ for i in 0..n { tx.send(i).unwrap(); } }); let mut s=0i64; for v in rx { s+=v; } h.join().unwrap(); println!("{}",s); }
