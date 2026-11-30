#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)
tmp_dir=$(mktemp -d)
trap 'rm -rf -- "$tmp_dir"' EXIT
mkdir -p "$tmp_dir/bin"
cat > "$tmp_dir/bin/cargo" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
count=$(($(wc -l < "$FAKE_CARGO_LOG") + 1))
printf '%s\n' "$*" >> "$FAKE_CARGO_LOG"
if [[ "${FAKE_CARGO_FAIL_AT:-}" == "$count" ]]; then
    exit 23
fi
SH
chmod +x "$tmp_dir/bin/cargo"

run_hook() {
    local log=$1
    shift
    : > "$log"
    PATH="$tmp_dir/bin:$PATH" \
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:?CARGO_TARGET_DIR must be set}" \
        FAKE_CARGO_LOG="$log" "$@" \
        "$project_root/.infra/project-ci-check.local.sh"
}

success_log="$tmp_dir/success.log"
run_hook "$success_log" env
[[ $(wc -l < "$success_log") -eq 20 ]] || {
    echo "expected 18 source consumers and 2 benchmark checks" >&2
    exit 1
}
[[ $(grep -c -- 'patch.crates-io.qubit-metadata.path=' "$success_log") -eq 18 ]] || {
    echo "source consumers did not patch the checkout package" >&2
    exit 1
}
grep -F -- '--no-default-features --features filter --bench metadata_benchmarks' "$success_log" >/dev/null
grep -F -- '--no-default-features --features schema --bench metadata_benchmarks' "$success_log" >/dev/null
if grep -F -- 'package' "$success_log" >/dev/null; then
    echo "project hook invoked package verification" >&2
    exit 1
fi

failure_log="$tmp_dir/failure.log"
if run_hook "$failure_log" env FAKE_CARGO_FAIL_AT=19; then
    echo "project hook did not propagate a Cargo failure" >&2
    exit 1
fi
[[ $(wc -l < "$failure_log") -eq 19 ]] || {
    echo "project hook continued after Cargo failure" >&2
    exit 1
}

if grep -Eq 'config\.toml|glob\(' "$project_root/.infra/project-ci-check.local.sh"; then
    echo "project hook must not create a checkout Cargo config or discover archives by glob" >&2
    exit 1
fi
grep -F -- 'archive="$CARGO_TARGET_DIR/package/qubit-metadata-$version.crate"' "$project_root/.infra/check-release-package.sh" >/dev/null
grep -F -- 'check-package-with-registry-deps.sh" "$archive"' "$project_root/.infra/check-release-package.sh" >/dev/null
if grep -Eq 'glob\(|qubit-metadata-\*' "$project_root/.infra/check-release-package.sh"; then
    echo "release package entrypoint must use the explicitly requested version" >&2
    exit 1
fi
echo "project CI hook routing and Cargo failure propagation passed"
