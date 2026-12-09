// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Shared JSON admission precedence across metadata wire entry points.

#![cfg(feature = "json")]

use qubit_budget::BudgetError;
use qubit_budget::ResourceLimit;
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

type DecodeEntry = (
    &'static str,
    fn(&[u8], MetadataLimits) -> Result<(), MetadataWireDecodeError>,
);

fn entries() -> Vec<DecodeEntry> {
    let entries: Vec<DecodeEntry> = vec![("metadata", |input, limits| {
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

fn limits_with_input_bytes(maximum: usize) -> MetadataLimits {
    let json_decode = MetadataLimits::default()
        .json_decode()
        .into_builder()
        .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, maximum))
        .build();
    MetadataLimits::builder()
        .json_decode(json_decode)
        .build()
        .expect("widened input limit should be valid")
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
    let duplicate_then_depth = br#"{"version":2,"body":{"same":1,"same":2},"tail":{"a":{"b":{"c":{}}}}}"#;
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
fn test_materialization_recheck_preserves_later_syntax_coordinates_and_source() {
    use std::error::Error;
    use qubit_json::decode::JsonSyntaxError;

    let duplicate_then_syntax = br#"{"version":1,"version":1,"tail": }"#;
    let syntax_only = br#"{"version":1,"tail": }"#;
    for (name, decode) in entries() {
        let actual = decode(duplicate_then_syntax, limits(None)).expect_err("syntax should win");
        let control = decode(syntax_only, limits(None)).expect_err("syntax control should fail");
        let (
            MetadataWireDecodeError::Syntax(actual_syntax),
            MetadataWireDecodeError::Syntax(control_syntax),
        ) = (&actual, &control)
        else {
            panic!("{name}: expected syntax errors, got {actual:?} and {control:?}");
        };
        assert_eq!(actual_syntax.offset(), control_syntax.offset() + 12, "{name}: offset");
        assert_eq!(actual_syntax.line(), control_syntax.line(), "{name}: line");
        assert_eq!(actual_syntax.reason(), control_syntax.reason(), "{name}: reason");
        assert_eq!(actual_syntax.context(), control_syntax.context(), "{name}: context");
        for (error, expected_syntax) in [(&actual, actual_syntax), (&control, control_syntax)] {
            let source = error.source().expect("syntax source should be retained");
            assert_eq!(source.downcast_ref::<JsonSyntaxError>(), Some(expected_syntax));
        }
    }
}

#[test]
fn test_materialization_recheck_preserves_later_cumulative_payload_budget() {
    use std::error::Error;

    let padding = std::iter::repeat_n(format!("\"{}\"", "x".repeat(220_000)), 5)
        .collect::<Vec<_>>();
    let duplicate_then_payload = format!(
        r#"{{"version":1,"version":1,"padding":[{}]}}"#,
        padding.join(",")
    );
    let payload_only = format!(r#"{{"version":1,"padding":[{}]}}"#, padding.join(","));
    assert!(duplicate_then_payload.len() < 2 * 1024 * 1024);
    for (name, decode) in entries() {
        let actual = decode(
            duplicate_then_payload.as_bytes(),
            limits_with_input_bytes(2 * 1024 * 1024),
        )
        .expect_err("cumulative payload limit should win over an earlier duplicate");
        let control = decode(
            payload_only.as_bytes(),
            limits_with_input_bytes(2 * 1024 * 1024),
        )
        .expect_err("payload control should exceed its unchanged payload limit");
        let (
            MetadataWireDecodeError::Budget(BudgetError::Insufficient {
                resource: actual_resource,
                limit: actual_limit,
                remaining: actual_remaining,
                requested: actual_requested,
            }),
            MetadataWireDecodeError::Budget(BudgetError::Insufficient {
                resource: control_resource,
                limit: control_limit,
                remaining: control_remaining,
                requested: control_requested,
            }),
        ) = (&actual, &control)
        else {
            panic!("{name}: expected payload errors, got {actual:?} and {control:?}");
        };
        assert_eq!(*actual_resource, JsonResource::PayloadBytes, "{name}: resource");
        assert_eq!(*control_resource, JsonResource::PayloadBytes, "{name}: control resource");
        assert_eq!(actual_limit, control_limit, "{name}: limit");
        assert_eq!(*actual_limit, 1_048_576, "{name}: default payload limit");
        assert_eq!(actual_requested, control_requested, "{name}: requested amount");
        assert_eq!(*actual_requested, 220_000, "{name}: requested string bytes");
        assert_eq!(*actual_remaining + 8, *control_remaining, "{name}: duplicate accounting");
        assert!(actual.source().is_some(), "{name}: budget source should be retained");
        assert!(control.source().is_some(), "{name}: control source should be retained");
    }
}

#[test]
fn test_valid_unknown_version_remains_unsupported() {
    let input = br#"{"version":2,"body":{"same":1}}"#;
    for (name, decode) in entries() {
        assert!(
            matches!(
                decode(input, limits(None)),
                Err(MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 2 })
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
    assert!(
        MetadataFilter::decode_json_slice(
            br#"{"version":1,"expression":{"kind":"all"},"options":{"numeric_comparison_policy":"exact"}}"#
        )
        .is_ok()
    );
}

#[cfg(feature = "filter")]
#[test]
fn test_nested_json_values_obey_depth_budget_on_a_small_subprocess_stack() {
    const CHILD: &str = "RS_METADATA_NESTED_STACK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let nested = |depth: usize| format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let make_metadata = |depth| {
            [
                r#"{"version":1,"values":{"x":{"scalar":{"json":"#,
                &nested(depth),
                "}}}}",
            ]
            .concat()
        };

        let make_filter = |depth| {
            [
                r#"{"version":1,"expression":{"kind":"eq","key":"x","value":{"scalar":{"json":"#,
                &nested(depth),
                r#"}}},"options":{"numeric_comparison_policy":"exact"}}"#,
            ]
            .concat()
        };

        let mut metadata_accepted_depth = None;
        let mut metadata_rejected = false;
        for depth in 0..=70 {
            match Metadata::decode_json_slice(make_metadata(depth).as_bytes()) {
                Ok(_) if !metadata_rejected => metadata_accepted_depth = Some(depth),
                Err(MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
                    resource: JsonResource::Depth,
                    ..
                })) => metadata_rejected = true,
                Ok(_) => panic!("metadata: depth {depth} accepted after a depth rejection"),
                Err(error) => panic!("metadata: unexpected depth {depth} result: {error:?}"),
            }
        }
        let metadata_accepted_depth = metadata_accepted_depth.expect("some metadata depths should be accepted");
        assert!(metadata_rejected, "metadata: larger depths should be budget-rejected");
        assert!(metadata_accepted_depth < 70);

        let mut filter_accepted_depth = None;
        let mut filter_rejected = false;
        for depth in 0..=70 {
            let input = make_filter(depth);
            let result = MetadataFilter::decode_json_slice_with_limits(
                input.as_bytes(),
                MetadataLimits::default(),
                FilterLimits::MAX,
            );
            match result {
                Ok(_) if !filter_rejected => filter_accepted_depth = Some(depth),
                Err(MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
                        resource: JsonResource::Depth,
                        ..
                    })) => filter_rejected = true,
                Ok(_) => panic!("filter operand: depth {depth} accepted after a depth rejection"),
                Err(error) => panic!("filter operand: unexpected depth {depth} result: {error:?}"),
            }
        }
        let filter_accepted_depth = filter_accepted_depth.expect("some filter depths should be accepted");
        assert!(filter_rejected, "filter operand: larger depths should be budget-rejected");
        assert!(filter_accepted_depth < 70);
        return;
    }

    let output = std::process::Command::new(std::env::current_exe().expect("test binary path should exist"))
        .arg("--exact")
        .arg("test_nested_json_values_obey_depth_budget_on_a_small_subprocess_stack")
        .arg("--nocapture")
        .env(CHILD, "1")
        .env("RUST_MIN_STACK", "262144")
        .output()
        .expect("bounded-stack child process should start");
    assert!(
        output.status.success(),
        "bounded-stack child exited {:?}; stdout: {}; stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
