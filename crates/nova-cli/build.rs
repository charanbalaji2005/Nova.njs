// Records the LLVM version of the rustc that builds the runtime, so that
// `nova build --lto` can tell whether clang can read the runtime's bitcode.
fn main() {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let v = std::process::Command::new(rustc)
        .arg("-vV")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("LLVM version: ").map(str::to_string)))
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=NOVA_RUSTC_LLVM={v}");
    println!("cargo:rerun-if-changed=build.rs");
}
