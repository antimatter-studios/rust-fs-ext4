### Fixed

- A release attests the `.crate` it published: the crate is packaged before `cargo publish`, checked against the checksum crates.io serves, and attested even on a re-run whose publish already succeeded (#776).

### Added

- Releases carry a linux-arm64 CLI tarball, from rust-fs-core 0.7.1's release-cli.
