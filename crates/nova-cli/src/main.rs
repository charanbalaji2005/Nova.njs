//! `nova` — the NovaJS command-line interface.
#![allow(
    clippy::result_unit_err,
    clippy::needless_range_loop,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::cloned_ref_to_slice_refs,
    clippy::wrong_self_convention,
    clippy::new_without_default,
    clippy::large_enum_variant
)]

mod commands;
mod dap;
mod driver;
mod lint;
mod lsp;
mod pm;
mod pmcmd;
mod registry;
mod wasm;

use std::process::ExitCode;

fn main() -> ExitCode {
    // Apple's system clang lacks the wasm backend. Prefer Homebrew LLVM.
    #[cfg(target_os = "macos")]
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let tools = ["/opt/homebrew/opt/llvm/bin", "/opt/homebrew/opt/lld/bin", "/usr/local/opt/llvm/bin", "/usr/local/opt/lld/bin"];
        let dirs = tools.into_iter().map(std::path::PathBuf::from).filter(|p| p.is_dir());
        if let Ok(paths) = std::env::join_paths(dirs.chain(std::env::split_paths(&path))) {
            std::env::set_var("PATH", paths);
        }
    }
    // The Windows LLVM installer can leave its tools off PATH.
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("ProgramFiles") {
        let llvm = std::path::PathBuf::from(root).join(r"LLVM\bin");
        let path = std::env::var_os("PATH").unwrap_or_default();
        if llvm.is_dir() {
            if let Ok(paths) = std::env::join_paths(std::env::split_paths(&path).chain([llvm])) {
                std::env::set_var("PATH", paths);
            }
        }
    }
    // behave like other CLI tools when output is piped into `head`/`grep -q`
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = commands::dispatch(&args);
    ExitCode::from(code.clamp(0, 255) as u8)
}
