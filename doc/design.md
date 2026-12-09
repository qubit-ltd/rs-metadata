# qubit-metadata Design

[中文设计文档](design.zh_CN.md) · [User guide](user_guide.md) · [README](../README.md)

This document records the stable design boundaries of `qubit-metadata` 0.8.
It describes invariants for integrations, not implementation history.

## Goals and non-goals

The crate provides a key-sorted, typed metadata container, optional schema and
filter validation, and strict V1 Serde formats. It is storage-provider neutral.
It does not define a provider indexing strategy, add a new wire version, or
turn diagnostic formatting into a general confidentiality boundary.

## Module boundaries

The core metadata module owns key-sorted values and typed access. Schema modules
own field declarations and validation. Filter modules own immutable Boolean
expressions, matching options, and receiver-side limits. Wire modules own
versioned Serde envelopes and bounded traversal. JSON budget profiles are
directional: decode and encode policies are configured independently.

With the `json` feature, bounded JSON encoding is available for metadata and,
with `schema`, schemas as well. Enabling both `json` and `filter` also provides
bounded encoding for filters; this does not change the fact that `schema`
includes `filter`. Encoders check value representability and the configured
resource profile before producing compact JSON output. Vector APIs return that
buffer; writer APIs buffer the complete document before writing, but a
destination I/O error can still leave partial bytes at the destination. Writer
methods do not call `flush`; callers retain ownership by passing `&mut writer`
and decide whether to flush, handle that separate error, or apply a persistence
strategy. A successful encode return therefore reports write success only.
Receiver-side filter limits are transient and are not serialized. Applications
own persistence, transaction, transport, retry, and compensation semantics. A
custom `MetadataLimits` encode profile is used only when the caller passes
`limits.json_encode()` to the encoding method; decode settings do not alter
output budgets.

## Core data model

`Metadata` maps string keys to `qubit_value::Value`; iteration and serialization
are sorted by key. `Value::Unset` is a present, typed declaration without a concrete value.
`MetadataSchema` distinguishes required and optional fields and validates stored
values against concrete `DataType` declarations. `MetadataFilter` evaluates a
`FilterExpression` against metadata. Receiver-side limits are runtime policy: they constrain filter construction
and decoding but are not serialized. `MetadataFilter` stores them as
`Transient<FilterLimits>`, so receiver-side limits are excluded from both V1
serialization and derived `PartialEq`. Equality implies the same filter value
only when both filters decode successfully and their expressions and match
options are equal. Receiver limits still govern admission and do not
participate in equality; compare `limits()` separately when the receiving
policy matters. The type does not promise `Hash`.

The `get`, `get_ref`, `get_optional`, and `get_or` family reads strictly using
the value layer's type contract. All return `MetadataResult`; optional reads
hide absence, not type mismatches. Borrowed reads do not clone payloads.
`convert`, `convert_with`, `convert_optional_with`, and `convert_or_with`
explicitly request conversion, with the latter methods accepting policy and
limits. Default values reuse `IntoValueDefault`. Rust evaluates argument expressions before the method call; the adapter is invoked only when fallback is permitted and needed. For example, `metadata.get_or::<String>("tenant", expensive_default())` calls `expensive_default()` before the call whether or not fallback is needed. When passing a borrowed string, only its adaptation to an owned `String` is deferred until fallback is permitted and needed. To defer custom computation, put it in an `IntoValueDefault` adapter; passing a `FnOnce` closure directly is not implied.
The old `try_get*` aliases and `get_str` are removed.

Metadata owns typed application attributes, schema validation, and filter
matching. Configuration source composition, scopes, interpolation, and business
struct deserialization belong to `rs-config`. In particular, `Config::get`
converts while `Metadata::get` requires the exact stored type.

## V1 wire contract and versioning

Metadata, schema, and filter envelopes use strict V1 representations. Unknown
fields, malformed nodes, and unsupported versions are rejected. Filter limits
are receiver-side transient policy and are not serialized. Bounded decoders
report unsupported versions as `UnsupportedVersion`; generic Serde decoding
of schema envelopes rejects positional sequences and requires the canonical
four-field object. Existing object output and the V1 version remain unchanged;
generic Serde decoding retains its ordinary deserializer error channel.
Each value in the schema `fields` map must itself be an object containing
exactly `data_type` and `required`; positional field arrays are rejected.
For any stored positional schema envelope or field array, do not assume a
particular older release accepts it. Verify a selected legacy reader against
the actual stored sample, then have that reader emit the canonical object
representation before passing it to the current candidate. The new decoder
does not provide an array fallback.
Filter `options` likewise requires an object containing exactly
`numeric_comparison_policy`; positional arrays are rejected by both the V1
envelope decoder and direct `FilterMatchOptions` deserialization. No in-repo
tests, documentation, or searched downstream callers rely on positional
options. For stored positional options, verify a selected legacy reader against
the actual sample, then re-serialize them as the canonical object
`{"numeric_comparison_policy":"exact"}` (or the corresponding policy) before
passing them to the current candidate. Serialized V1 output and the wire
version do not change.

## Resource and trust boundaries

Complete untrusted JSON input should use slice decoders with `MetadataLimits`.
The input byte budget is checked before parsing; a shared JSON session then
accounts for generic structure and payload while domain seeds account for
metadata, schema, or filter resources. The default profile includes byte,
depth, node, sequence/map, string/key/number/payload, and domain limits.
In-memory metadata is not intrinsically bounded; V1 wire maps enforce their
canonical entry and key limits.

The Metadata, Schema, and Filter slice decoders share one admission stage. It
first attempts to materialize the complete unique-key JSON source tree under
the shared JSON limits. On success, version dispatch follows complete shared
syntax, duplicate-key, and budget validation. A legal unknown version is
classified as `UnsupportedVersion` before its body is interpreted. A V1
version proceeds to its metadata, schema, or filter seed, which enforces the
corresponding domain limits after source-tree materialization. Domain limits
therefore cannot prevent that materialization.

If materialization fails, admission starts an independent decode session with
the same limits and rechecks the original input using a version seed that
ignores body values. This seed still enforces complete syntax, duplicate-key,
and shared-budget validation. A recheck syntax or budget error takes
precedence; if the recheck succeeds, admission preserves the initial
materialization error. This extra admission pass is limited to the
materialization-error path. Initial errors that are not materialization errors
are returned directly. After successful admission, the version seed and then
the V1 seed each consume the cached tree once. A seed deserialization failure
returns its captured shared `Decode` error; structured domain and filter
failures return the facts captured during that pass. The original JSON is not
replayed. Such target-seed errors have no original source position, so their
shared error line and column are unavailable. Syntax, duplicate-key, and
shared-budget errors are still checked during admission before version
classification or V1 domain checks.

`MetadataLimitsBuilder::build` and `MetadataLimits::validate` return
`MetadataResult`, with invalid configuration represented by
`MetadataError::InvalidMetadataLimit { kind, value, maximum }`. The category is
`MetadataEntries`, `SchemaFields`, or `KeyBytes`; `value` is the requested cap
and `maximum` is the corresponding V1 protocol maximum. Zero is valid, as is
the maximum itself. Callers can match these fields without parsing diagnostic
text. This is a Rust source compatibility change for code that explicitly
declared a `serde_json::Error` result or relied on conversion to that type:
return `MetadataResult` or an outer error type that accepts `MetadataError` via
`?`. When wrapped in `MetadataWireDecodeError::InvalidLimits`, the source chain
retains the original `MetadataError` for downcasting. This configuration error
change does not alter the V1 wire format or serialized values.

### Dedicated metadata JSON helpers

The dedicated metadata slice decoder uses the shared admission stage above,
then applies version dispatch and the metadata wire seed to the admitted tree
before converting values into the metadata domain representation. This path
preserves native number events when `serde_json/arbitrary_precision` is
enabled. After admission, a target seed failure returns the captured shared
`Decode` error without replaying the source. Target-seed errors have no original
source position; their shared line and column are unavailable. A wire payload
that materializes successfully but cannot convert to a scalar metadata value,
such as a collection payload, instead produces `InvalidJson` during the
subsequent domain conversion. The current unique-key decoder has no additional
fixed 127-container limit; the configured generic JSON depth budget still
applies. These are implementation details, not API or performance guarantees.
Generic Serde seeds continue to depend on the events supplied by their outer
deserializer.

The dedicated filter JSON decoder uses the shared admission stage above, then
its domain seed checks receiver AST and membership limits while constructing
the filter. Tightening `FilterLimits` does not stop source-tree materialization;
configure both the generic JSON budgets and domain limits. This materialization
contract applies to the dedicated JSON decoder, not to arbitrary
`serde::Deserialize` deserializers.

The `time` feature maps `chrono::NaiveDate`, `chrono::NaiveTime`,
`chrono::NaiveDateTime`, and `chrono::DateTime<Utc>` to `time::Date`,
`time::Time`, `time::PrimitiveDateTime`, and `time::UtcDateTime`, carried by
the existing `Date`, `Time`, `DateTime`, and `Instant` variants. The V1
envelope and variant names do not change. Canonical fractional seconds retain
the old Chrono spelling: the shortest exact precision is 3, 6, or 9 digits;
whole seconds omit the fraction. The initial 0.8 writer trimmed trailing
zeroes, so its exact short forms remain readable and are canonicalized on
write (`.8` becomes `.800`). This does not imply that fractions longer than 9
digits are accepted.

The current runtime rejects historical leap seconds such as `12:34:60`; the V1
wire grammar also rejects signed expanded years such as `+10000-01-01`. Both
cases must remain errors unless the application defines a meaning-preserving
conversion. A still older faulty writer may have lost leading zeroes in
fractional seconds. Such output can be indistinguishable from a valid, shorter
fraction, so never repair it from the text alone. Persisted-value migration
belongs to the application: preserve the original payload with a legacy
reader, convert only with authoritative source data or a trusted repair rule,
and retain the legacy path when the original value cannot be recovered.

## Three-valued filter semantics

Equality, range, and membership comparisons against missing keys or unset
values evaluate to unknown. Incomparable concrete values and failed numeric
comparisons also evaluate to unknown; values are not implicitly converted
between types, and compatibility between numeric types follows
`NumericComparisonPolicy`. Negation preserves unknown, so `ne`, negated
comparisons, and `not_in_set` cannot turn an unknown result into a match.
Existence predicates return definite Booleans: `exists` is false and
`not_exists` is true when no concrete value is stored, so `exists(...).not()`
is true. `matches` returns true only for definite true. Boolean composition
uses dominance (`false AND unknown` is false, `true OR unknown` is true); the
other mixed cases remain unknown. Membership compares candidates individually.
An equal candidate determines the result immediately, even if another candidate
is incomparable. Without an equal candidate, any incomparable candidate leaves
the result unknown; only when every candidate is definitely unequal is the
result a definite miss.
Numeric comparison policy is explicit, and approximate comparisons are not
appropriate for ordering or grouping.

The `lt`, `le`, `gt`, and `ge` predicates are constructed independently of
schema validation. At match time, numeric values follow
`NumericComparisonPolicy`, strings use their existing lexicographic ordering,
and other type combinations yield unknown. `build_checked` separately checks
declared fields; `UnknownFilterFieldPolicy::AllowUnchecked` accepts an
undeclared field without checking its range operand against a field type.

## Error taxonomy and redaction

Aggregate schema validation retains every issue in `MetadataValidationError::issues()`.
Its `Debug` and `Display` views use one cumulative diagnostic budget; exhaustion
produces an explicit `<redaction incomplete>` marker rather than formatting the
entire collection. The summary still reports the total issue count. Diagnostic
text is not a stable serialization format or a confidentiality boundary for
arbitrary keys and application-supplied messages. Collection itself remains
complete and is not capped by the formatting budget.


`MetadataError` covers metadata access and schema validation; validation results
can expose multiple independent issues. Filter builders report malformed or
incompatible expressions. Wire errors distinguish domain-limit failures,
syntax/envelope failures, and unsupported versions. Bounded metadata and schema
encoding preserve `MetadataError::WireLimitExceeded` in
`MetadataWireEncodeError::Domain`, with schema wire preflight preceding JSON
output budgets. Generic Serde serialization returns `S::Error`; bounded JSON
serialization failures use `Json`, while V1 wire-limit failures use `Domain`.
Callers that previously matched `Json` for schema wire limits should match
`Domain` and inspect `kind`, `value`, and `maximum`. Diagnostics preserve useful
types, counts, and versions without embedding rejected metadata values. This is
diagnostic redaction, not a promise to hide arbitrary user keys or error text.
Composite expression, filter, and schema diagnostics share one cumulative
resource budget; output that exceeds it uses an incomplete marker.

Empty input is reported as `MetadataWireDecodeError::Syntax`.
`MetadataWireDecodeError::Decode` preserves shared decoder failures for invalid
UTF-8, unexpected top-level types, and deserialization, including their
`kind()` and structured accessors. `Read`, `Budget`, `Quantity`, and `Syntax` keep
their existing dedicated mappings. Standard metadata entry points use `Redacted`
diagnostics; a `Detailed` source is retained only when the caller selected that
policy before conversion. `InvalidJson` remains manually constructible and is
also returned by the standard metadata slice decoder when a materialized wire
payload cannot be converted to a scalar metadata value, for example when an
entry contains a collection payload. This conversion happens after wire
materialization and may no longer retain original source coordinates. Callers
that matched it as the complete set of JSON failures should
add a `Decode` arm. Display text and source-chain depth are not compatibility
contracts.

`MetadataError::ValueAccess` stores a boxed `ValueError`. Missing reads retain
`ValueMissing` facts: reason, source and target types, optional collection index,
and the original conversion error. `Error::source` preserves that chain.
`MetadataError::MissingValue` is removed; schema's `TypeMismatch` remains a
separate domain error. Optional/default reads use the appropriate value missing
predicate instead of swallowing every error.

## Feature/dependency architecture

The default feature set is core-only. `filter` supplies filter dependencies,
`schema` includes `filter`, and `json` supplies bounded JSON support and its
JSON budget integration. Value families are independently feature-gated.
Applications should enable only the layers used at each boundary.

## Compatibility policy

Compatibility has three dimensions: the V1 wire version and canonical object
output, the input representations accepted by decoders, and the error/API
contracts exposed to callers. A stable wire version and canonical output do
not guarantee that every historical input representation remains accepted.
Rust API compatibility is a separate dimension.
