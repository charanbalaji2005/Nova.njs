//! NovaJS semantic analysis: name resolution, type checking and lowering to
//! a typed high-level IR (HIR).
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
pub mod check;
pub mod hir;
pub mod opt;
pub mod print;

use nova_syntax::ast::Module;
use nova_syntax::Diagnostic;

/// Type-check a module and lower it to HIR.
pub fn check(m: &Module) -> (hir::Program, Vec<Diagnostic>) {
    let (mut p, d) = check::Checker::new().check_module(m);
    if !d.iter().any(|d| d.level == nova_syntax::Level::Error) {
        opt::promote_globals(&mut p);
    }
    (p, d)
}
