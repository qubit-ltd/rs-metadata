// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Tests for structured metadata JSON decoding errors.

#![cfg(feature = "json")]

use std::error::Error;
use std::io;

use qubit_budget::BudgetError;
use qubit_budget::Observation;
use qubit_budget::QuantityConversionError;
use qubit_budget::QuantityMeasurement;
use qubit_budget::json::JsonResource;
use qubit_json::decode::DiagnosticPolicy;
use qubit_json::decode::JsonDecodeError;
use qubit_json::decode::JsonDecodeErrorKind;
use qubit_json::decode::JsonDecoder;
use qubit_json::decode::JsonRootKind;
use qubit_json::decode::NormalizingJsonDecodePolicy;
use qubit_json::decode::NormalizingJsonDecoder;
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
use serde_json::Value;
use serde_json::from_str;
#[cfg(feature = "schema")]
use serde_json::to_value;
use serde_json::to_vec;

/// Produces a read failure with a sentinel message for redaction assertions.
struct FailedRead;

impl io::Read for FailedRead {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "private-read-detail"))
    }
}

#[test]
fn test_read_error_obeys_diagnostic_policy_and_preserves_source_chain() {
    for policy in [DiagnosticPolicy::Redacted, DiagnosticPolicy::Detailed] {
        let mut decoder =
            JsonDecoder::with_limits(MetadataLimits::default().json_decode()).with_diagnostic_policy(policy);
        let json_error = decoder
            .decode_input::<Value, _>(&mut FailedRead)
            .expect_err("input read should fail");
        let error = MetadataWireDecodeError::from(json_error);

        let MetadataWireDecodeError::Read { kind, source } = &error else {
            panic!("read failures must retain their structured metadata variant");
        };
        assert_eq!(*kind, io::ErrorKind::PermissionDenied);
        assert_eq!(error.source().is_some(), policy == DiagnosticPolicy::Detailed);

        let display = error.to_string();
        let debug = format!("{error:?}");
        if policy == DiagnosticPolicy::Redacted {
            assert!(source.is_none());
            assert!(error.source().is_none());
            assert!(!display.contains("private-read-detail"));
            assert!(!debug.contains("private-read-detail"));
        } else {
            let source = source.as_ref().expect("detailed diagnostics retain read source");
            assert!(source.to_string().contains("private-read-detail"));
            let chain_source = error.source().expect("detailed source chain");
            assert!(chain_source.to_string().contains("private-read-detail"));
            assert!(display.contains("PermissionDenied"));
        }
    }
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_unsupported_version_retains_version_number() {
    let input = br#"{"version":7,"expression":{"kind":"all"},"options":{"numeric_comparison_policy":"exact"}}"#;
    let error = MetadataFilter::decode_json_slice_with_limits(input, MetadataLimits::default(), FilterLimits::MAX)
        .expect_err("filter version");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 7 }
    ));
}

#[cfg(feature = "filter")]
#[test]
fn test_filter_unknown_version_precedes_v1_expression_interpretation() {
    let input = br#"{"expression":"not-an-expression","options":null,"version":2}"#;
    let error = MetadataFilter::decode_json_slice_with_limits(input, MetadataLimits::default(), FilterLimits::MAX)
        .expect_err("unknown version must win over V1 body errors");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 2 }
    ));
}

#[test]
fn test_budget_error_preserves_source_chain() {
    let error = MetadataWireDecodeError::Budget(BudgetError::LimitExceeded {
        resource: JsonResource::InputBytes,
        observed: Observation::Exact(5),
        maximum: 4,
    });
    assert!(error.to_string().contains("InputBytes"));
    assert!(error.source().is_some());
}

#[test]
fn test_invalid_json_preserves_source_chain() {
    let error = MetadataWireDecodeError::InvalidJson(from_str::<Value>("{").expect_err("input should be malformed"));
    assert!(error.source().is_some());
}

#[test]
fn test_quantity_error_preserves_source_chain() {
    let source = QuantityConversionError::new(QuantityMeasurement::U64(9), "u8");
    let error = MetadataWireDecodeError::Quantity {
        resource: JsonResource::InputBytes,
        source,
    };
    assert!(error.to_string().contains("u8"));
    assert!(error.source().is_some());
}

#[test]
fn test_domain_error_exposes_structured_source_without_values() {
    let metadata = Metadata::new().with("private-key", "private-value");
    let input = to_vec(&metadata).expect("wire");
    let limits = MetadataLimits::builder()
        .max_key_bytes(2)
        .build()
        .expect("limits should build");
    let error = Metadata::decode_json_slice_with_limits(&input, limits).expect_err("key limit");
    assert!(error.source().expect("domain source").is::<MetadataError>());
    let message = error.to_string();
    assert!(message.contains("KeyBytes"));
    assert!(!message.contains("private-key"));
    assert!(!message.contains("private-value"));
}

#[test]
fn test_invalid_limits_preserves_structured_error_as_source() {
    use qubit_metadata::MetadataLimitKind;

    let source = MetadataError::InvalidMetadataLimit {
        kind: MetadataLimitKind::SchemaFields,
        value: usize::MAX,
        maximum: 4_096,
    };
    let error = MetadataWireDecodeError::InvalidLimits(source.clone());
    assert_eq!(error.to_string(), source.to_string());
    assert_eq!(
        error.source().and_then(|source| source.downcast_ref::<MetadataError>()),
        Some(&source)
    );
}

#[test]
fn test_unsupported_version_has_safe_diagnostic_and_no_synthetic_source() {
    let error = Metadata::decode_json_slice(br#"{"version":7,"values":{}}"#).expect_err("version");
    assert_eq!(error.to_string(), "Unsupported metadata wire version 7; expected 1");
    assert!(error.source().is_none());
}

#[test]
fn test_metadata_unknown_version_precedes_v1_body_interpretation() {
    let input = br#"{"values":{"k":{"not_a_value":true}},"version":2}"#;
    let error = Metadata::decode_json_slice(input).expect_err("unknown version must win over V1 body errors");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 2 }
    ));
}

#[test]
fn test_metadata_invalid_v1_body_retains_shared_decode_error() {
    let input = br#"{"version":1,"values":"not-a-map"}"#;
    let error = Metadata::decode_json_slice(input).expect_err("malformed V1 body must fail");
    let MetadataWireDecodeError::Decode(error) = error else {
        panic!("malformed V1 body should retain the shared Decode category");
    };
    assert_eq!(error.kind(), JsonDecodeErrorKind::Deserialize);
}

#[test]
fn test_metadata_version_range_and_required_field_errors_remain_decode() {
    for (input, label) in [
        (br#"{"version":0,"values":{}}"#.as_slice(), "zero"),
        (br#"{"version":255,"values":{}}"#.as_slice(), "255"),
    ] {
        let error = Metadata::decode_json_slice(input).expect_err("supported u8 range but unsupported version");
        assert!(
            matches!(error, MetadataWireDecodeError::UnsupportedVersion { .. }),
            "{label}: {error:?}"
        );
    }
    for input in [
        br#"{"version":256,"values":{}}"#.as_slice(),
        br#"{"version":"2","values":{}}"#.as_slice(),
        br#"{"values":{}}"#.as_slice(),
        br#"{"version":1,"version":2,"values":{}}"#.as_slice(),
    ] {
        assert!(matches!(
            Metadata::decode_json_slice(input),
            Err(MetadataWireDecodeError::Decode(_))
        ));
    }
}

#[cfg(feature = "schema")]
#[test]
fn test_schema_unsupported_version_retains_version_number() {
    let schema = MetadataSchema::default();
    let mut wire = to_value(schema).expect("schema");
    wire["version"] = 7.into();
    let error = MetadataSchema::decode_json_slice(&to_vec(&wire).expect("wire")).expect_err("schema version");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion { expected: 1, actual: 7 }
    ));
}

#[cfg(feature = "schema")]
#[test]
fn test_schema_unknown_version_precedes_v1_body_interpretation() {
    let input = br#"{"fields":"not-a-field-map","version":255}"#;
    let error = MetadataSchema::decode_json_slice(input).expect_err("unknown version must win over V1 body errors");
    assert!(matches!(
        error,
        MetadataWireDecodeError::UnsupportedVersion {
            expected: 1,
            actual: 255
        }
    ));
}

#[test]
fn test_wire_seed_errors_keep_decode_category_bytes_and_default_redaction() {
    let metadata = br#"{"version":1,"values":"not-a-map"}"#;
    let cases: Vec<(&[u8], Result<(), MetadataWireDecodeError>)> =
        vec![(metadata, Metadata::decode_json_slice(metadata).map(|_| ()))];
    #[cfg(feature = "schema")]
    let cases = {
        let schema: &[u8] = br#"{"version":1,"fields":"not-a-map","unknown_metadata_field_policy":"reject","unknown_filter_field_policy":"reject"}"#;
        cases
            .into_iter()
            .chain(std::iter::once((
                schema,
                MetadataSchema::decode_json_slice(schema).map(|_| ()),
            )))
            .collect::<Vec<_>>()
    };
    #[cfg(feature = "filter")]
    let cases = {
        let filter: &[u8] =
            br#"{"version":1,"expression":"not-an-expression","options":{"numeric_comparison_policy":"exact"}}"#;
        cases
            .into_iter()
            .chain(std::iter::once((
                filter,
                MetadataFilter::decode_json_slice(filter).map(|_| ()),
            )))
            .collect::<Vec<_>>()
    };

    for (input, result) in cases {
        let error = result.expect_err("malformed V1 seed should fail");
        let MetadataWireDecodeError::Decode(shared) = error else {
            panic!("V1 seed failure should use shared Decode: {error:?}");
        };
        assert_eq!(shared.kind(), JsonDecodeErrorKind::Deserialize);
        assert_eq!(shared.raw_input_bytes(), input.len());
        assert_eq!(shared.line(), None, "Value deserialization errors have no source line");
        assert_eq!(
            shared.column(),
            None,
            "Value deserialization errors have no source column"
        );
        assert_eq!(shared.diagnostic_policy(), DiagnosticPolicy::Redacted);
        assert!(
            shared.source().is_none(),
            "default diagnostics redact input-derived sources"
        );
    }
}

#[test]
fn test_wire_version_field_type_errors_keep_shared_decode_category() {
    let input = br#"{"version":"1","values":{}}"#;
    assert!(matches!(
        Metadata::decode_json_slice(input),
        Err(MetadataWireDecodeError::Decode(error)) if error.kind() == JsonDecodeErrorKind::Deserialize
    ));
    #[cfg(feature = "schema")]
    assert!(matches!(
        MetadataSchema::decode_json_slice(input),
        Err(MetadataWireDecodeError::Decode(error)) if error.kind() == JsonDecodeErrorKind::Deserialize
    ));
    #[cfg(feature = "filter")]
    assert!(matches!(
        MetadataFilter::decode_json_slice(input),
        Err(MetadataWireDecodeError::Decode(error)) if error.kind() == JsonDecodeErrorKind::Deserialize
    ));
}

#[test]
fn test_shared_deserialize_error_preserves_diagnostic_policy() {
    for policy in [DiagnosticPolicy::Redacted, DiagnosticPolicy::Detailed] {
        let mut decoder =
            JsonDecoder::with_limits(MetadataLimits::default().json_decode()).with_diagnostic_policy(policy);
        let shared = decoder
            .decode_str::<Metadata>(r#"{"values":{}}"#)
            .expect_err("version is required");
        assert_eq!(shared.kind(), JsonDecodeErrorKind::Deserialize);
        let error = MetadataWireDecodeError::from(shared);
        let MetadataWireDecodeError::Decode(shared) = &error else {
            panic!("shared deserialization facts must be preserved");
        };
        assert_eq!(shared.diagnostic_policy(), policy);
        assert_eq!(shared.kind(), JsonDecodeErrorKind::Deserialize);
        assert_eq!(shared.source().is_some(), policy == DiagnosticPolicy::Detailed);
        assert!(error.source().expect("shared error wrapper").is::<JsonDecodeError>());
        if policy == DiagnosticPolicy::Redacted {
            assert!(!format!("{error:?}").contains("missing field"));
        } else {
            assert!(
                shared
                    .source()
                    .expect("original serde source")
                    .to_string()
                    .contains("version")
            );
        }
    }
}

#[test]
fn test_shared_invalid_utf8_retains_offset() {
    let mut decoder = JsonDecoder::with_limits(MetadataLimits::default().json_decode());
    let shared = decoder.decode_utf8::<Value>(&[b' ', 0xff]).expect_err("invalid UTF-8");
    let MetadataWireDecodeError::Decode(shared) = MetadataWireDecodeError::from(shared) else {
        panic!("UTF-8 facts must be preserved");
    };
    assert_eq!(shared.kind(), JsonDecodeErrorKind::InvalidUtf8);
    assert_eq!(shared.utf8_valid_up_to(), Some(1));
    assert_eq!(shared.utf8_error_len(), Some(1));
    assert!(shared.source().is_none());
}

#[test]
fn test_metadata_public_decode_coordinates_follow_error_stage() {
    let lexical = Metadata::decode_json_slice(b"{,").expect_err("malformed JSON must fail lexically");
    let MetadataWireDecodeError::Syntax(lexical) = lexical else {
        panic!("lexical input errors must retain Syntax: {lexical:?}");
    };
    assert_eq!(lexical.line(), 1);
    assert_eq!(lexical.column(), 2);

    let early_utf8 = Metadata::decode_json_slice(&[b' ', 0xff]).expect_err("invalid UTF-8 must fail");
    let MetadataWireDecodeError::Decode(early_utf8) = early_utf8 else {
        panic!("early UTF-8 decoding errors must retain Decode: {early_utf8:?}");
    };
    assert_eq!(early_utf8.kind(), JsonDecodeErrorKind::InvalidUtf8);
    assert_eq!(early_utf8.line(), None);
    assert_eq!(early_utf8.column(), None);
}

#[test]
fn test_shared_unexpected_top_level_retains_kinds() {
    let mut decoder = JsonDecoder::with_limits(MetadataLimits::default().json_decode());
    let shared = decoder
        .decode_object_str::<Value>("[]")
        .expect_err("an object is required");
    let MetadataWireDecodeError::Decode(shared) = MetadataWireDecodeError::from(shared) else {
        panic!("top-level kinds must be preserved");
    };
    assert_eq!(shared.kind(), JsonDecodeErrorKind::UnexpectedTopLevel);
    assert_eq!(shared.expected_top_level(), Some(JsonRootKind::Object));
    assert_eq!(shared.actual_top_level(), Some(JsonRootKind::Array));
}

#[test]
fn test_shared_normalized_empty_input_retains_category() {
    let mut decoder = NormalizingJsonDecoder::with_limits(
        NormalizingJsonDecodePolicy::default(),
        MetadataLimits::default().json_decode(),
    );
    let shared = decoder
        .decode_str::<Value>("")
        .expect_err("normalization leaves no document");
    assert_eq!(shared.kind(), JsonDecodeErrorKind::EmptyInput);
    let stage = shared.stage();
    let MetadataWireDecodeError::Decode(shared) = MetadataWireDecodeError::from(shared) else {
        panic!("empty-input category must be preserved");
    };
    assert_eq!(shared.kind(), JsonDecodeErrorKind::EmptyInput);
    assert_eq!(shared.stage(), stage);
    assert_eq!(shared.raw_input_bytes(), 0);
}
