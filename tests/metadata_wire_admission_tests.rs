// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Shared JSON admission precedence across metadata wire entry points.

#![cfg(feature = "json")]

use std::error::Error;
use std::process::{Command, Output};

use qubit_budget::BudgetError;
use qubit_budget::ResourceLimit;
use qubit_budget::json::JsonDecodeLimits;
use qubit_budget::json::JsonResource;
#[cfg(feature = "schema")]
use qubit_datatype::DataType;
use qubit_json::decode::JsonSyntaxError;
#[cfg(feature = "filter")]
use qubit_metadata::FilterLimits;
use qubit_metadata::Metadata;
#[cfg(feature = "filter")]
use qubit_metadata::MetadataError;
#[cfg(feature = "filter")]
use qubit_metadata::MetadataFilter;
use qubit_metadata::MetadataLimits;
#[cfg(feature = "schema")]
use qubit_metadata::MetadataSchema;
use qubit_metadata::MetadataWireDecodeError;

fn completion_marker(test: &str, parameters: &str) -> String {
    format!("RS_METADATA_CHILD_COMPLETE:{test}:{parameters}")
}

fn validate_child_output(output: &Output, expected_markers: &[String]) -> Result<(), String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "child exited {:?}; stdout: {stdout}; stderr: {stderr}",
            output.status.code()
        ));
    }
    for marker in expected_markers {
        if !stdout.lines().any(|line| line == marker) {
            return Err(format!(
                "child exited successfully without completion marker {marker:?}; stdout: {stdout}; stderr: {stderr}"
            ));
        }
    }
    for line in stdout
        .lines()
        .chain(stderr.lines())
        .filter(|line| line.starts_with("OBS "))
    {
        println!("{line}");
    }
    Ok(())
}

fn run_small_stack_child(
    test: &str,
    environment: &[(&str, String)],
    expected_markers: &[String],
) -> Result<(), String> {
    let mut command = Command::new(std::env::current_exe().expect("test binary path should exist"));
    command
        .arg("--exact")
        .arg(test)
        .arg("--nocapture")
        .env("RUST_MIN_STACK", "262144");
    for (name, value) in environment {
        command.env(name, value);
    }
    let output = command
        .output()
        .map_err(|error| format!("bounded-stack child process should start: {error}"))?;
    validate_child_output(&output, expected_markers)
}

fn assert_small_stack_child(test: &str, environment: &[(&str, String)], markers: &[String]) {
    run_small_stack_child(test, environment, markers)
        .unwrap_or_else(|error| panic!("{test}: {error}"));
}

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
    let duplicate_then_syntax = br#"{"version":1,"version":1,"tail": }"#;
    let syntax_only = br#"{"version":1,"tail": }"#;
    for (name, decode) in entries() {
        let actual = decode(duplicate_then_syntax, limits(None)).expect_err("syntax should win");
        let control = decode(syntax_only, limits(None)).expect_err("syntax control should fail");
        let (MetadataWireDecodeError::Syntax(actual_syntax), MetadataWireDecodeError::Syntax(control_syntax)) =
            (&actual, &control)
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
    let padding = std::iter::repeat_n(format!("\"{}\"", "x".repeat(220_000)), 5).collect::<Vec<_>>();
    let duplicate_then_payload = format!(r#"{{"version":1,"version":1,"padding":[{}]}}"#, padding.join(","));
    let payload_only = format!(r#"{{"version":1,"padding":[{}]}}"#, padding.join(","));
    assert!(duplicate_then_payload.len() < 2 * 1024 * 1024);
    for (name, decode) in entries() {
        let actual = decode(
            duplicate_then_payload.as_bytes(),
            limits_with_input_bytes(2 * 1024 * 1024),
        )
        .expect_err("cumulative payload limit should win over an earlier duplicate");
        let control = decode(payload_only.as_bytes(), limits_with_input_bytes(2 * 1024 * 1024))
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
        assert_eq!(
            *control_resource,
            JsonResource::PayloadBytes,
            "{name}: control resource"
        );
        assert_eq!(actual_limit, control_limit, "{name}: limit");
        assert_eq!(*actual_limit, 1_048_576, "{name}: default payload limit");
        assert_eq!(actual_requested, control_requested, "{name}: requested amount");
        assert_eq!(*actual_requested, 220_000, "{name}: requested string bytes");
        assert_eq!(
            *actual_remaining + 8,
            *control_remaining,
            "{name}: duplicate accounting"
        );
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

        for max_depth in [128, 256] {
            let bounded_limits = || {
                let json_decode = MetadataLimits::default()
                    .json_decode()
                    .into_builder()
                    .max_depth(max_depth)
                    .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
                    .build();
                MetadataLimits::builder()
                    .json_decode(json_decode)
                    .build()
                    .expect("bounded limits should be valid")
            };

            for (entry, make_input) in [
                ("metadata", &make_metadata as &dyn Fn(usize) -> String),
                ("filter operand", &make_filter as &dyn Fn(usize) -> String),
            ] {
                let mut accepted_depth = None;
                let mut rejected_depth = None;
                for depth in 0..=max_depth + 8 {
                    let input = make_input(depth);
                    assert!(input.len() < 16 * 1024, "{entry}: input budget fixture too large");
                    let result = if entry == "metadata" {
                        Metadata::decode_json_slice_with_limits(input.as_bytes(), bounded_limits()).map(|value| {
                            drop(value);
                        })
                    } else {
                        MetadataFilter::decode_json_slice_with_limits(
                            input.as_bytes(),
                            bounded_limits(),
                            FilterLimits::MAX,
                        )
                        .map(|value| {
                            drop(value);
                        })
                    };
                    match result {
                        Ok(()) if rejected_depth.is_none() => accepted_depth = Some(depth),
                        Err(MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
                            resource: JsonResource::Depth,
                            ..
                        })) => {
                            if rejected_depth.is_none() {
                                rejected_depth = Some(depth);
                            }
                        }
                        Ok(()) => panic!("{entry}: depth {depth} accepted after rejection"),
                        Err(error) => panic!("{entry}: unexpected depth {depth} result: {error:?}"),
                    }
                }
                let accepted_depth = accepted_depth.expect("near-limit depth should be accepted");
                let rejected_depth = rejected_depth.expect("over-limit depth should be rejected");
                assert!(
                    accepted_depth > max_depth - 16,
                    "{entry}: accepted at {accepted_depth} for limit {max_depth}"
                );
                println!(
                    "{entry}: max_depth={max_depth}, accepted_nested_depth={accepted_depth}, rejected_nested_depth={rejected_depth}, input_budget=16384, stack=262144"
                );
                println!(
                    "{}",
                    completion_marker(
                        "test_nested_json_values_obey_depth_budget_on_a_small_subprocess_stack",
                        &format!("entry={entry};max_depth={max_depth}")
                    )
                );
            }
        }
        return;
    }

    let test = "test_nested_json_values_obey_depth_budget_on_a_small_subprocess_stack";
    let markers = [128, 256]
        .into_iter()
        .flat_map(|max_depth| {
            ["metadata", "filter operand"]
                .into_iter()
                .map(move |entry| {
                    completion_marker(test, &format!("entry={entry};max_depth={max_depth}"))
                })
        })
        .collect::<Vec<_>>();
    assert_small_stack_child(test, &[(CHILD, "1".to_owned())], &markers);
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_conversion_error_drops_nested_operands_on_small_stack() {
    const CHILD: &str = "RS_METADATA_FILTER_CONVERSION_STACK_CHILD";
    const DEPTH: &str = "RS_METADATA_FILTER_CONVERSION_STACK_DEPTH";
    if std::env::var_os(CHILD).is_some() {
        let depth = std::env::var(DEPTH)
            .expect("child depth should be supplied")
            .parse::<usize>()
            .expect("child depth should be numeric");
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = [
            r#"{"version":1,"expression":{"kind":"and","children":[{"kind":"eq","key":"x","value":{"scalar":{"json":"#,
            &nested,
            r#"}}}]},"options":{"numeric_comparison_policy":"exact"}}"#,
        ]
        .concat();
        assert!(input.len() < 16 * 1024, "filter fixture exceeded input budget");
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(if depth > 256 { 3072 } else { 256 })
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .expect("bounded limits should be valid");
        let error = MetadataFilter::decode_json_slice_with_limits(input.as_bytes(), limits, FilterLimits::MAX)
            .expect_err("single-child AND must fail during wire conversion");
        assert!(
            matches!(
                &error,
                MetadataWireDecodeError::Filter(MetadataError::InvalidFilterExpression { .. })
            ),
            "expected structured filter conversion failure, got {error:?}"
        );
        drop(error);
        println!(
            "{}",
            completion_marker(
                "test_filter_conversion_error_drops_nested_operands_on_small_stack",
                &format!("depth={depth}")
            )
        );
        return;
    }

    for depth in [249, 3000] {
        let test = "test_filter_conversion_error_drops_nested_operands_on_small_stack";
        assert_small_stack_child(
            test,
            &[(CHILD, "1".to_owned()), (DEPTH, depth.to_string())],
            &[completion_marker(test, &format!("depth={depth}"))],
        );
    }
}

#[test]
fn test_metadata_mutation_removals_drop_nested_values_on_small_stack() {
    const CHILD: &str = "RS_METADATA_MUTATION_STACK_CHILD";
    const OPERATION: &str = "RS_METADATA_MUTATION_STACK_OPERATION";
    const DEPTH: &str = "RS_METADATA_MUTATION_STACK_DEPTH";
    if std::env::var_os(CHILD).is_some() {
        let operation = std::env::var(OPERATION).expect("child operation should be supplied");
        let depth = std::env::var(DEPTH)
            .expect("child depth should be supplied")
            .parse::<usize>()
            .expect("child depth should be numeric");
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = [r#"{"version":1,"values":{"x":{"scalar":{"json":"#, &nested, "}}}}"].concat();
        assert!(input.len() < 16 * 1024, "metadata fixture exceeded input budget");
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(if depth > 256 { 3072 } else { 256 })
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .expect("bounded limits should be valid");
        let mut metadata = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
            .expect("deep metadata value should be admitted");
        match operation.as_str() {
            "clear" => {
                metadata.clear();
                assert!(metadata.is_empty());
            }
            "retain" => {
                metadata.retain(|_, _| false);
                assert!(metadata.is_empty());
            }
            "merge" => {
                let mut incoming = Metadata::new();
                incoming.set("x", 7_i32);
                metadata.merge(incoming);
                assert_eq!(metadata.get::<i32>("x").expect("incoming value should win"), 7);
            }
            "set" => {
                metadata.set("x", 7_i32);
                assert_eq!(metadata.get::<i32>("x").expect("replacement should be stored"), 7);
            }
            other => panic!("unexpected mutation operation: {other}"),
        }
        drop(metadata);
        println!(
            "{}",
            completion_marker(
                "test_metadata_mutation_removals_drop_nested_values_on_small_stack",
                &format!("depth={depth};operation={operation}")
            )
        );
        return;
    }

    for depth in [251, 3000] {
        for operation in ["clear", "retain", "merge", "set"] {
            let test = "test_metadata_mutation_removals_drop_nested_values_on_small_stack";
            assert_small_stack_child(
                test,
                &[
                    (CHILD, "1".to_owned()),
                    (OPERATION, operation.to_owned()),
                    (DEPTH, depth.to_string()),
                ],
                &[completion_marker(
                    test,
                    &format!("depth={depth};operation={operation}"),
                )],
            );
        }
    }
}

#[cfg(feature = "schema")]
#[test]
fn test_metadata_set_checked_drops_replaced_nested_values_on_small_stack() {
    const CHILD: &str = "RS_METADATA_SET_CHECKED_STACK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let depth = 3000;
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = [r#"{"version":1,"values":{"x":{"scalar":{"json":"#, &nested, "}}}}"].concat();
        assert!(input.len() < 16 * 1024, "metadata fixture exceeded input budget");
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(3072)
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .expect("bounded limits should be valid");
        let mut metadata = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
            .expect("deep metadata value should be admitted");
        let schema = MetadataSchema::builder()
            .optional("x", DataType::Int32)
            .build()
            .expect("schema should be valid");
        metadata
            .set_checked(&schema, "x", 7_i32)
            .expect("replacement should satisfy schema");
        assert_eq!(metadata.get::<i32>("x").expect("replacement should be stored"), 7);
        drop(metadata);
        println!(
            "{}",
            completion_marker(
                "test_metadata_set_checked_drops_replaced_nested_values_on_small_stack",
                "depth=3000"
            )
        );
        return;
    }

    let test = "test_metadata_set_checked_drops_replaced_nested_values_on_small_stack";
    assert_small_stack_child(
        test,
        &[(CHILD, "1".to_owned())],
        &[completion_marker(test, "depth=3000")],
    );
}

#[test]
fn test_metadata_from_iterator_duplicate_drops_nested_values_on_small_stack() {
    const CHILD: &str = "RS_METADATA_FROM_ITERATOR_STACK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let depth = 3000;
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = [r#"{"version":1,"values":{"x":{"scalar":{"json":"#, &nested, "}}}}"].concat();
        assert!(input.len() < 16 * 1024, "metadata fixture exceeded input budget");
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(3072)
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .expect("bounded limits should be valid");
        let mut metadata = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
            .expect("deep metadata value should be admitted");
        let deep_value = metadata.remove("x").expect("deep value should be present");
        let entries = vec![("x".to_owned(), deep_value), ("x".to_owned(), 7_i32.into())];
        let collected: Metadata = entries.into_iter().collect();
        assert_eq!(collected.get::<i32>("x").expect("last duplicate should win"), 7);
        drop(collected);
        println!(
            "{}",
            completion_marker(
                "test_metadata_from_iterator_duplicate_drops_nested_values_on_small_stack",
                "depth=3000"
            )
        );
        return;
    }

    let test = "test_metadata_from_iterator_duplicate_drops_nested_values_on_small_stack";
    assert_small_stack_child(
        test,
        &[(CHILD, "1".to_owned())],
        &[completion_marker(test, "depth=3000")],
    );
}

#[test]
fn test_successful_libtest_exit_without_selected_child_marker_is_rejected() {
    let test = "test_name_that_does_not_exist_for_small_stack_child";
    let result = run_small_stack_child(test, &[], &[completion_marker(test, "case=expected")]);
    let error = result.expect_err("successful empty libtest selection must fail marker validation");
    assert!(
        error.contains("without completion marker"),
        "unexpected result: {error}"
    );
}

#[test]
fn test_admitted_tree_nested_value_cleanup_on_small_stack() {
    const CHILD: &str = "RS_METADATA_ADMITTED_TREE_STACK_CHILD";
    const DEPTH: &str = "RS_METADATA_ADMITTED_TREE_STACK_DEPTH";
    const CASE: &str = "RS_METADATA_ADMITTED_TREE_STACK_CASE";
    if std::env::var_os(CHILD).is_some() {
        let depth = std::env::var(DEPTH).unwrap().parse::<usize>().unwrap();
        let case = std::env::var(CASE).unwrap();
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = match case.as_str() {
            "success" => [
                r#"{"version":1,"values":{"x":{"scalar":{"json":"#,
                &nested,
                "}}}}",
            ]
            .concat(),
            "seed_error" => format!(
                r#"{{"version":1,"values":{{"a":{{"scalar":{{"json":{nested}}}}},"z":{{"scalar":{{"int32":"invalid"}}}}}}}}"#
            ),
            "depth_rejection" => [
                r#"{"version":1,"values":{"x":{"scalar":{"json":"#,
                &nested,
                "}}}}",
            ]
            .concat(),
            other => panic!("unexpected case: {other}"),
        };
        assert!(input.len() < 16 * 1024, "input exceeded 16 KiB");
        let max_depth = if case == "depth_rejection" {
            128
        } else {
            depth + 32
        };
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(max_depth)
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .unwrap();
        match case.as_str() {
            "success" => {
                let metadata = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
                    .expect("deep admitted tree should convert");
                assert_eq!(metadata.len(), 1);
                drop(metadata);
                println!("OBS result=success;value_explicitly_dropped=true");
            }
            "seed_error" => {
                let error = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
                    .expect_err("invalid later seed field should fail");
                assert!(
                    matches!(error, MetadataWireDecodeError::Decode(_)),
                    "got {error:?}"
                );
                println!("OBS result=Decode;partial_wire_cleanup=completed");
                drop(error);
            }
            "depth_rejection" => {
                let error = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
                    .expect_err("over-budget nested value should fail");
                assert!(
                    matches!(
                        error,
                        MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
                            resource: JsonResource::Depth,
                            ..
                        })
                    ),
                    "got {error:?}"
                );
                println!("OBS result=Budget(Depth);object=not_created");
                drop(error);
            }
            _ => unreachable!(),
        }
        println!(
            "OBS case={case};depth={depth};max_depth={max_depth};input_bytes={};stack=262144",
            input.len()
        );
        println!(
            "{}",
            completion_marker(
                "test_admitted_tree_nested_value_cleanup_on_small_stack",
                &format!("case={case};depth={depth}")
            )
        );
        return;
    }

    for (case, depth) in [
        ("success", 96),
        ("success", 224),
        ("success", 1024),
        ("seed_error", 1024),
        ("depth_rejection", 256),
    ] {
        let test = "test_admitted_tree_nested_value_cleanup_on_small_stack";
        let parameters = format!("case={case};depth={depth}");
        assert_small_stack_child(
            test,
            &[
                (CHILD, "1".to_owned()),
                (DEPTH, depth.to_string()),
                (CASE, case.to_owned()),
            ],
            &[completion_marker(test, &parameters)],
        );
    }
}

#[test]
fn test_metadata_conversion_cleanup_on_small_stack_around_invalid_key() {
    const CHILD: &str = "RS_METADATA_CONVERSION_STACK_CHILD";
    const POSITION: &str = "RS_METADATA_CONVERSION_STACK_POSITION";
    if std::env::var_os(CHILD).is_some() {
        let position = std::env::var(POSITION).unwrap();
        let depth = 3000;
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let deep = format!(r#"{{"scalar":{{"json":{nested}}}}}"#);
        let invalid = r#"{"collection":{"int32":[1]}}"#;
        let (first_value, second_value) = if position == "before" {
            (deep.as_str(), invalid)
        } else {
            (invalid, deep.as_str())
        };
        let input = format!(r#"{{"version":1,"values":{{"a":{first_value},"z":{second_value}}}}}"#);
        assert!(input.len() < 16 * 1024, "input exceeded 16 KiB");
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(3072)
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .unwrap();
        let error = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
            .expect_err("container payload should fail scalar conversion");
        assert!(
            matches!(error, MetadataWireDecodeError::InvalidJson(_)),
            "got {error:?}"
        );
        drop(error);
        println!(
            "OBS position={position};depth={depth};max_depth=3072;input_bytes={};stack=262144;error=InvalidJson;metadata=not_returned",
            input.len()
        );
        println!(
            "{}",
            completion_marker(
                "test_metadata_conversion_cleanup_on_small_stack_around_invalid_key",
                &format!("position={position};depth={depth}")
            )
        );
        return;
    }

    for position in ["before", "after"] {
        let test = "test_metadata_conversion_cleanup_on_small_stack_around_invalid_key";
        assert_small_stack_child(
            test,
            &[(CHILD, "1".to_owned()), (POSITION, position.to_owned())],
            &[completion_marker(
                test,
                &format!("position={position};depth=3000"),
            )],
        );
    }
}

#[cfg(feature = "schema")]
#[test]
fn test_checked_insert_rejected_nested_value_preserves_map_on_small_stack() {
    const CHILD: &str = "RS_METADATA_CHECKED_INSERT_STACK_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let depth = 3000;
        let nested = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let input = [
            r#"{"version":1,"values":{"x":{"scalar":{"json":"#,
            &nested,
            "}}}}",
        ]
        .concat();
        let json_decode = MetadataLimits::default()
            .json_decode()
            .into_builder()
            .max_depth(3072)
            .input_bytes_limit(ResourceLimit::new(JsonResource::InputBytes, 16 * 1024))
            .build();
        let limits = MetadataLimits::builder()
            .json_decode(json_decode)
            .build()
            .unwrap();
        let rejected = Metadata::decode_json_slice_with_limits(input.as_bytes(), limits)
            .expect("deep value should be admitted")
            .remove("x")
            .unwrap();
        eprintln!(
            "OBS decoded_and_removed depth={depth};max_depth=3072;input_bytes={};stack=262144",
            input.len()
        );
        let schema = MetadataSchema::builder()
            .optional("x", DataType::Int32)
            .build()
            .unwrap();
        let mut metadata = Metadata::new().with("stable", 7_i32);
        eprintln!("OBS starting_insert_checked depth={depth};error=TypeMismatch;map=unchanged");
        let error = metadata
            .insert_checked(&schema, "x", rejected)
            .expect_err("JSON value must fail Int32 schema");
        assert!(
            matches!(error, MetadataError::TypeMismatch { .. }),
            "got {error:?}"
        );
        assert_eq!(metadata.len(), 1);
        assert_eq!(metadata.get::<i32>("stable").unwrap(), 7);
        assert!(!metadata.contains_key("x"));
        println!(
            "OBS result=TypeMismatch;map_len={};stable_value=7;rejected_key_absent=true;depth={depth};max_depth=3072;stack=262144",
            metadata.len()
        );
        drop(error);
        drop(metadata);
        println!(
            "{}",
            completion_marker(
                "test_checked_insert_rejected_nested_value_preserves_map_on_small_stack",
                "depth=3000;max_depth=3072;stack=262144;error=TypeMismatch;map=unchanged"
            )
        );
        return;
    }

    let test = "test_checked_insert_rejected_nested_value_preserves_map_on_small_stack";
    assert_small_stack_child(
        test,
        &[(CHILD, "1".to_owned())],
        &[completion_marker(
            test,
            "depth=3000;max_depth=3072;stack=262144;error=TypeMismatch;map=unchanged",
        )],
    );
}
