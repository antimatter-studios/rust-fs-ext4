## Interfaces

| C ABI behind the `ffi` feature | Experimental; `capi` and rust-fs-core's `ffi` module beneath it compile only with `features = ["ffi"]`, so a Rust crate depending on this one links no second copy of core's `fs_core_*` symbols; a C consumer asks for `ffi`, and `chore staticlib` builds every function the headers declare | Unreleased (#641) | #641 | `tests/ffi_is_opt_in.rs`, `chore check:c-abi-symbols` |
