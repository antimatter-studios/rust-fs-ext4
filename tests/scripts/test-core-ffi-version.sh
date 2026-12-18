#!/usr/bin/env bash
# ext4 enables core's ffi feature behind its own off-by-default ffi
# feature and adopts rust-fs-core 0.7.1 (#641). Fresh resolves stay on
# that exact release in the dependency section.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo/Cargo.toml" <<'PY'
import sys
import tomllib

with open(sys.argv[1], "rb") as manifest:
    dependency = tomllib.load(manifest)["dependencies"]["rust-fs-core"]
requirement = dependency["version"]
if requirement != "=0.7.1":
    sys.exit(f"FAIL  rust-fs-core requirement {requirement!r} must pin =0.7.1 for fs_core::ffi")
print("PASS  fresh resolves stay on rust-fs-core =0.7.1 for fs_core::ffi")
PY
