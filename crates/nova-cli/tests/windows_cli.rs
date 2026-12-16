#![cfg(windows)]

use std::process::Command;

#[test]
fn run_and_compile_with_windows_paths() {
    let dir = std::env::temp_dir().join(format!("nova cli #{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("hello.njs"), "print(42)\n").unwrap();
    for args in [
        &["hello.njs"][..],
        &["run", "hello.njs"],
        &["compile", "hello.njs", "-o", "out"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_nova"))
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        if args[0] != "compile" {
            assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), "42");
        }
    }
    assert!(dir.join("out/hello.wasm").is_file());
    std::fs::remove_dir_all(dir).unwrap();
}
