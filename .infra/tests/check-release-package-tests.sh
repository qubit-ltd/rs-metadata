#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)
tmp_dir=$(mktemp -d)
archive="$CARGO_TARGET_DIR/package/qubit-metadata-9.98.1-t4-test.crate"
trap 'rm -rf -- "$tmp_dir"; rm -f -- "$archive"' EXIT

test_project="$tmp_dir/rs-metadata"
mkdir -p "$test_project/.infra" "$test_project/../rs-value" "$tmp_dir/bin"
cp "$project_root/.infra/check-release-package.sh" "$test_project/.infra/check-release-package.sh"
cat > "$test_project/Cargo.toml" <<'TOML'
[package]
name = "qubit-metadata"
version = "9.98.1-t4-test"
TOML
printf '[package]\nname = "qubit-value"\n' > "$test_project/../rs-value/Cargo.toml"

cat > "$tmp_dir/bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$FAKE_CARGO_LOG"
if [[ "${FAKE_CARGO_FAIL:-}" == true ]]; then
    exit 29
fi
if [[ "${FAKE_CARGO_NO_ARCHIVE:-}" != true ]]; then
    mkdir -p "$CARGO_TARGET_DIR/package"
    : > "$CARGO_TARGET_DIR/package/qubit-metadata-9.98.1-t4-test.crate"
fi
SH
cat > "$test_project/.infra/check-package-with-registry-deps.sh" <<'SH'
#!/usr/bin/env bash
printf 'registry %s\n' "$*" >> "$RELEASE_CHECK_LOG"
SH
cat > "$test_project/.infra/check-package-with-latest-value-path.sh" <<'SH'
#!/usr/bin/env bash
printf 'latest %s\n' "$*" >> "$RELEASE_CHECK_LOG"
SH
chmod +x "$tmp_dir/bin/cargo" "$test_project/.infra/check-release-package.sh" \
    "$test_project/.infra/check-package-with-registry-deps.sh" \
    "$test_project/.infra/check-package-with-latest-value-path.sh"

export PATH="$tmp_dir/bin:$PATH"
export FAKE_CARGO_LOG="$tmp_dir/cargo.log"
export RELEASE_CHECK_LOG="$tmp_dir/checks.log"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:?CARGO_TARGET_DIR must be set}"

"$test_project/.infra/check-release-package.sh" 9.98.1-t4-test
archive="$CARGO_TARGET_DIR/package/qubit-metadata-9.98.1-t4-test.crate"
value_path=$(cd "$test_project/../rs-value" && pwd -P)
grep -F -- 'package --manifest-path ' "$FAKE_CARGO_LOG" >/dev/null
grep -F -- "registry $archive" "$RELEASE_CHECK_LOG" >/dev/null
grep -F -- "latest $archive $value_path" "$RELEASE_CHECK_LOG" >/dev/null

: > "$FAKE_CARGO_LOG"
: > "$RELEASE_CHECK_LOG"
if FAKE_CARGO_FAIL=true "$test_project/.infra/check-release-package.sh" 9.98.1-t4-test; then
    echo "release package entrypoint did not propagate Cargo failure" >&2
    exit 1
fi
[[ ! -s "$RELEASE_CHECK_LOG" ]] || {
    echo "release package checkers ran after packaging failed" >&2
    exit 1
}

: > "$FAKE_CARGO_LOG"
if "$test_project/.infra/check-release-package.sh" 9.98.2; then
    echo "release package entrypoint accepted a version different from Cargo.toml" >&2
    exit 1
fi
[[ ! -s "$FAKE_CARGO_LOG" ]] || {
    echo "Cargo ran for a version mismatch" >&2
    exit 1
}
echo "release package version routing and failure propagation passed"
