# Release package check

Run the versioned release check explicitly from the source checkout after setting
the intended package version and preparing the sibling dependency releases:

```sh
CARGO_TARGET_DIR=/path/to/cargo-target .infra/check-release-package.sh 0.8.0
```

The supplied version must match `Cargo.toml`. The helper creates that exact
archive under `$CARGO_TARGET_DIR/package/`, then checks the unpacked archive
against registry dependencies and the registered `qubit-value` source tree.

`rs-infra-ci --only=package` selects the reusable package suite independently.
The project sets `verify_package = false`, so routine Verify omits its embedded
package suite. The project hook first runs mocked routing and failure-propagation
regression checks, then source consumers, JSON-only Clippy, benchmark checks, and
the locked JSON source-identity consumer fixture. The fixture keeps direct
`qubit-json` references and the metadata dependency on one checkout source. It
does not create or inspect package archives.
