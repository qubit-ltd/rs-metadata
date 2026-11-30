// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Expression wire tests through a root filter.

use qubit_metadata::FilterExpression;
use qubit_metadata::FilterLimits;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataFilter;
use serde_json::Deserializer;
use serde_json::from_str;
use serde_json::from_value;
use serde_json::json;
use serde_json::to_string;
use serde_json::to_value;

/// Keeps historical temporal operands readable at the nested expression
/// payload boundary and preserves their V1 bytes during migration.
#[cfg(all(feature = "time", feature = "json"))]
#[test]
fn test_filter_expression_reads_and_rewrites_historical_instant_operand() {
    const INPUT: &[u8] = br#"{"version":1,"expression":{"kind":"eq","key":"created_at","value":{"scalar":{"instant":"2026-01-02T01:02:03.120Z"}}},"options":{"numeric_comparison_policy":"exact"}}"#;
    const BASELINE_INPUT: &[u8] = br#"{"version":1,"expression":{"kind":"eq","key":"created_at","value":{"scalar":{"instant":"2026-01-02T01:02:03.12Z"}}},"options":{"numeric_comparison_policy":"exact"}}"#;

    let filter = MetadataFilter::decode_json_slice(INPUT).expect("historical filter expression should decode");
    let output = filter
        .to_json_vec()
        .expect("historical filter expression should re-encode");
    let baseline = MetadataFilter::decode_json_slice(BASELINE_INPUT)
        .expect("the baseline's shorter expression spelling should decode");
    let migrated = baseline
        .to_json_vec()
        .expect("the baseline expression should re-encode in historical precision");
    let metadata = Metadata::decode_json_slice(
        br#"{"version":1,"values":{"created_at":{"scalar":{"instant":"2026-01-02T01:02:03.120Z"}}}}"#,
    )
    .expect("historical metadata operand should decode");

    assert_eq!(output, INPUT, "the historical expression bytes should remain canonical");
    assert_eq!(
        migrated, INPUT,
        "the baseline spelling should migrate to historical precision"
    );
    assert!(
        filter.matches(&metadata),
        "the decoded temporal expression should match its historical value"
    );
}

#[test]
fn test_v1_fixed_comparison_and_membership_contracts() {
    let cases = [
        (
            FilterExpression::builder().ne("k", 1_i64).build(),
            json!({"kind":"ne","key":"k","value":{"scalar":{"int64":1}}}),
            [true, false, true, true],
        ),
        (
            FilterExpression::builder().lt("k", 2_i64).build(),
            json!({"kind":"lt","key":"k","value":{"scalar":{"int64":2}}}),
            [true, true, false, false],
        ),
        (
            FilterExpression::builder().le("k", 1_i64).build(),
            json!({"kind":"le","key":"k","value":{"scalar":{"int64":1}}}),
            [true, true, false, false],
        ),
        (
            FilterExpression::builder().gt("k", 0_i64).build(),
            json!({"kind":"gt","key":"k","value":{"scalar":{"int64":0}}}),
            [false, true, true, true],
        ),
        (
            FilterExpression::builder().ge("k", 1_i64).build(),
            json!({"kind":"ge","key":"k","value":{"scalar":{"int64":1}}}),
            [false, true, true, true],
        ),
        (
            FilterExpression::builder().in_set("k", [1_i64, 2]).build(),
            json!({"kind":"in","key":"k","values":[
                {"scalar":{"int64":1}}, {"scalar":{"int64":2}}]}),
            [false, true, true, false],
        ),
        (
            FilterExpression::builder().not_in_set("k", [2_i64, 3]).build(),
            json!({"kind":"not_in","key":"k","values":[
                {"scalar":{"int64":2}}, {"scalar":{"int64":3}}]}),
            [true, true, false, false],
        ),
    ];

    for (expression, node, outcomes) in cases {
        let filter = MetadataFilter::builder()
            .expression(expression.expect("expression should build"))
            .build()
            .expect("filter should build");
        let expected = json!({
            "version": 1,
            "expression": node,
            "options": {"numeric_comparison_policy": "exact"}
        });
        assert_eq!(to_value(&filter).expect("filter should encode"), expected);
        let decoded: MetadataFilter = from_value(expected.clone()).expect("fixed V1 sample should decode");
        assert_eq!(decoded, filter);
        for (value, outcome) in (0_i64..4).zip(outcomes) {
            assert_eq!(decoded.matches(&Metadata::new().with("k", value)), outcome);
        }
        assert!(!decoded.matches(&Metadata::new()));
        #[cfg(feature = "json")]
        {
            let input = to_string(&expected).expect("fixed V1 sample should encode as JSON");
            let bounded = MetadataFilter::decode_json_slice(input.as_bytes())
                .expect("fixed V1 sample should decode through the JSON API");
            assert_eq!(bounded, filter);
        }
    }
}

#[test]
fn test_malformed_expression_nodes_are_rejected() {
    for expression in [
        json!({"kind": "and", "children": []}),
        json!({"kind": "or", "children": [{"kind": "all"}]}),
        json!({"kind": "exists", "key": "k", "extra": true}),
    ] {
        let mut envelope = to_value(MetadataFilter::all()).expect("envelope should encode");
        envelope["expression"] = expression;
        assert!(
            from_value::<MetadataFilter>(envelope).is_err(),
            "malformed expression must be rejected"
        );
    }
}

#[test]
fn test_nested_expression_round_trips_through_filter_wire() {
    let expression = FilterExpression::builder()
        .eq("status", "active")
        .or_group(|group| group.exists("tag").not())
        .build()
        .expect("expression should build");
    let filter = MetadataFilter::builder()
        .expression(expression)
        .build()
        .expect("filter should build");
    let encoded = to_string(&filter).expect("filter should serialize");
    let decoded: MetadataFilter = from_str(&encoded).expect("filter should deserialize");

    assert_eq!(decoded, filter);
}

#[test]
fn test_filter_wire_round_trips_every_condition_and_boolean_operator() {
    let expressions = [
        FilterExpression::builder().eq("k", 1_i64).build(),
        FilterExpression::builder().ne("k", 1_i64).build(),
        FilterExpression::builder().lt("k", 1_i64).build(),
        FilterExpression::builder().le("k", 1_i64).build(),
        FilterExpression::builder().gt("k", 1_i64).build(),
        FilterExpression::builder().ge("k", 1_i64).build(),
        FilterExpression::builder().in_set("k", [1_i64, 2]).build(),
        FilterExpression::builder().not_in_set("k", [1_i64, 2]).build(),
        FilterExpression::builder().exists("k").build(),
        FilterExpression::builder().not_exists("k").build(),
        FilterExpression::builder()
            .exists("k")
            .and_group(|group| group.not_exists("j"))
            .build(),
        FilterExpression::builder()
            .exists("k")
            .or_group(|group| group.not_exists("j"))
            .build(),
        FilterExpression::builder().exists("k").not().build(),
    ];

    for expression in expressions {
        let filter = MetadataFilter::builder()
            .expression(expression.expect("expression should build"))
            .build()
            .expect("filter should build");
        let encoded = to_string(&filter).expect("wire encoding should succeed");
        let decoded: MetadataFilter = from_str(&encoded).expect("wire decoding should succeed");
        assert_eq!(decoded, filter);
    }
}

#[test]
fn test_filter_wire_rejects_invalid_operand_shapes_and_group_members() {
    let invalid_expressions = [
        json!({"kind": "eq", "key": "k", "value": {"map": {}}}),
        json!({"kind": "ne", "key": "k", "value": {"sequence": []}}),
        json!({"kind": "lt", "key": "k"}),
        json!({"kind": "le", "key": "k", "value": null}),
        json!({"kind": "gt", "key": "k", "value": {}}),
        json!({"kind": "ge", "key": "k", "value": {"scalar": null}}),
        json!({"kind": "in", "key": "k", "values": [{"map": {}}]}),
        json!({"kind": "not_in", "key": "k", "values": [{"sequence": []}]}),
        json!({"kind": "exists"}),
        json!({"kind": "not_exists", "key": 1}),
        json!({"kind": "and", "children": [null, {"kind": "all"}]}),
        json!({"kind": "or", "children": [{"kind": "all"}, null]}),
        json!({"kind": "not", "expression": null}),
        json!({"kind": "unknown"}),
    ];

    for expression in invalid_expressions {
        let mut envelope = to_value(MetadataFilter::all()).expect("envelope should encode");
        envelope["expression"] = expression;
        assert!(
            from_value::<MetadataFilter>(envelope).is_err(),
            "invalid expression must be rejected"
        );
    }
}

#[test]
fn test_validate_limits_rejects_depth_nodes_key_and_membership() {
    let cases = [
        (
            json!({
                "kind": "not",
                "expression": {"kind": "not", "expression": {"kind": "all"}}
            }),
            FilterLimits::builder()
                .max_depth(2)
                .build()
                .expect("depth limits should build"),
            "Depth value 3 exceeds the maximum of 2",
        ),
        (
            json!({
                "kind": "and",
                "children": [{"kind": "all"}, {"kind": "none"}, {"kind": "all"}]
            }),
            FilterLimits::builder()
                .max_nodes(2)
                .build()
                .expect("node limits should build"),
            "Nodes value 3 exceeds the maximum of 2",
        ),
        (
            json!({"kind": "exists", "key": "status"}),
            FilterLimits::builder()
                .max_key_bytes(4)
                .build()
                .expect("key limits should build"),
            "KeyBytes value 6 exceeds the maximum of 4",
        ),
        (
            json!({
                "kind": "in",
                "key": "k",
                "values": [
                    {"scalar": {"int32": 1}},
                    {"scalar": {"int32": 2}}
                ]
            }),
            FilterLimits::builder()
                .max_set_values(1)
                .build()
                .expect("membership limits should build"),
            "SetValues value 2 exceeds the maximum of 1",
        ),
    ];

    for (expression, limits, expected_error) in cases {
        let envelope = json!({
            "version": 1,
            "expression": expression,
            "options": {"numeric_comparison_policy": "exact"}
        });
        let encoded = to_string(&envelope).expect("wire envelope should encode");
        let mut deserializer = Deserializer::from_str(&encoded);
        let error = MetadataFilter::deserialize_with_filter_limits(&mut deserializer, limits)
            .expect_err("expression should exceed receiver limits");

        assert!(
            error.to_string().contains(expected_error),
            "unexpected limit error: {error}"
        );
    }
}

#[test]
fn test_into_expression_rejects_non_scalar_operands_and_short_groups() {
    let invalid_expressions = [
        json!({
            "kind": "eq",
            "key": "k",
            "value": {"collection": {"int32": [1, 2]}}
        }),
        json!({"kind": "and", "children": [{"kind": "all"}]}),
    ];

    for expression in invalid_expressions {
        let envelope = json!({
            "version": 1,
            "expression": expression,
            "options": {"numeric_comparison_policy": "exact"}
        });
        assert!(
            from_value::<MetadataFilter>(envelope).is_err(),
            "invalid expression should be rejected"
        );
    }

    let three_children = json!({
        "version": 1,
        "expression": {
            "kind": "or",
            "children": [{"kind": "all"}, {"kind": "none"}, {"kind": "all"}]
        },
        "options": {"numeric_comparison_policy": "exact"}
    });
    assert!(
        from_value::<MetadataFilter>(three_children).is_ok(),
        "three-child groups should fold into an expression"
    );
}
