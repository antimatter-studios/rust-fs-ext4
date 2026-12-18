### Changed

- **The C ABI is behind an `ffi` feature, off by default** (#641). `capi`
  and rust-fs-core's `ffi` module beneath it compile only with
  `features = ["ffi"]`, so a Rust crate depending on this one no longer
  links a second copy of core's `fs_core_*` symbols. A consumer of the C
  ABI (the static library and `include/fs_ext4.h`) must now ask for
  `ffi`; `chore staticlib` does. The crate adopts rust-fs-core 0.7.1, and
  `chore check:c-abi-symbols` checks the built archive against both
  headers with `scripts/check-ffi-symbols.sh`.
