# qubit-metadata User Guide

[中文用户手册](user_guide.zh_CN.md) · [README](../README.md) · [API documentation](https://docs.rs/qubit-metadata)

This guide targets `qubit-metadata` ^0.10 and Rust 1.94 or later. It is for
Rust developers who need to attach typed, queryable metadata to records,
messages, or document chunks without coupling the metadata model to a storage
provider.

## The problem and the model

`Metadata` is an ordered map from string keys to `qubit_value::Value`. The map
is extensible, but values retain their concrete types. A caller can therefore
use a convenient typed read when absence is acceptable, or a diagnostic read
when a missing key and a failed conversion must be distinguished.

The optional layers build on that core:

```text
Metadata -> MetadataSchema -> validation of stored values
        -> FilterExpression -> MetadataFilter -> matching
        -> strict V1 Serde/JSON wire formats
```

`schema` enables schema validation and includes `filter`. The `filter` feature
can be enabled independently when schema validation is not needed. The `json`
feature enables bounded JSON-slice decoding and JSON encoding validation.

## Scenario: indexing document chunks

Assume a pipeline receives a document, splits it into chunks, and sends each
chunk to a storage backend. A successful implementation should be able to:

1. attach source and tenant fields while preserving scalar types;
2. reject incomplete records before storage;
3. construct a filter that can be translated or evaluated locally; and
4. diagnose malformed metadata or untrusted serialized input.

The following sections implement this path incrementally.

## Installation and feature selection

For the core metadata API (the crate's default feature set is core-only):

<!-- core-dependencies:start -->
```toml
[dependencies]
qubit-metadata = "^0.10"
```
<!-- core-dependencies:end -->

Enable optional layers explicitly when they are used:

<!-- core-read-example:start -->
```rust
use qubit_metadata::Metadata;

pub fn main() -> qubit_metadata::MetadataResult<()> {
    let metadata = Metadata::new().with("tenant", "acme");
    assert_eq!(metadata.get_ref::<str>("tenant")?, "acme");
    Ok(())
}
```
<!-- core-read-example:end -->

<!-- installation-dependencies:start -->
```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["schema", "json"] }
qubit-datatype = "0.16"
qubit-value = "^0.15"
```
<!-- installation-dependencies:end -->

The examples that construct `Value::Unset` import `qubit_value::Value` directly,
so they also require the `qubit-value` dependency shown above.

The `schema` feature includes `filter`; use `features = ["filter"]` when
schema validation is not needed. There are no default features, so a
metadata-only dependency needs no additional configuration.

The crate declares `filter`, `schema`, `time`, `big-integer`, `big-decimal`,
`big-number`, `url`, `json`, and `all`. `all` enables the declared optional
value families and JSON support.

The `time` feature maps former Chrono inputs to these `qubit_value::Value`
variants and runtime types:

| Former Chrono type | Value variant | Current `time` type |
| --- | --- | --- |
| `chrono::NaiveDate` | `Date` | `time::Date` |
| `chrono::NaiveTime` | `Time` | `time::Time` |
| `chrono::NaiveDateTime` | `DateTime` | `time::PrimitiveDateTime` |
| `chrono::DateTime<Utc>` | `Instant` | `time::UtcDateTime` |

Enable `time` on `qubit-metadata`; if the application directly constructs
`qubit_value::Value`, enable it on that direct `qubit-value` dependency too.
This example stores the replacement types in metadata and round-trips them
through the unchanged V1 envelope:

```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["time", "json"] }
time = { version = "^0.3", default-features = false, features = ["std"] }
```

```rust
use qubit_metadata::Metadata;
use time::{Date, Month, PrimitiveDateTime, Time, UtcDateTime};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let date = Date::from_calendar_date(2024, Month::February, 29)?;
    let clock = Time::from_hms(12, 34, 56)?;
    let wall_time = PrimitiveDateTime::new(date, clock);
    let instant = UtcDateTime::from_unix_timestamp(1_709_210_096)?;
    let metadata = Metadata::new()
        .with("date", date)
        .with("clock", clock)
        .with("wall_time", wall_time)
        .with("instant", instant);

    let bytes = metadata.to_json_vec()?;
    assert_eq!(Metadata::decode_json_slice(&bytes)?, metadata);
    Ok(())
}
```

For an explicit metadata-only declaration, disable default features:

```toml
[dependencies]
qubit-metadata = { version = "^0.10", default-features = false }
```

This is equivalent to the core-only default today and documents the intended
feature boundary for applications that manage feature flags centrally.

### Temporal wire migration

The `time` feature leaves the V1 envelope and four value variants unchanged.
Canonical fractional seconds keep the former Chrono spelling: use the
shortest exact precision of 3, 6, or 9 digits, and omit the fraction for whole
seconds. The initial 0.8 writer trimmed trailing zeroes; for example, `.8`
decodes as the same fraction and is written canonically as `.800`. The decoder
accepts precisely generated forms from that writer and canonicalizes them on
re-encode. This compatibility does not promise support for fractions longer
than 9 digits.

Legacy leap seconds such as `12:34:60` cannot be represented by the current
runtime and are rejected. V1 also rejects expanded signed year spellings such
as `+10000-01-01`, even if an application runtime can represent that year.
Neither case should be normalized to a nearby value without an explicit
application rule.

For persisted data, first use a legacy reader and preserve the original
payload. Convert a Chrono value to the corresponding `time` type only when the
application can preserve its business meaning, then write the canonical V1
form. A faulty historical writer could lose leading zeroes in a fractional
second; its short output can also be valid text for a different time, so the
payload alone does not reveal the intended value. Repair such data only from
the original value, trusted writer provenance plus a known repair rule, or
authoritative business records. Otherwise retain the payload and continue
using the legacy read path. The library cannot infer or restore lost
information.

## Core workflow

### 1. Store typed fields

`with` consumes and returns the metadata value, which is convenient for a
single construction expression. `set` mutates an existing value and returns a
mutable reference for chaining. `insert` returns the old value when a key is
replaced.

```rust
use qubit_metadata::Metadata;

let mut metadata = Metadata::new()
    .with("tenant_id", "acme")
    .with("document_id", "doc-42")
    .with("chunk_index", 3_i64)
    .with("language", "en");

metadata.set("indexed", true);
let previous = metadata.insert("chunk_index", 4_i64);
assert!(previous.is_some());
```

Keys are ordered for iteration and serialization. `merge` and `merged` use the
right-hand metadata value when both objects contain the same key.

### 1a. Keep cross-component keys stable

Metadata keys are plain strings, so a spelling difference silently creates a
different field. Define a constant at the boundary that owns a key and reuse it
for every write, read, and filter:

```rust
use qubit_metadata::Metadata;

const TENANT_ID: &str = "tenant_id";

let metadata = Metadata::new().with(TENANT_ID, "acme");
assert_eq!(metadata.get_ref::<str>(TENANT_ID).unwrap(), "acme");
```

When a key/value contract is shared with a storage provider, add a
`MetadataSchema` and validate metadata before it crosses that boundary. The
crate does not normalize key spelling or naming style for callers.

### 2. Read values with the right failure model

Use `get` for a strict typed `Result<T>`, `get_ref` to borrow a typed payload,
and `get_optional` for `Result<Option<T>>`. Optional reads preserve type errors.
Use `get_raw` to inspect the stored `Value`, and `convert` when conversion is
intended. Unlike `Config::get`, `Metadata::get` never implicitly converts.

```rust
use qubit_metadata::{Metadata, MetadataError};

let metadata = Metadata::new().with("chunk_index", 3_i64);

let index: Option<i64> = metadata.get_optional("chunk_index").unwrap();
assert_eq!(index, Some(3));

match metadata.get::<String>("chunk_index") {
    Err(MetadataError::ValueAccess { .. }) => {}
    other => panic!("unexpected result: {other:?}"),
}
```

`Value::Unset` is different from a missing key: it remains present and retains
its declared type, but it does not contain a concrete value. `get` reports
`MissingKey` for an absent key. An appropriately typed unset produces
`ValueAccess` containing `ValueError::Missing`; a mismatched declared type is
still a type error. Optional/default reads absorb only eligible missing states.

### 3. Validate and index a chunk

The schema and query below use the same chunk fields: `tenant_id`,
`chunk_index`, and optional `language`. Validate each record before calling the
application's store. `build_checked(&schema)` separately checks query fields
and operand types before a query is used. A successful local check does not
replace authorization or tenant isolation in the storage layer.

<!-- chunk-workflow-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use qubit_datatype::DataType;
use qubit_metadata::FilterExpression;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;
use qubit_metadata::MetadataSchema;

pub trait ChunkStore {
    fn insert(&mut self, metadata: Metadata) -> Result<(), Box<dyn std::error::Error>>;
}

fn ingest(
    store: &mut impl ChunkStore,
    schema: &MetadataSchema,
    metadata: Metadata,
) -> Result<(), Box<dyn std::error::Error>> {
    schema.validate(&metadata)?;
    store.insert(metadata)
}

#[derive(Default)]
struct RecordingStore(Vec<Metadata>);

impl ChunkStore for RecordingStore {
    fn insert(&mut self, metadata: Metadata) -> Result<(), Box<dyn std::error::Error>> {
        self.0.push(metadata);
        Ok(())
    }
}

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let schema = MetadataSchema::builder()
        .required("tenant_id", DataType::String)
        .required("chunk_index", DataType::Int64)
        .optional("language", DataType::String)
        .build()?;
    let record = Metadata::new()
        .with("tenant_id", "acme")
        .with("chunk_index", 3_i64)
        .with("language", "en");
    let mut store = RecordingStore::default();
    ingest(&mut store, &schema, record.clone())?;
    assert_eq!(store.0.len(), 1);
    assert!(ingest(&mut store, &schema, Metadata::new().with("tenant_id", "acme")).is_err());
    assert_eq!(store.0.len(), 1);

    let filter = MetadataFilter::builder()
        .expression(
            FilterExpression::builder()
                .eq("tenant_id", "acme")
                .ge("chunk_index", 2_i64)
                .build()?,
        )
        .build_checked(&schema)?;
    assert!(filter.matches(&record));
    assert!(!filter.matches(&Metadata::new().with("tenant_id", "other").with("chunk_index", 3_i64)));

    let invalid_query = FilterExpression::builder().ge("chunk_index", "two").build()?;
    assert!(
        MetadataFilter::builder()
            .expression(invalid_query)
            .build_checked(&schema)
            .is_err()
    );
    Ok(())
}
```
<!-- chunk-workflow-example:end -->

The valid record is accepted, while the record missing `chunk_index` is
rejected before `insert`; the store count stays at one. The checked query
matches the same tenant and does not match another tenant. A query with a
string range operand for the integer field is rejected during
`build_checked`. `RecordingStore` is only a test stand-in that makes these
paths runnable. Implement `ChunkStore` with your persistence layer, including
its transaction, retry, and query translation behavior.

### 4. Group predicates for a separate query

Predicates added without a group connector are joined with AND. Use
`and_group` and `or_group` for nested expressions:

```rust
use qubit_metadata::{FilterExpression, Metadata, MetadataFilter};

let expression = FilterExpression::builder()
    .eq("status", "ready")
    .and_group(|group| {
        group
            .ge("score", 80_i64)
            .or_group(|alternative| alternative.eq("tag", "rust"))
    })
    .build()
    .unwrap();
let filter = MetadataFilter::builder()
    .expression(expression)
    .build()
    .unwrap();

let metadata = Metadata::new()
    .with("status", "ready")
    .with("score", 42_i64)
    .with("tag", "rust");
assert!(filter.matches(&metadata));
```

The expression is `status == "ready" AND (score >= 80 OR tag == "rust")`.
Other builder predicates are `ne`, `gt`, `lt`, `le`, `exists`, `not_exists`,
`in_set`, `not_in_set`, and `not`.

## Advanced usage

### Three-valued filter semantics

Equality, range, and membership comparisons against a missing key or
`Value::Unset` produce unknown. Comparisons of concrete values can also produce
unknown when their types or operations are incompatible, or when a numeric
comparison fails. Values are not implicitly converted between types; compatible
numeric types are determined by `NumericComparisonPolicy`. Negation preserves
unknown, so `ne`, negated comparisons, and `not_in_set` cannot bypass an
incomparable type. For a membership condition, candidates are compared
individually: any equal candidate determines the inclusion or exclusion result immediately, even if another candidate is incomparable. With no equal candidate, any incomparable candidate makes the result unknown; only when all candidates are definitely unequal is there a definite miss.
The public `matches` method returns `true` only for a definite true result.
Existence predicates remain definite: `exists` is false and `not_exists` is
true when no concrete value is stored; consequently, `exists("key").not()` is
also true. Boolean composition uses dominance: `false AND unknown` is `false`,
`true OR unknown` is `true`, and the remaining mixed cases stay unknown.

The `lt`, `le`, `gt`, and `ge` builder methods only construct range predicates;
they do not validate an operand against a schema. Matching compares numeric
operands under `NumericComparisonPolicy` and strings in their existing
lexicographic order. Other type combinations produce unknown, so
an isolated range predicate does not match; compound expressions still use
the three-valued AND/OR rules above. When a schema is available,
`build_checked` separately validates declared fields: numeric
representations are compatible with numeric fields, while a string operand
for a numeric field is rejected at build time. With
`UnknownFilterFieldPolicy::AllowUnchecked`, an undeclared field can be accepted
without range-type validation; the comparison still follows runtime matching
rules.

```rust
use qubit_metadata::FilterExpression;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;

let metadata = Metadata::new().with("age", "not-a-number");
let expressions = [
    FilterExpression::builder().ne("age", 18_i64).build().unwrap(),
    FilterExpression::builder().eq("age", 18_i64).not().build().unwrap(),
    FilterExpression::builder().not_in_set("age", [18_i64, 21_i64]).build().unwrap(),
];
for expression in expressions {
    let filter = MetadataFilter::builder().expression(expression).build().unwrap();
    assert!(!filter.matches(&metadata));
}
```

Empty sets are valid. Give an empty iterator an element type, because an empty
array does not provide enough information for `in_set` or `not_in_set` to infer
the value type. This example requires the `filter` feature:

<!-- empty-set-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use qubit_datatype::DataType;
use qubit_metadata::FilterExpression;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;
use qubit_value::Value;

pub fn main() -> qubit_metadata::MetadataResult<()> {
    let included = MetadataFilter::builder()
        .expression(
            FilterExpression::builder()
                .in_set("key", std::iter::empty::<i64>())
                .build()?,
        )
        .build()?;
    let excluded = MetadataFilter::builder()
        .expression(
            FilterExpression::builder()
                .not_in_set("key", std::iter::empty::<i64>())
                .build()?,
        )
        .build()?;
    let concrete = Metadata::new().with("key", 1_i64);
    assert!(!included.matches(&concrete));
    assert!(excluded.matches(&concrete));
    assert!(!excluded.matches(&Metadata::new()));
    assert!(!excluded.matches(&Metadata::new().with("key", Value::Unset(DataType::Int64))));
    Ok(())
}
```
<!-- empty-set-example:end -->

Empty groups are rejected by `build()` because they usually indicate an
incomplete query.

Numeric comparisons use the configured `NumericComparisonPolicy`. Schema
filter validation accepts non-NaN numeric representations as compatible with a
numeric field, while stored metadata schema validation remains strict about the
declared concrete type. Approximate projected comparisons are pair-dependent
and non-transitive; do not use them for sorting, grouping, `Ord`, or ordered
keys.

### Inspect or translate an expression

`MetadataFilter::expression()` returns the root expression and
`FilterExpression::view()` exposes a read-only tree containing condition, AND,
OR, NOT, true, and false nodes. A storage provider can walk this view and
translate supported predicates into its native query language without relying
on the private construction representation. The tree describes the expression;
it does not by itself guarantee that a backend translation preserves its
meaning. Numeric behavior is also part of the filter options, available through
`filter.options().numeric_comparison_policy()`.

Translation must preserve three-valued results through the complete NOT, AND,
and OR expression, then match only a final `true`. In particular, do not turn
an unknown comparison into false before applying NOT. See
[Three-valued filter semantics](#three-valued-filter-semantics) for the matching rules.
`exists` tests for a concrete value, not merely whether the map contains a key;
an unset value is not present. Membership must preserve incomparable candidates,
the rule that a definite membership match takes precedence, and empty-set
behavior. Numeric comparisons must preserve the configured policy rather than
assuming the backend's coercion rules.

The example shows why translating `NOT (tenant = "acme")` as an ordinary
inequality can incorrectly include a record with no tenant value. On the empty
metadata below, the comparison under NOT does not match, while `not_exists`
does. When a predicate cannot be translated with equivalent semantics, reject
it or evaluate it locally only after obtaining the complete candidate set.
Do not apply a lossy pushdown, pagination, limit, or aggregation before local
filtering and then treat the result as equivalent. Apply sorting and pagination
after semantic filtering as required by the application.

<!-- filter-dependencies:start -->
```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["filter"] }
```
<!-- filter-dependencies:end -->

<!-- query-translation-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use qubit_metadata::FilterExpression;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;

pub fn main() -> qubit_metadata::MetadataResult<()> {
    let metadata = Metadata::new();
    let comparison = MetadataFilter::builder()
        .expression(FilterExpression::builder().eq("tenant", "acme").not().build()?)
        .build()?;
    let absent = MetadataFilter::builder()
        .expression(FilterExpression::builder().not_exists("tenant").build()?)
        .build()?;
    assert!(!comparison.matches(&metadata));
    assert!(absent.matches(&metadata));
    Ok(())
}
```
<!-- query-translation-example:end -->

### Bounded JSON decoding

When `json` is enabled, use the slice decoding methods for complete untrusted
JSON input:

<!-- bounded-json-decode-dependencies:start -->
```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["json"] }
```
<!-- bounded-json-decode-dependencies:end -->

<!-- bounded-json-decoding-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::error::Error;

use qubit_metadata::Metadata;
use qubit_metadata::MetadataError;
use qubit_metadata::MetadataLimitKind;
use qubit_metadata::MetadataLimits;
use qubit_metadata::MetadataWireDecodeError;

pub fn main() -> Result<(), MetadataWireDecodeError> {
    // Zero is valid; the protocol maximum is valid too.
    let _valid_limits = MetadataLimits::builder()
        .max_metadata_entries(0)
        .max_schema_fields(4_096)
        .max_key_bytes(256)
        .build()
        .expect("zero and protocol-maximum caps are valid");

    // Match configuration failures by category and retain both numbers.
    let error = MetadataLimits::builder()
        .max_schema_fields(usize::MAX)
        .build()
        .expect_err("an over-limit schema cap must fail");
    assert!(matches!(
        error,
        MetadataError::InvalidMetadataLimit {
            kind: MetadataLimitKind::SchemaFields,
            value: usize::MAX,
            maximum: 4_096,
        }
    ));

    let invalid_limits = MetadataLimits::builder()
        .max_metadata_entries(4_097)
        .build()
        .map_err(MetadataWireDecodeError::InvalidLimits)
        .expect_err("an invalid configuration is retained as a wire error");
    let source = Error::source(&invalid_limits).expect("InvalidLimits retains its source");
    let structured = source
        .downcast_ref::<MetadataError>()
        .expect("the source is the original MetadataError");
    assert!(matches!(
        structured,
        MetadataError::InvalidMetadataLimit {
            kind: MetadataLimitKind::MetadataEntries,
            value: 4_097,
            maximum: 4_096,
        }
    ));

    let limits = MetadataLimits::builder()
        .max_metadata_entries(128)
        .max_key_bytes(128)
        .build()
        .map_err(MetadataWireDecodeError::InvalidLimits)?;
    let metadata = Metadata::decode_json_slice_with_limits(
        br#"{"version":1,"values":{"tenant_id":{"scalar":{"string":"acme"}}}}"#,
        limits,
    )?;
    assert_eq!(
        metadata.get_ref::<str>("tenant_id").expect("tenant_id is a string"),
        "acme"
    );
    Ok(())
}
```
<!-- bounded-json-decoding-example:end -->

The default limits are 1,048,576 input bytes, 4,096 metadata entries, 4,096
schema fields, and 256 UTF-8 bytes per key. `MetadataLimits` keeps these
metadata-domain limits separate from its `JsonDecodeLimits` and
`JsonEncodeLimits` profiles; use the `json_decode` or `json_encode` methods on
`MetadataLimitsBuilder` to replace the relevant generic traversal and directional byte limits. Domain limits cannot
exceed the canonical V1 serialization limits. The input byte limit is checked
before JSON parsing.

`MetadataSchema` and `MetadataFilter` provide corresponding bounded JSON
decoders. Filter decoding additionally accepts receiver-controlled
`FilterLimits`. Each decoder uses a shared admission stage. On success it
materializes the complete unique-key JSON source tree under shared JSON
budgets. It then classifies a legal unknown version before interpreting a
versioned body; for V1, the metadata, schema, or filter seed applies its domain
limits afterward. Malformed, duplicate-key, or over-budget input is rejected
during shared admission, before version classification or V1 domain checks.

If source-tree materialization itself fails, admission creates an independent
decode session with the same limits and rechecks the complete input using a
seed that ignores body values. Any failed recheck returns its own error; if the recheck succeeds, the original
materialization error is retained. This extra admission scan occurs only on the materialization
failure path. After admission, each version and V1 seed consumes the cached
tree once. Serde seed failures use their captured error; domain and filter
failures return their captured structured details without replaying the input.
Tightening `FilterLimits` does not stop source-tree
materialization, so configure both generic JSON budgets and domain limits.
Filter limits are transient receiver-side policy and are not serialized. Individual JSON strings
and embedded value payloads may still require temporary allocations bounded by
the outer input-byte limit. Generic `serde::Deserialize` remains intended for
an already-bounded outer protocol.

When limits come from an operator or configuration file, call
`MetadataLimits::builder().build()?`. It rejects domain caps above the protocol
hard limits during configuration, matching `FilterLimitsBuilder::build`. The
error is `MetadataError::InvalidMetadataLimit { kind, value, maximum }`:
`kind` identifies `MetadataEntries`, `SchemaFields`, or `KeyBytes`; `value` is
the requested cap and `maximum` is its protocol maximum. Zero is valid, and the
maximum itself is valid. Match all three fields when reporting or handling a
specific configuration error.

This changes the Rust source API: code that previously named
`Result<MetadataLimits, serde_json::Error>` or relied on a JSON error
conversion should use `MetadataResult<MetadataLimits>` (or an outer
`Box<dyn Error>`), and `?` then converts the `MetadataError` into that outer
error type. To add invalid limits to a decode error, map it to
`MetadataWireDecodeError::InvalidLimits`; its `Error::source()` downcasts to
the original `MetadataError`, preserving the structured fields. The V1 wire
format and serialized values do not change.

### Directional JSON budgets

Decode and encode budgets are independent. This example admits up to 64 KiB
of input while allowing up to 128 KiB of output. Metadata domain limits
describe the V1 metadata contract; JSON limits bound generic JSON traversal
and bytes.

<!-- budget-json-dependencies:start -->
```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["json"] }
qubit-budget = { version = "0.10", features = ["json"] }
```
<!-- budget-json-dependencies:end -->

<!-- directional-json-limits-example:start -->
```rust
use qubit_budget::ResourceLimit;
use qubit_budget::json::JsonResource;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataLimits;
use qubit_metadata::default_json_decode_limits;
use qubit_metadata::default_json_encode_limits;

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let decode = default_json_decode_limits()
        .into_builder()
        .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 64 * 1024))
        .build();
    let encode = default_json_encode_limits()
        .into_builder()
        .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 128 * 1024))
        .build();
    let limits = MetadataLimits::builder()
        .json_decode(decode)
        .json_encode(encode)
        .build()?;
    assert_eq!(limits.json_decode().max_input_bytes(), Some(64 * 1024));
    assert_eq!(limits.json_encode().max_output_bytes(), Some(128 * 1024));

    let metadata = Metadata::new().with("tenant_id", "acme");
    let bytes = metadata.to_json_vec_with_limits(limits.json_encode())?;
    assert!(!bytes.is_empty());
    Ok(())
}
```
<!-- directional-json-limits-example:end -->

### Bounded JSON encoding

For an application that stores or sends document chunks, encode each chunk at
the application boundary and pass the resulting bytes to its own persistence or
transport code. This complete minimal program configures an output budget,
encodes metadata, decodes it again, and checks that a writer produces the same
wire bytes:

```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["json"] }
qubit-budget = { version = "0.10", features = ["json"] }
```

<!-- bounded-json-encoding-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use qubit_budget::ResourceLimit;
use qubit_budget::json::JsonResource;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataLimits;
use qubit_metadata::default_json_encode_limits;

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let encode = default_json_encode_limits()
        .into_builder()
        .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 128 * 1024))
        .build();
    let limits = MetadataLimits::builder().json_encode(encode).build()?;
    let metadata = Metadata::new()
        .with("tenant_id", "acme")
        .with("document_id", "doc-42")
        .with("chunk_index", 3_i64);

    let bytes = metadata.to_json_vec_with_limits(limits.json_encode())?;
    // The application passes these bytes to its own storage or transport layer.
    let restored = Metadata::decode_json_slice_with_limits(&bytes, limits)?;
    assert_eq!(restored, metadata);

    let mut output = Vec::new();
    metadata.to_json_writer_with_limits(&mut output, limits.json_encode())?;
    assert_eq!(output, bytes);
    Ok(())
}
```
<!-- bounded-json-encoding-example:end -->

This is an entry-level exercise, not a storage implementation. The application
still owns transactions, sending, retries, and compensation for I/O failures.

The writer methods take their generic writer by value. Pass a mutable borrow to
keep the `File` available after encoding. A successful method return means its
write calls succeeded; it does not flush the writer. If the writer buffers
output, flush it explicitly and handle that separate error. `File::create`
creates or truncates the selected path; choose that policy at your application
boundary:

```rust
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use qubit_budget::json::JsonEncodeLimits;
use qubit_metadata::Metadata;

fn encode_metadata_file(
    metadata: &Metadata,
    limits: JsonEncodeLimits,
    path: impl AsRef<Path>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = BufWriter::new(File::create(path)?);
    metadata.to_json_writer_with_limits(&mut writer, limits)?;
    writer.flush()?;
    Ok(())
}
```

The `?` on `to_json_writer_with_limits` reports encoding or write failures;
the `?` on `flush` reports the later flush failure. `flush` is not a durability
or transaction guarantee. The application still owns atomic replacement,
transaction boundaries, retries, and compensation for partial output.

`to_json_vec` and `to_json_writer` use the default output budget; when a
`MetadataLimits` value contains a custom encode profile, pass
`limits.json_encode()` explicitly. Changing `json_decode` does not change that
output profile. `MetadataSchema` has the same `to_json_vec*` and
`to_json_writer*` family when the `schema` feature is enabled. Both metadata and schema bounded encoders return `Domain(MetadataError::WireLimitExceeded { kind, value, maximum })` for V1 wire-limit violations, before checking JSON output budgets. Callers that previously matched `Json` for schema limits should match `Domain` and inspect those fields. Generic Serde serialization returns `S::Error`; bounded JSON serialization failures use `Json`.

Before each append, the buffered encoder checks the prospective total
output length against the `OutputBytes` budget. It accounts for the complete
length only after encoding succeeds; failure fields report the measurement at
the check that failed. When a caller only needs to validate metadata and will
not use the encoded bytes, `Metadata::validate_json_with_limits` applies that budget
incrementally to bytes emitted by the serializer without retaining them. This
API is available with the `json` feature and requires explicit
`JsonEncodeLimits`; output limits count compact encoded bytes. Only successful
completion of incremental validation accounts for the complete encoded length.
A failed check can report `remaining` and `requested` values for the current
incremental measurement, which do not represent the length of a complete JSON
document. Wire-contract and JSON value preflight still precede output
accounting. The writer API buffers and validates the complete output before its
first external write, so a budget or serialization failure leaves the writer
untouched. A destination I/O failure during the subsequent write can still
leave a prefix.

A one-byte budget gives a predictable rejection:

```rust
use qubit_budget::json::JsonResource;
use qubit_budget::ResourceLimit;
use qubit_metadata::default_json_encode_limits;
use qubit_metadata::{Metadata, MetadataWireEncodeError};

let limits = default_json_encode_limits()
    .into_builder()
    .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
    .build();
let metadata = Metadata::new().with("tenant_id", "acme");
assert!(matches!(
    metadata.to_json_vec_with_limits(limits),
    Err(MetadataWireEncodeError::Budget(_))
));
```

Handle the budget failure by reducing the output or changing the configured
budget according to application policy; do not retry the same payload with an
unbounded profile. `MetadataWireEncodeError` also distinguishes `Quantity`, `Syntax`, `Json`, and
`Io`. Metadata and schema wire-contract failures use
`Domain(MetadataError::WireLimitExceeded { kind, value, maximum })`, preserving
the limit category and measurements. Migrate code that previously treated
schema wire-limit failures as `Json` by matching `Domain` and inspecting those
fields. Generic Serde serialization returns `S::Error`; bounded JSON serialization failures use `Json`. The enum is `non_exhaustive`, so callers should keep
a fallback arm when matching all variants.

When both `json` and `filter` are enabled, `MetadataFilter` also has bounded JSON
encoding. `to_json_vec` and `to_json_writer` use the default JSON output budget;
`to_json_vec_with_limits` and `to_json_writer_with_limits` accept an explicit
`JsonEncodeLimits`. These limits govern encoded output. Receiver-side
`FilterLimits` are transient policy and are not serialized. The encoder checks
the complete document and its budget before writing to a writer, so a budget
failure writes no bytes; a destination I/O failure can still leave a prefix.

<!-- filter-json-dependencies:start -->
```toml
[dependencies]
qubit-metadata = { version = "^0.10", features = ["json", "filter"] }
```
<!-- filter-json-dependencies:end -->

This example builds a tenant filter, encodes and decodes it, checks the match,
and verifies that the writer and Vec APIs produce identical bytes:

<!-- bounded-filter-json-encoding-example:start -->
```rust
// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use qubit_metadata::FilterExpression;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;
use qubit_metadata::default_json_encode_limits;

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    let expression = FilterExpression::builder().eq("tenant", "acme").build()?;
    let filter = MetadataFilter::builder().expression(expression).build()?;
    let bytes = filter.to_json_vec_with_limits(default_json_encode_limits())?;
    let restored = MetadataFilter::decode_json_slice(&bytes)?;
    assert!(restored.matches(&Metadata::new().with("tenant", "acme")));
    let mut output = Vec::new();
    filter.to_json_writer_with_limits(&mut output, default_json_encode_limits())?;
    assert_eq!(output, bytes);
    Ok(())
}
```
<!-- bounded-filter-json-encoding-example:end -->

### Strict V1 wire formats

Metadata, schema, and filters serialize through strict V1 envelopes. Unknown
fields, malformed nodes, and unsupported versions are rejected. Filter
envelopes contain only `version`, `expression`, and `options`; a legacy V1
`limits` field is rejected as an unknown field. Expression nodes use tags such
as `eq`, `ge`, `in`, `and`, `or`, `not`, `all`, and `none`.
Do not hand-author these structures unless the versioned format is part of your
integration contract; prefer the public Serde implementations.

Each value in a schema's `fields` map must be an object containing exactly
`data_type` and `required`; positional field arrays are rejected. If persisted
V1 samples use positional arrays for the schema envelope, a field, or filter `options`,
do not assume a particular older release accepts them. Select a legacy reader
that you have verified against the actual stored sample, read that sample with
it, and re-serialize the result as canonical objects before giving it to the
current candidate. For example, a schema envelope uses named fields such as
`{"version":1,"fields":{"tenant":{"data_type":"string","required":true}},"unknown_metadata_field_policy":"reject","unknown_filter_field_policy":"reject"}`;
each field is an object, and filter options use
`{"numeric_comparison_policy":"exact"}`. The current decoder rejects
position arrays at all three boundaries and has no array fallback. Existing
canonical object output and V1 behavior are unchanged.

`Metadata` and `MetadataSchema` are unbounded in memory. Their V1 wire
contract limits maps to 4,096 entries and keys to 256 UTF-8 bytes. Generic
Serde serialization returns the serializer's error type (`S::Error`), such as
`serde_json::Error`; it converts domain failures through `custom`, so callers
cannot directly match `MetadataWireEncodeError::Domain` on that result. The
bounded `to_json_vec*` and `to_json_writer*` helpers instead return
`MetadataWireEncodeError`: ordinary JSON serialization failures use `Json`, and
wire-limit failures use `Domain(MetadataError::WireLimitExceeded { .. })`. The
wire contract and JSON value budgets are checked first. Before each append, the
buffered encoder checks the prospective total length against the output budget.
It accounts for the complete encoded length after encoding succeeds. A budget
failure reports the measurement at the failing check. Call
`validate_wire_contract()` before generic serialization when structured
`MetadataError` details are needed. These hard wire bounds are shared with the
default strict decoders; keep them in producer-side validation when generating
interchange data. Receiver-controlled JSON limits may be lowered for a
particular boundary.

## Errors and diagnostics

Aggregate schema validation retains every issue in `MetadataValidationError::issues()`.
Its `Debug` and `Display` views use one cumulative diagnostic budget; exhaustion
produces an explicit `<redaction incomplete>` marker rather than formatting the
entire collection. The summary still reports the total issue count. Diagnostic
text is not a stable serialization format or a confidentiality boundary for
arbitrary keys and application-supplied messages. Collection itself remains
complete and is not capped by the formatting budget.


Use the error type that matches the boundary being validated:

| Boundary | API | Typical information |
| --- | --- | --- |
| One metadata read | `get` / `convert` | missing key, unset value, conversion/type mismatch |
| One schema check | `MetadataSchema::validate` | all independent metadata issues through `issues()` |
| Filter construction | `build` / `build_checked` | empty groups, invalid operands, unknown fields, incompatible operators |
| JSON input | `decode_json_slice_with_limits` | budget, invalid JSON, or V1 validation failure |

Conversion diagnostics keep structured expected and actual types without
embedding the rejected source value. This makes errors suitable for logs while
avoiding accidental disclosure of metadata contents.

For bounded JSON decoding, `Read`, `Budget`, `Quantity`, and `Syntax` remain
separate error categories. Empty input is reported as
`MetadataWireDecodeError::Syntax`. Shared decoder failures for invalid UTF-8,
an unexpected top-level type, or deserialization are reported as
`MetadataWireDecodeError::Decode`; inspect its `kind()` and other accessors for
structured details instead of parsing display text. The standard metadata
entry points use `Redacted` diagnostics. A `Detailed` source is retained only
when the caller explicitly chose that policy before conversion. Existing code
that manually constructs `InvalidJson` can continue to do so, while matches
that assumed it covered all JSON failures should add a `Decode` arm. Error text
and source-chain depth are not compatibility guarantees.

`InvalidJson` has a separate, reachable metadata path: the wire seed first
materializes a payload, then conversion to a scalar metadata `Value` can fail.
For example, a `collection` payload is valid as a wire payload shape but cannot
be stored as one scalar metadata value:

```json
{"version":1,"values":{"x":{"collection":{"int64":[1]}}}}
```

This returns `MetadataWireDecodeError::InvalidJson`. It is not a shared
`Decode` failure: the cached tree has already been admitted and the failure
occurs while converting the materialized payload. The decoder does not replay
the original JSON. Scanner source coordinates belong to lexical `Syntax`
errors. Materialization errors may retain source positions, while other
admission failures may have empty line and column fields. Once the tree has
been admitted, target-seed `Decode` errors do not retain the original source
position (their shared line and column are absent), and this post-materialization
conversion error also has no original source coordinates. Schema and Filter
use the same admission/seed stages and report their seed deserialization
failures as shared `Decode`; they have no metadata scalar-conversion step.

## Troubleshooting

### A filter unexpectedly does not match

First identify the predicate category. Equality, range, and membership
comparisons against an absent or unset value produce unknown, so they do not
match; existence predicates return definite results (`exists` is false and
`not_exists` is true when no concrete value is stored). Then check the declared
`DataType` and numeric comparison policy. For nested filters, inspect
`expression().view()` to verify the grouping and connector structure.

### Schema validation rejects a value that compares numerically

Filter compatibility and stored metadata validation have different purposes.
The former accepts compatible numeric representations for query construction;
the latter requires the stored value to use the field's declared concrete type.
Convert the value before storing it or declare the schema with the intended
type.

### JSON decoding fails before parsing appears to start

Compare the input byte length with the `JsonDecodeLimits` profile held by
`MetadataLimits`. The input-size check is intentionally performed before the
JSON parser is invoked. If the input is within that bound, inspect domain and
generic budget facts in the returned `MetadataWireDecodeError`.

### A getter no longer returns `Option`

Use `get_optional` when absence is acceptable and propagate its `Result`; use
`convert_optional_with` when you need policy-controlled conversion. Invalid
values are errors, not `None`.

## Limitations and best practices

- Keep metadata keys and values small enough for the receiving storage system;
  this crate does not provide a storage-provider indexing strategy.
- Validate at the boundary where metadata enters a trusted domain, and apply
  explicit JSON and domain limits before parsing untrusted JSON.
- Use `MetadataFilterBuilder::build_checked` when a schema is available. Use the
  unchecked builder only when the target backend owns field validation.
- Treat diagnostic formatting as bounded and redacted output, not a complete
  security policy for arbitrary user-defined keys or error messages.
- Keep serialized metadata and schema maps within the 4,096-entry and
  256-byte-key wire bounds enforced by the Serde implementations.
- Keep the V1 Serde representation behind an integration boundary so a future
  wire-version change can be handled deliberately.

## Next steps

- Read the [README](../README.md) for the project overview and installation summary.
- Browse the [API documentation](https://docs.rs/qubit-metadata) for the full public surface.
- Read the [design document](design.md) for module and compatibility invariants.
- Run `cargo test --all-features` before changing feature-gated behavior.
- See the [Chinese user guide](user_guide.zh_CN.md) for the same workflow in Simplified Chinese.

## Using source checkouts for metadata

Keep the local repositories as siblings:

```text
rust-common/
├── app/
│   └── Cargo.toml
├── rs-json/
├── rs-metadata/
└── rs-value/
```

Put both consumer-root configurations below in `rust-common/app/Cargo.toml`.
Run the Cargo and `git -C ../rs-*` commands below from `rust-common/app`, so
those relative paths resolve to the sibling checkouts. For a core-only consumer
that directly uses `qubit_value::Value`, use this configuration. Disabling
metadata defaults keeps this setup independent of the optional JSON checkout.

```toml
[dependencies]
qubit-metadata = { path = "../rs-metadata", default-features = false }
qubit-value = "^0.15"

[patch.crates-io]
qubit-value = { path = "../rs-value" }
```

This gives `qubit-value ^0.15` one package identity from the sibling `rs-value`
checkout, so its `Value` can be passed directly to `Metadata`. Synchronize the
consumer lockfile with `cargo update --manifest-path Cargo.toml -p qubit-value`,
then inspect `cargo metadata --locked --format-version 1` and confirm the single
`qubit-value` package ID and `manifest_path` point to `../rs-value/Cargo.toml`.
Confirm the source revision with `git -C ../rs-value rev-parse HEAD`. No JSON
package check is needed for this configuration.

For a consumer that needs JSON APIs and directly names `qubit_json` types, enable
`json` and patch both sibling packages at the consumer workspace root:

```toml
[dependencies]
qubit-metadata = { path = "../rs-metadata", default-features = false, features = ["json"] }
qubit-value = "^0.15"
qubit-json = "^0.13"

[patch.crates-io]
qubit-value = { path = "../rs-value" }
qubit-json = { path = "../rs-json" }
```

Synchronize both packages with
`cargo update --manifest-path Cargo.toml -p qubit-value -p qubit-json`. Then use
`cargo metadata --locked --format-version 1` to confirm each package has one
package ID and its `manifest_path` points to the matching sibling checkout. Check
revisions with `git -C ../rs-value rev-parse HEAD` and
`git -C ../rs-json rev-parse HEAD`. Cargo identifies package instances by name
and source: duplicate `qubit-value` identities create incompatible `Value`
types, while duplicate `qubit-json` identities can prevent public error types
from interoperating. Keep direct and transitive uses on the same package
identity. Patches belong to the consumer root; Cargo ignores patches declared
only by dependencies.
