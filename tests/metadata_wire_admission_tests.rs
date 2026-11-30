// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
// =============================================================================
//! Shared JSON admission precedence across metadata wire entry points.

#![cfg(feature = "json")]

use qubit_budget::BudgetError;
use qubit_budget::json::JsonDecodeLimits;
use qubit_budget::json::JsonResource;
#[cfg(feature = "filter")]
use qubit_metadata::FilterLimits;
use qubit_metadata::Metadata;
#[cfg(feature = "filter")]
use qubit_metadata::MetadataFilter;
use qubit_metadata::MetadataLimits;
#[cfg(feature = "schema")]
use qubit_metadata::MetadataSchema;
use qubit_metadata::MetadataWireDecodeError;

fn entries() -> Vec<(
    &'static str,
    fn(&[u8], MetadataLimits) -> Result<(), MetadataWireDecodeError>,
)> {
    let entries: Vec<(
        &'static str,
        fn(&[u8], MetadataLimits) -> Result<(), MetadataWireDecodeError>,
    )> = vec![("metadata", |input, limits| {
        Metadata::decode_json_slice_with_limits(input, limits).map(|_| ())
    })];
    #[cfg(any(feature = "schema", feature = "filter"))]
    let mut entries = entries;
    #[cfg(feature = "schema")]
    entries.push(("schema", |input, limits| {
        MetadataSchema::decode_json_slice_with_limits(input, limits).map(|_| ())
    }));
    #[cfg(feature = "filter")]
    entries.push(("filter", |input, limits| {
        MetadataFilter::decode_json_slice_with_limits(input, limits, FilterLimits::MAX).map(|_| ())
    }));
    entries
}

fn limits(max_depth: Option<usize>) -> MetadataLimits {
    let mut builder = JsonDecodeLimits::builder();
    if let Some(max_depth) = max_depth {
        builder = builder.max_depth(max_depth);
    }
    MetadataLimits::builder()
        .json_decode(builder.build())
        .build()
        .expect("default domain limits should be valid")
}

fn assert_error_kind(result: Result<(), MetadataWireDecodeError>, expected: &str, entry: &str) {
    match (expected, result) {
        ("syntax", Err(MetadataWireDecodeError::Syntax(_))) => {}
        (
            "depth",
            Err(MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
                resource: JsonResource::Depth,
                ..
            })),
        ) => {}
        ("duplicate", Err(MetadataWireDecodeError::Decode(error))) => assert_eq!(
            error.materialization_error_reason(),
            Some(qubit_json::decode::JsonMaterializationErrorReason::DuplicateKey),
            "{entry}: expected duplicate-key materialization diagnostic"
        ),
        (expected, result) => panic!("{entry}: expected {expected}, got {result:?}"),
    }
}

#[test]
fn test_materialization_duplicate_does_not_hide_later_syntax_or_depth_errors() {
    let duplicate_then_syntax = br#"{"version":2,"body":{"same":1,"same":2},"tail": }"#;
    let duplicate_then_depth =
        br#"{"version":2,"body":{"same":1,"same":2},"tail":{"a":{"b":{"c":{}}}}}"#;
    let duplicate_only = br#"{"version":2,"body":{"same":1,"same":2}}"#;

    for (name, decode) in entries() {
        assert_error_kind(decode(duplicate_then_syntax, limits(None)), "syntax", name);
        assert_error_kind(decode(duplicate_then_depth, limits(Some(3))), "depth", name);
        assert_error_kind(decode(duplicate_only, limits(None)), "duplicate", name);
    }
}

#[test]
fn test_syntax_and_depth_errors_are_reported_without_materialization_failure() {
    let syntax = br#"{"version":2,"tail": }"#;
    let depth = br#"{"version":2,"tail":{"a":{"b":{"c":{}}}}}"#;
    for (name, decode) in entries() {
        assert_error_kind(decode(syntax, limits(None)), "syntax", name);
        assert_error_kind(decode(depth, limits(Some(3))), "depth", name);
    }
}

#[test]
fn test_valid_unknown_version_remains_unsupported() {
    let input = br#"{"version":2,"body":{"same":1}}"#;
    for (name, decode) in entries() {
        assert!(
            matches!(
                decode(input, limits(None)),
                Err(MetadataWireDecodeError::UnsupportedVersion {
                    expected: 1,
                    actual: 2
                })
            ),
            "{name}: valid unknown version should retain version classification"
        );
    }
}

#[test]
fn test_known_v1_envelopes_remain_accepted() {
    assert!(Metadata::decode_json_slice(br#"{"version":1,"values":{}}"#).is_ok());
    #[cfg(feature = "schema")]
    assert!(MetadataSchema::decode_json_slice(
        br#"{"version":1,"fields":{},"unknown_metadata_field_policy":"reject","unknown_filter_field_policy":"reject"}"#
    )
    .is_ok());
    #[cfg(feature = "filter")]
    assert!(MetadataFilter::decode_json_slice(br#"{"version":1,"expression":{"kind":"all"},"options":{"numeric_comparison_policy":"exact"}}"#).is_ok());
}
