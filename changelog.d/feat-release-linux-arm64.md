### Added

- **A linux-arm64 tarball ships with every release.** Beside darwin-arm64 and
  linux-x86_64, each release attaches `rust-fs-ext4-<version>-linux-arm64.tar.gz`
  with the same checksum and attestation. Its packaged `fs.ext4 --version` is run
  on an aarch64 host before the tarball is attached.
