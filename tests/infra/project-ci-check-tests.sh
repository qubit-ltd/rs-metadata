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
case "${FAKE_CARGO_FAIL_MATCH:-}" in
    clippy) [[ "$*" == clippy\ * ]] && exit 23 ;;
    filter) [[ "$*" == *'--features filter --bench metadata_benchmarks'* ]] && exit 23 ;;
    schema) [[ "$*" == *'--features schema --bench metadata_benchmarks'* ]] && exit 23 ;;
    json-source) [[ "$*" == run\ *'json-source-consumer/Cargo.toml'* ]] && exit 23 ;;
esac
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
        FAKE_CARGO_LOG="$log" PROJECT_CI_CHECK_TESTING=1 "$@" \
        "$project_root/.infra/bin/project-ci-check.sh"
}

success_log="$tmp_dir/success.log"
run_hook "$success_log" env
[[ $(wc -l < "$success_log") -eq 22 ]] || {
    echo "expected 18 source consumers, JSON-only Clippy, 2 benchmark checks, and the JSON source identity fixture" >&2
    exit 1
}
[[ $(grep -c -- 'patch.crates-io.qubit-metadata.path=' "$success_log") -eq 18 ]] || {
    echo "source consumers did not patch the checkout package" >&2
    exit 1
}
grep -F -- '--no-default-features --features filter --bench metadata_benchmarks' "$success_log" >/dev/null
grep -F -- '--no-default-features --features schema --bench metadata_benchmarks' "$success_log" >/dev/null
[[ $(sed -n '19p' "$success_log") == 'clippy --locked --no-default-features --features json --all-targets -- -D warnings' ]] || {
    echo "JSON-only Clippy did not follow the 18 checkout consumers" >&2
    exit 1
}
[[ $(sed -n '20p' "$success_log") == 'check --locked --no-default-features --features filter --bench metadata_benchmarks' ]] || {
    echo "filter benchmark was not the second non-consumer Cargo step" >&2
    exit 1
}
[[ $(sed -n '21p' "$success_log") == 'check --locked --no-default-features --features schema --bench metadata_benchmarks' ]] || {
    echo "schema benchmark was not the third non-consumer Cargo step" >&2
    exit 1
}
[[ $(sed -n '22p' "$success_log") == run\ --locked\ --manifest-path\ *'/tests/fixtures/json-source-consumer/Cargo.toml' ]] || {
    echo "JSON source identity fixture was not the final Cargo step" >&2
    exit 1
}
if grep -F -- 'package' "$success_log" >/dev/null; then
    echo "project hook invoked package verification" >&2
    exit 1
fi

for scenario in clippy filter schema json-source; do
    failure_log="$tmp_dir/$scenario-failure.log"
    : > "$failure_log"
    if PATH="$tmp_dir/bin:$PATH" \
        CARGO_TARGET_DIR="${CARGO_TARGET_DIR:?CARGO_TARGET_DIR must be set}" \
        FAKE_CARGO_LOG="$failure_log" \
        FAKE_CARGO_FAIL_MATCH="$scenario" \
        PROJECT_CI_CHECK_TESTING=1 \
        "$project_root/.infra/bin/project-ci-check.sh"; then
        echo "project hook did not propagate $scenario failure" >&2
        exit 1
    fi
    case "$scenario" in
        clippy) expected_count=19 ;;
        filter) expected_count=20 ;;
        schema) expected_count=21 ;;
        json-source) expected_count=22 ;;
    esac
    [[ $(wc -l < "$failure_log") -eq "$expected_count" ]] || {
        echo "project hook continued after $scenario failure" >&2
        exit 1
    }
done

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
