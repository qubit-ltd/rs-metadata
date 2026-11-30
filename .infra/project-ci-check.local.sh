#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
package_tmp=$(mktemp -d)
config_file="$project_root/.cargo/config.toml"
created_config=false
cleanup() {
    rm -rf -- "$package_tmp"
    if [[ "$created_config" == true ]]; then
        rm -- "$config_file"
        rmdir -- "$(dirname "$config_file")" 2>/dev/null || true
    fi
}
trap cleanup EXIT

if [[ -e "$config_file" || -L "$config_file" ]]; then
    [[ ! -L "$config_file" && -f "$config_file" ]] || {
        echo "error: existing $config_file must be a regular non-symlink file" >&2
        exit 2
    }
    grep -F -- 'qubit-datatype = { path = "../rs-datatype" }' "$config_file" >/dev/null || {
        echo "error: existing $config_file lacks the local qubit-datatype patch" >&2
        exit 2
    }
    grep -F -- 'qubit-value = { path = "../rs-value" }' "$config_file" >/dev/null || {
        echo "error: existing $config_file lacks the local qubit-value patch" >&2
        exit 2
    }
else
    mkdir -p -- "$(dirname "$config_file")"
    cat > "$config_file" <<'TOML'
[patch.crates-io]
qubit-datatype = { path = "../rs-datatype" }
qubit-value = { path = "../rs-value" }
TOML
    created_config=true
fi

python3 -c 'import sys; raise SystemExit(sys.version_info < (3, 12))' || {
    echo "error: Python 3.12 or later is required to safely extract the package" >&2
    exit 2
}

bash "$project_root/.infra/tests/check-package-with-registry-deps-tests.sh"
cargo package --manifest-path "$project_root/Cargo.toml" --allow-dirty --no-verify
python3 - "$package_tmp" <<'PYCODE'
import pathlib
import os
import sys
import tarfile

base = pathlib.Path(sys.argv[1])
archives = list((pathlib.Path(os.environ['CARGO_TARGET_DIR']) / 'package').glob('qubit-metadata-*.crate'))
assert len(archives) == 1, archives
with tarfile.open(archives[0]) as archive:
    members = archive.getmembers()
    roots = {pathlib.PurePosixPath(member.name).parts[0] for member in members}
    assert len(roots) == 1, roots
    root = roots.pop()
    names = {member.name for member in members}
    assert f'{root}/tests/support/bounded_encode.rs' in names, 'package missing the shared bounded-encoding oracle'
    assert not any(name.endswith('.tar.gz') for name in names), 'package includes raw benchmark archives'
    assert f'{root}/doc/design.md' in names
    assert f'{root}/doc/design.zh_CN.md' in names
    assert f'{root}/fuzz/Cargo.toml' not in names
    assert not any(name.startswith(f'{root}/fuzz/fuzz_targets/') for name in names)
    destination = base / 'unpacked'
    destination.mkdir()
    archive.extractall(destination, filter='data')
(base / 'package-root').write_text(str(destination / root))
(base / 'package-archive').write_text(str(archives[0]))
PYCODE

package_root=$(cat "$package_tmp/package-root")
python3 "$project_root/.infra/tests/check-user-guide-consumers-tests.py"
python3 "$project_root/.infra/tests/check-user-guide-consumers.py" "$package_root"
cargo test --manifest-path "$package_root/Cargo.toml" --locked --no-default-features --features json --test metadata_fuzz_roundtrip_tests
cargo test --manifest-path "$package_root/Cargo.toml" --locked --all-features --all-targets
