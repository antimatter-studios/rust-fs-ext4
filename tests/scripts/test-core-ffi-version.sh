#!/usr/bin/env bash
# A lockfile-free resolve must stay on the Core 0.5 line while ext4 uses
# fs_core::ffi without requesting the feature introduced in Core 0.7 (#773).
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
python3 - "$repo/Cargo.toml" <<'PY'
import sys
import tomllib

with open(sys.argv[1], "rb") as manifest:
    dependency = tomllib.load(manifest)["dependencies"]["rust-fs-core"]
requirement = dependency["version"] if isinstance(dependency, dict) else dependency
if requirement not in {"0.5", "^0.5"}:
    sys.exit(f"FAIL  rust-fs-core requirement {requirement!r} must stay on 0.5 until ext4 opts into ffi")
print("PASS  fresh resolves stay on the Core 0.5 line for fs_core::ffi")
PY
