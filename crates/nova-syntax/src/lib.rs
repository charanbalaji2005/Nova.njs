//! NovaJS front end: source management, diagnostics, lexer, AST and parser.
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
pub mod ast;
pub mod lexer;
pub mod parser;
pub mod printer;
pub mod source;

pub use source::{Diagnostic, Level, SourceMap, Span};
