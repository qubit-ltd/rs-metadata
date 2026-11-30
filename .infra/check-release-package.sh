#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 || ! "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][A-Za-z0-9.-]+)?$ ]]; then
    echo "usage: $0 <package-version>" >&2
    exit 2
fi
version=$1
project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
: "${CARGO_TARGET_DIR:?CARGO_TARGET_DIR must point to the configured Cargo target directory}"

python3 - "$project_root/Cargo.toml" "$version" <<'PYCODE'
import pathlib
import sys
import tomllib

with pathlib.Path(sys.argv[1]).open("rb") as manifest:
    actual = tomllib.load(manifest)["package"]["version"]
if actual != sys.argv[2]:
    raise SystemExit(f"requested package version {sys.argv[2]} does not match Cargo.toml version {actual}")
PYCODE

cargo package --manifest-path "$project_root/Cargo.toml" --allow-dirty --no-verify
archive="$CARGO_TARGET_DIR/package/qubit-metadata-$version.crate"
[[ -f "$archive" ]] || {
    echo "error: expected Cargo package archive at $archive" >&2
    exit 1
}
value_path=$(cd "$project_root/../rs-value" && pwd -P)
[[ -f "$value_path/Cargo.toml" ]] || {
    echo "error: registered qubit-value source is unavailable at $value_path" >&2
    exit 2
}
"$project_root/.infra/check-package-with-registry-deps.sh" "$archive"
"$project_root/.infra/check-package-with-latest-value-path.sh" "$archive" "$value_path"
