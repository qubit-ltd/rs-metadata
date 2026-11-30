// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for metadata JSON budget integration and domain limits.

#![cfg(feature = "json")]

use qubit_budget::BudgetError;
#[cfg(feature = "filter")]
use qubit_budget::InsufficientBudgetError;
#[cfg(feature = "filter")]
use qubit_budget::ResourceBudget;
use qubit_budget::ResourceLimit;
use qubit_budget::StructureLimits;
use qubit_budget::json::JsonDecodeLimits;
use qubit_budget::json::JsonEncodeLimits;
use qubit_budget::json::JsonResource;
use qubit_budget::json::JsonValueLimits;
#[cfg(feature = "schema")]
use qubit_datatype::DataType;
use qubit_json::decode::JsonDecodeErrorKind;
#[cfg(feature = "filter")]
use qubit_metadata::FilterExpression;
#[cfg(feature = "filter")]
use qubit_metadata::FilterLimitKind;
#[cfg(feature = "filter")]
use qubit_metadata::FilterLimits;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataError;
#[cfg(feature = "filter")]
use qubit_metadata::MetadataFilter;
use qubit_metadata::MetadataLimits;
#[cfg(feature = "schema")]
use qubit_metadata::MetadataSchema;
use qubit_metadata::MetadataWireDecodeError;
use qubit_metadata::MetadataWireEncodeError;
use qubit_metadata::MetadataWireLimitKind;
use qubit_value::Value;

#[test]
fn test_metadata_collection_payload_reports_invalid_json() {
    let input = br#"{"version":1,"values":{"x":{"collection":{"int64":[1]}}}}"#;
    let error = Metadata::decode_json_slice(input).expect_err("collection payload is not a scalar metadata value");
    assert!(matches!(error, MetadataWireDecodeError::InvalidJson(_)));
}

#[cfg(feature = "filter")]
fn filter_input(expression: &str) -> Vec<u8> {
    format!(r#"{{"version":1,"expression":{expression},"options":{{"numeric_comparison_policy":"exact"}}}}"#,)
        .into_bytes()
}

fn input_limit(maximum: usize) -> MetadataLimits {
    MetadataLimits::builder()
        .json_decode(
            JsonDecodeLimits::builder()
                .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, maximum))
                .build(),
        )
        .build()
        .expect("limits should build")
}

fn depth_limit(maximum: usize) -> MetadataLimits {
    MetadataLimits::builder()
        .json_decode(JsonDecodeLimits::builder().max_depth(maximum).build())
        .build()
        .expect("limits should build")
}

fn number_limit(maximum: usize) -> JsonEncodeLimits {
    JsonEncodeLimits::builder().max_number_bytes(maximum).build()
}

#[cfg(feature = "filter")]
#[test]
fn test_resource_budget_preserves_filter_limit_facts() {
    let mut budget = ResourceBudget::<FilterLimitKind, usize>::new(FilterLimitKind::Nodes, 1);
    budget.try_consume(1).expect("first node should fit");
    let error = budget.try_consume(1).expect_err("second node should fail");
    assert_eq!(
        error,
        InsufficientBudgetError {
            resource: FilterLimitKind::Nodes,
            limit: 1,
            remaining: 0,
            requested: 1,
        }
    );
}

#[test]
fn test_decode_rejects_input_before_json_parsing() {
    let error = Metadata::decode_json_slice_with_limits(b"null!", input_limit(4))
        .expect_err("input bytes should be checked before parsing");
    assert!(
        matches!(
            error,
            MetadataWireDecodeError::Budget(BudgetError::Insufficient {
                resource: JsonResource::InputBytes,
                limit: 4,
                remaining: 4,
                requested: 5,
            })
        ),
        "unexpected budget error: {error:?}"
    );
}

#[test]
fn test_decode_accepts_exact_input_boundary_then_reports_json_error() {
    let error =
        Metadata::decode_json_slice_with_limits(b"null", input_limit(4)).expect_err("null is not a metadata envelope");
    let MetadataWireDecodeError::Decode(error) = error else {
        panic!("null must retain its shared decoding error");
    };
    assert_eq!(error.kind(), JsonDecodeErrorKind::Deserialize);
}

#[test]
fn test_metadata_decode_checks_shared_source_budget_before_entry_limit() {
    let input = br#"{"version":1,"values":{"a":{"scalar":{"string":"x"}},"b":{"scalar":{"string":"y"}}}}"#;
    let shared_and_domain_limits = MetadataLimits::builder()
        .json_decode(JsonDecodeLimits::builder().max_depth(1).build())
        .max_metadata_entries(1)
        .build()
        .expect("limits should build");
    let shared_error = Metadata::decode_json_slice_with_limits(input, shared_and_domain_limits)
        .expect_err("source-tree nesting should exceed the shared JSON budget");
    assert!(matches!(shared_error, MetadataWireDecodeError::Budget(_)));

    let domain_error = Metadata::decode_json_slice_with_limits(
        input,
        MetadataLimits::builder()
            .max_metadata_entries(1)
            .build()
            .expect("domain limit should build"),
    )
    .expect_err("two metadata entries should exceed the domain limit");
    assert!(matches!(
        domain_error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::Entries,
            value: 2,
            maximum: 1,
        })
    ));
}

#[cfg(feature = "schema")]
#[test]
fn test_schema_decode_checks_shared_source_budget_before_field_limit() {
    let input = br#"{"version":1,"fields":{"a":{"data_type":"string","required":false},"b":{"data_type":"string","required":false}},"unknown_metadata_field_policy":"allow","unknown_filter_field_policy":"allow"}"#;
    let shared_and_domain_limits = MetadataLimits::builder()
        .json_decode(JsonDecodeLimits::builder().max_depth(1).build())
        .max_schema_fields(1)
        .build()
        .expect("limits should build");
    let shared_error =
        MetadataSchema::decode_json_slice_with_limits(input, shared_and_domain_limits)
            .expect_err("source-tree nesting should exceed the shared JSON budget");
    assert!(matches!(shared_error, MetadataWireDecodeError::Budget(_)));

    let domain_error = MetadataSchema::decode_json_slice_with_limits(
        input,
        MetadataLimits::builder()
            .max_schema_fields(1)
            .build()
            .expect("domain limit should build"),
    )
    .expect_err("two schema fields should exceed the domain limit");
    assert!(matches!(
        domain_error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::Entries,
            value: 2,
            maximum: 1,
        })
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_decode_checks_shared_source_budget_before_ast_limit() {
    let input = filter_input(r#"{"kind":"not","expression":{"kind":"all"}}"#);
    let receiver_ast_limit = FilterLimits::builder()
        .max_depth(1)
        .build()
        .expect("filter limit should build");
    let shared_error = MetadataFilter::decode_json_slice_with_limits(
        &input,
        depth_limit(1),
        receiver_ast_limit,
    )
    .expect_err("source-tree nesting should exceed the shared JSON budget");
    assert!(matches!(shared_error, MetadataWireDecodeError::Budget(_)));

    let receiver_limits = FilterLimits::builder()
        .max_depth(1)
        .build()
        .expect("filter limit should build");
    let domain_error = MetadataFilter::decode_json_slice_with_limits(
        &input,
        MetadataLimits::default(),
        receiver_limits,
    )
    .expect_err("nested expression should exceed the receiver AST limit");
    assert!(matches!(
        domain_error,
        MetadataWireDecodeError::Filter(MetadataError::FilterLimitExceeded {
            kind: FilterLimitKind::Depth,
            value: 2,
            maximum: 1,
        })
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_domain_limits_remain_separate_from_json_budget() {
    let input = filter_input(r#"{"kind":"not","expression":{"kind":"all"}}"#);
    let limits = FilterLimits::builder()
        .max_depth(1)
        .build()
        .expect("filter depth limit should build");
    let error = MetadataFilter::decode_json_slice_with_limits(&input, MetadataLimits::default(), limits)
        .expect_err("nested expression should exceed receiver depth");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Filter(MetadataError::FilterLimitExceeded {
            kind: FilterLimitKind::Depth,
            value: 2,
            maximum: 1,
        })
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_key_limit_preserves_structured_error() {
    let input = filter_input(r#"{"kind":"exists","key":"status"}"#);
    let limits = FilterLimits::builder()
        .max_key_bytes(5)
        .build()
        .expect("filter key limit should build");
    let error = MetadataFilter::decode_json_slice_with_limits(&input, MetadataLimits::default(), limits)
        .expect_err("the filter key should exceed the receiver limit");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Filter(MetadataError::FilterLimitExceeded {
            kind: FilterLimitKind::KeyBytes,
            value: 6,
            maximum: 5,
        })
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_node_limit_preserves_structured_error() {
    let input = filter_input(r#"{"kind":"or","children":[{"kind":"all"},{"kind":"all"}]}"#);
    let limits = FilterLimits::builder()
        .max_nodes(1)
        .build()
        .expect("filter node limit should build");
    let error = MetadataFilter::decode_json_slice_with_limits(&input, MetadataLimits::default(), limits)
        .expect_err("the second node should exceed the receiver limit");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Filter(MetadataError::FilterLimitExceeded {
            kind: FilterLimitKind::Nodes,
            value: 2,
            maximum: 1,
        })
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_set_values_limit_preserves_structured_error() {
    let input =
        filter_input(r#"{"kind":"in","key":"status","values":[{"scalar":{"string":"a"}},{"scalar":{"string":"b"}}]}"#);
    let limits = FilterLimits::builder()
        .max_set_values(1)
        .build()
        .expect("filter set-value limit should build");
    let error = MetadataFilter::decode_json_slice_with_limits(&input, MetadataLimits::default(), limits)
        .expect_err("the second set value should exceed the receiver limit");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Filter(MetadataError::FilterLimitExceeded {
            kind: FilterLimitKind::SetValues,
            value: 2,
            maximum: 1,
        })
    ));
}

#[test]
fn test_metadata_domain_entry_limit_is_preserved() {
    let metadata = Metadata::new().with("first", 1_i64).with("second", 2_i64);
    let input = serde_json::to_vec(&metadata).unwrap();
    let limits = MetadataLimits::builder()
        .max_metadata_entries(1)
        .build()
        .expect("limits should build");
    let error = Metadata::decode_json_slice_with_limits(&input, limits)
        .expect_err("metadata domain entry limit should reject the input");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::Entries,
            value: 2,
            maximum: 1,
        })
    ));
}

#[test]
fn test_metadata_domain_key_limit_is_preserved() {
    let metadata = Metadata::new().with("first", 1_i64);
    let input = serde_json::to_vec(&metadata).unwrap();
    let limits = MetadataLimits::builder()
        .max_key_bytes(4)
        .build()
        .expect("limits should build");
    let error = Metadata::decode_json_slice_with_limits(&input, limits)
        .expect_err("metadata domain key limit should reject the input");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::KeyBytes,
            value: 5,
            maximum: 4,
        })
    ));
}

#[test]
fn test_json_budget_structural_limit_is_structured_source() {
    let metadata = Metadata::new().with("name", "alice");
    let input = serde_json::to_vec(&metadata).unwrap();
    let structure = StructureLimits::builder()
        .nodes_limit(ResourceLimit::new(JsonResource::Nodes, 1))
        .build();
    let value = JsonValueLimits::builder().structure_limits(structure).build();
    let limits = JsonDecodeLimits::builder().value_limits(value).build();
    let metadata_limits = MetadataLimits::builder()
        .json_decode(limits)
        .build()
        .expect("limits should build");
    let error = Metadata::decode_json_slice_with_limits(&input, metadata_limits)
        .expect_err("metadata envelope needs more than one JSON node");
    assert!(
        matches!(
            &error,
            MetadataWireDecodeError::Budget(BudgetError::Insufficient {
                resource: JsonResource::Nodes,
                ..
            })
        ),
        "unexpected budget error: {error:?}"
    );
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn test_metadata_round_trip() {
    let metadata = Metadata::new().with("name", "alice");
    let input = serde_json::to_vec(&metadata).unwrap();
    assert_eq!(Metadata::decode_json_slice(&input).unwrap(), metadata);
}

#[test]
fn test_metadata_json_decode_preserves_numeric_precision() {
    let metadata = Metadata::new()
        .with("signed", i64::MIN)
        .with("unsigned", u64::MAX)
        .with("float", 1.234_567_890_123_456_7_f64);
    let input = serde_json::to_vec(&metadata).expect("metadata wire should serialize");
    assert_eq!(
        Metadata::decode_json_slice(&input).expect("metadata wire should decode"),
        metadata
    );
}

#[cfg(feature = "schema")]
#[test]
fn test_metadata_schema_round_trip() {
    let schema = MetadataSchema::builder()
        .required("name", DataType::String)
        .build()
        .unwrap();
    let input = serde_json::to_vec(&schema).unwrap();
    assert_eq!(MetadataSchema::decode_json_slice(&input).unwrap(), schema);
}

#[cfg(feature = "filter")]
#[test]
fn test_metadata_filter_round_trip() {
    let filter = MetadataFilter::builder()
        .expression(FilterExpression::builder().exists("name").build().unwrap())
        .build()
        .unwrap();
    let input = serde_json::to_vec(&filter).unwrap();
    assert_eq!(MetadataFilter::decode_json_slice(&input).unwrap(), filter);
}

#[test]
fn test_strict_envelopes_reject_duplicates_and_unknown_fields() {
    for input in [
        br#"{"values":{}}"#.as_slice(),
        br#"{"version":1,"values":{},"extra":true}"#.as_slice(),
        br#"{"version":1,"version":1,"values":{}}"#.as_slice(),
    ] {
        assert!(
            Metadata::decode_json_slice(input).is_err(),
            "strict envelope should reject {input:?}"
        );
    }
}

#[test]
fn test_unknown_version_still_requires_unique_syntactically_valid_bounded_json() {
    let duplicate = br#"{"version":2,"values":{"x":1,"x":2}}"#;
    assert!(matches!(
        Metadata::decode_json_slice(duplicate),
        Err(MetadataWireDecodeError::Decode(_))
    ));

    assert!(matches!(
        Metadata::decode_json_slice(br#"{"version":2,"values":[}"#),
        Err(MetadataWireDecodeError::Syntax(_))
    ));

    let input = br#"{"version":2,"values":{}}"#;
    assert!(matches!(
        Metadata::decode_json_slice_with_limits(input, input_limit(8)),
        Err(MetadataWireDecodeError::Budget(BudgetError::Insufficient {
            resource: JsonResource::InputBytes,
            ..
        }))
    ));
}

#[test]
fn test_default_json_key_budget_allows_large_nested_keys() {
    let nested_key = "k".repeat(1_024);
    let input = format!(r#"{{"version":1,"values":{{"payload":{{"scalar":{{"json":{{"{nested_key}":1}}}}}}}}}}"#,);
    Metadata::decode_json_slice(input.as_bytes()).expect("nested JSON keys should use the generic 256 KiB budget");
}

#[test]
fn test_metadata_outer_key_budget_remains_256_bytes() {
    let outer_key = "k".repeat(257);
    let input = format!(r#"{{"version":1,"values":{{"{outer_key}":{{"scalar":{{"int64":1}}}}}}}}"#,);
    let error =
        Metadata::decode_json_slice(input.as_bytes()).expect_err("metadata outer keys must retain the 256-byte cap");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::KeyBytes,
            value: 257,
            maximum: 256
        })
    ));
}

#[test]
fn test_metadata_encode_uses_output_budget() {
    let metadata = Metadata::new().with("name", "alice");
    let limits = JsonEncodeLimits::builder()
        .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
        .build();
    let error = metadata
        .to_json_vec_with_limits(limits)
        .expect_err("one output byte cannot encode metadata");
    assert!(matches!(
        error,
        MetadataWireEncodeError::Budget(BudgetError::Insufficient {
            resource: JsonResource::OutputBytes,
            ..
        })
    ));
}

#[test]
fn test_metadata_encode_accepts_uint128_string_under_number_limit() {
    let metadata = Metadata::new().with("value", Value::UInt128(123));
    let encoded = metadata
        .to_json_vec_with_limits(number_limit(2))
        .expect("UInt128 is encoded as a string and should not consume number bytes");
    assert_eq!(
        String::from_utf8(encoded).unwrap(),
        r#"{"version":1,"values":{"value":{"scalar":{"uint128":"123"}}}}"#
    );
}

#[test]
fn test_metadata_encode_accepts_float64_exponent_under_number_limit() {
    let metadata = Metadata::new().with("value", Value::Float64(1e100));
    let encoded = metadata
        .to_json_vec_with_limits(number_limit(10))
        .expect("Float64 uses the compact JSON representation for number bytes");
    assert_eq!(
        String::from_utf8(encoded).unwrap(),
        r#"{"version":1,"values":{"value":{"scalar":{"float64":1e+100}}}}"#
    );
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_encode_accepts_uint128_string_under_number_limit() {
    let expression = FilterExpression::builder()
        .eq("value", Value::UInt128(123))
        .build()
        .unwrap();
    let filter = MetadataFilter::builder().expression(expression).build().unwrap();
    let encoded = filter
        .to_json_vec_with_limits(number_limit(2))
        .expect("UInt128 is encoded as a string and should not consume number bytes");
    assert_eq!(
        String::from_utf8(encoded).unwrap(),
        r#"{"version":1,"expression":{"kind":"eq","key":"value","value":{"scalar":{"uint128":"123"}}},"options":{"numeric_comparison_policy":"exact"}}"#
    );
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_encode_accepts_float64_exponent_under_number_limit() {
    let expression = FilterExpression::builder()
        .eq("value", Value::Float64(1e100))
        .build()
        .unwrap();
    let filter = MetadataFilter::builder().expression(expression).build().unwrap();
    let encoded = filter
        .to_json_vec_with_limits(number_limit(10))
        .expect("Float64 uses the compact JSON representation for number bytes");
    assert_eq!(
        String::from_utf8(encoded).unwrap(),
        r#"{"version":1,"expression":{"kind":"eq","key":"value","value":{"scalar":{"float64":1e+100}}},"options":{"numeric_comparison_policy":"exact"}}"#
    );
}

#[cfg(feature = "schema")]
#[test]
fn test_metadata_schema_encode_round_trip() {
    let schema = MetadataSchema::builder()
        .required("name", DataType::String)
        .build()
        .unwrap();
    let schema_json = schema.to_json_vec().unwrap();
    assert_eq!(MetadataSchema::decode_json_slice(&schema_json).unwrap(), schema);
}

#[cfg(feature = "filter")]
#[test]
fn test_metadata_filter_encode_round_trip() {
    let filter = MetadataFilter::builder()
        .expression(FilterExpression::builder().exists("name").build().unwrap())
        .build()
        .unwrap();
    let filter_json = filter.to_json_vec().unwrap();
    assert_eq!(MetadataFilter::decode_json_slice(&filter_json).unwrap(), filter);
}

#[cfg(feature = "schema")]
#[test]
fn test_schema_limits_and_wire_version_are_structured() {
    let schema = MetadataSchema::builder()
        .required("one", DataType::Int64)
        .optional("two", DataType::String)
        .build()
        .expect("schema");
    let input = serde_json::to_vec(&schema).expect("wire");
    let error = MetadataSchema::decode_json_slice_with_limits(
        &input,
        MetadataLimits::builder()
            .max_schema_fields(1)
            .build()
            .expect("limits should build"),
    )
    .expect_err("field count");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::Entries,
            value: 2,
            maximum: 1,
        })
    ));
    let error = MetadataSchema::decode_json_slice_with_limits(
        &input,
        MetadataLimits::builder()
            .max_key_bytes(2)
            .build()
            .expect("limits should build"),
    )
    .expect_err("key length");
    assert!(matches!(
        error,
        MetadataWireDecodeError::Domain(MetadataError::WireLimitExceeded {
            kind: MetadataWireLimitKind::KeyBytes,
            value: 3,
            maximum: 2,
        })
    ));
    let error = Metadata::decode_json_slice(br#"{"version":2,"values":{}}"#).expect_err("version");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 2 }
    ));
}
