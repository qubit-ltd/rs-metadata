#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)

if [[ "${PROJECT_CI_CHECK_TESTING:-}" != 1 ]]; then
    bash "$project_root/.infra/tests/project-ci-check-tests.sh"
fi

python3 "$project_root/.infra/tests/check-user-guide-consumers-tests.py"
python3 "$project_root/.infra/tests/check-user-guide-consumers.py" "$project_root"

cargo clippy --locked --no-default-features --features json --all-targets -- -D warnings

cargo check --locked --no-default-features --features filter --bench metadata_benchmarks
cargo check --locked --no-default-features --features schema --bench metadata_benchmarks
cargo run --locked --manifest-path "$project_root/.infra/tests/json-source-consumer/Cargo.toml"
