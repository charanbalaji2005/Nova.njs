# Contributing to NovaJS

1. Build: `cargo build --release` (needs Rust ≥ 1.80 and clang ≥ 15).
2. Run everything in `docs/TESTING.md` before sending a change.
3. Every bug fix comes with a regression test (`tests/conformance`,
   `tests/runtime` or `tests/errors`).
4. Every new language feature needs: parser + checker + backend support,
   a conformance test with a `.out` file, an entry in `SPECIFICATION.md`
   and a row in `docs/STATUS.md`. Do not mark a feature ✅ unless its tests
   pass and it is documented.
5. New runtime functions must be added to `crates/nova-llvm/src/runtime_abi.rs`
   (the `abi_names_exist` test checks the two stay in sync).
6. Performance claims need numbers from `benchmarks/run.py` or
   `research/analyze.py`; never estimate.
7. Formatting: `cargo fmt`; lints: `cargo clippy --release`.
