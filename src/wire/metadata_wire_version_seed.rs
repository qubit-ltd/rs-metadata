// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Seed that extracts a top-level wire version without interpreting its body.

use qubit_budget::json::JsonDecodeLimits;
use qubit_budget::json::JsonDecodeSession;
use qubit_budget::json::JsonResource;
use qubit_json::decode::DiagnosticPolicy;
use qubit_json::decode::JsonDecodeError;
use qubit_json::decode::JsonDecoder;
use qubit_json::value::SafeJsonValue;
use serde::de::DeserializeSeed;
use serde::de::Deserializer;
use serde_json::Value;
use stacker::maybe_grow;

use super::metadata_wire_version_visitor::MetadataWireVersionVisitor;

/// Admits the complete JSON source before a wire seed classifies its envelope.
///
/// # Parameters
///
/// * `input` - Complete JSON source to admit before classifying its envelope.
/// * `limits` - Resource limits shared by the admission and fallback passes.
///
/// The successful path materializes the unique-key tree once. If tree
/// materialization fails, a fresh session with identical limits rechecks the
/// complete input using the version seed, which ignores all body values. This
/// preserves syntax and budget precedence without changing successful-path
/// allocation behavior.
pub(crate) fn admit_metadata_wire_json(
    input: &[u8],
    limits: JsonDecodeLimits,
) -> Result<SafeJsonValue, JsonDecodeError<JsonResource>> {
    let mut decoder = JsonDecoder::new(JsonDecodeSession::from_limits(limits));
    match decoder.decode_value_utf8(input) {
        Ok(document) => Ok(document),
        Err(error) if error.materialization_error_reason().is_some() => {
            match JsonDecoder::new(JsonDecodeSession::from_limits(limits))
                .decode_unique_seed_utf8(MetadataWireVersionSeed, input)
            {
                Err(recheck_error) => Err(recheck_error),
                Ok(_) => Err(error),
            }
        }
        Err(error) => Err(error),
    }
}

/// Extracts the required top-level `version` field and ignores every other
/// field. The JSON admission pass still validates the complete document,
/// rejects duplicate keys, and charges the shared resource budget.
pub(crate) struct MetadataWireVersionSeed;

/// Decodes a seed from an already-admitted unique-key tree exactly once.
///
/// # Type Parameters
///
/// * `S` - Seed used to deserialize the admitted JSON value.
/// * `F` - Factory that creates the seed for this decoding attempt.
/// * `T` - Value produced by the seed.
///
/// # Parameters
///
/// * `value` - Already-admitted JSON value with unique object keys.
/// * `seed` - Factory that creates the seed to deserialize the value.
///
/// # Returns
///
/// The decoded value from the admitted tree, or the original Serde error.
pub(crate) fn decode_from_unique_tree<S, F, T>(value: &Value, seed: F) -> Result<T, serde_json::Error>
where
    F: FnOnce() -> S,
    S: for<'de> DeserializeSeed<'de, Value = T>,
{
    maybe_grow(512 * 1024, 4 * 1024 * 1024, || seed().deserialize(value))
}

/// Wraps an error produced by deserializing an admitted tree with the shared
/// JSON diagnostic model and selected diagnostic policy.
///
/// # Parameters
///
/// * `source` - Serde error produced by a seed on the admitted tree.
/// * `raw_input_bytes` - Length of the original JSON input in bytes.
/// * `diagnostic_policy` - Whether to retain the original Serde error source.
///
/// # Returns
///
/// A shared deserialization error retaining the original byte count and
/// backend coordinates without parsing the input again.
pub(crate) fn admitted_tree_decode_error(
    source: serde_json::Error,
    raw_input_bytes: usize,
    diagnostic_policy: DiagnosticPolicy,
) -> JsonDecodeError<JsonResource> {
    JsonDecodeError::from_deserialization_error(source, raw_input_bytes, diagnostic_policy)
}

impl<'de> DeserializeSeed<'de> for MetadataWireVersionSeed {
    /// The unsigned version value extracted from the envelope.
    type Value = u8;

    /// Deserializes the envelope map and extracts its `version` field.
    ///
    /// # Type Parameters
    ///
    /// * `D` - Deserializer providing the envelope map.
    ///
    /// # Parameters
    ///
    /// * `deserializer` - Source of the envelope map.
    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(MetadataWireVersionVisitor)
    }
}

#[cfg(test)]
mod tests {
    use qubit_budget::json::JsonDecodeSession;
    use qubit_json::decode::DiagnosticPolicy;
    use qubit_json::decode::JsonDecoder;
    use qubit_value::ValueWirePayloadV1Seed;
    use serde::Serialize;

    use super::MetadataWireVersionSeed;
    use super::decode_from_unique_tree;
    use crate::MetadataWireDecodeError;
    use crate::wire::MetadataWireV1Seed;
    use crate::wire::StrictStringMapValueSeed;

    #[test]
    fn test_admitted_tree_decode_error_preserves_policy_and_shared_error_chain() {
        use std::error::Error;

        use qubit_json::decode::JsonDecodeErrorSource;

        let source = || {
            serde_json::from_value::<u8>(serde_json::Value::String("private detail".to_owned()))
                .expect_err("a string cannot deserialize as an unsigned integer")
        };
        let redacted = super::admitted_tree_decode_error(source(), 42, DiagnosticPolicy::Redacted);
        assert_eq!(redacted.diagnostic_policy(), DiagnosticPolicy::Redacted);
        assert!(matches!(
            redacted.into_source(),
            JsonDecodeErrorSource::Deserialize { source: None, .. }
        ));

        let detailed = super::admitted_tree_decode_error(source(), 42, DiagnosticPolicy::Detailed);
        assert_eq!(detailed.diagnostic_policy(), DiagnosticPolicy::Detailed);
        assert!(matches!(
            detailed.clone().into_source(),
            JsonDecodeErrorSource::Deserialize { source: Some(_), .. }
        ));

        let outer = MetadataWireDecodeError::from(detailed);
        let shared = Error::source(&outer).expect("outer metadata error should retain the shared error");
        let serde = Error::source(shared).expect("detailed shared error should retain the Serde error");
        assert!(serde.downcast_ref::<serde_json::Error>().is_some());
    }

    fn metadata_seed() -> MetadataWireV1Seed<StrictStringMapValueSeed<ValueWirePayloadV1Seed>> {
        MetadataWireV1Seed::new(StrictStringMapValueSeed::new(
            crate::constants::STRICT_STRING_MAP_MAX_ENTRIES,
            crate::constants::STRICT_STRING_MAP_MAX_KEY_BYTES,
            ValueWirePayloadV1Seed::new(),
        ))
    }

    fn fast_decode(
        input: &[u8],
    ) -> Result<
        crate::wire::MetadataWireV1<crate::wire::StrictStringMap<qubit_value::ValueWirePayloadV1>>,
        MetadataWireDecodeError,
    > {
        let limits = crate::default_json_decode_limits();
        let mut decoder = JsonDecoder::new(JsonDecodeSession::from_limits(limits));
        let document = decoder
            .decode_value_utf8(input)
            .map_err(MetadataWireDecodeError::from)?;
        let version = decode_from_unique_tree(document.as_value(), || MetadataWireVersionSeed).map_err(|error| {
            MetadataWireDecodeError::from(super::admitted_tree_decode_error(
                error,
                input.len(),
                DiagnosticPolicy::Redacted,
            ))
        })?;
        if version != crate::wire::METADATA_WIRE_VERSION_V1 {
            return Err(MetadataWireDecodeError::UnsupportedVersion {
                expected: crate::wire::METADATA_WIRE_VERSION_V1,
                actual: version,
            });
        }
        decode_from_unique_tree(document.as_value(), metadata_seed).map_err(|error| {
            MetadataWireDecodeError::from(super::admitted_tree_decode_error(
                error,
                input.len(),
                DiagnosticPolicy::Redacted,
            ))
        })
    }

    fn reencode(
        wire: &crate::wire::MetadataWireV1<crate::wire::StrictStringMap<qubit_value::ValueWirePayloadV1>>,
    ) -> Vec<u8> {
        #[derive(Serialize)]
        struct Reencoded<'a, T> {
            version: u8,
            values: &'a std::collections::BTreeMap<String, T>,
        }

        serde_json::to_vec(&Reencoded {
            version: wire.version,
            values: &wire.values.0,
        })
        .expect("V1 wire should re-encode")
    }

    #[test]
    fn test_v1_seed_is_created_once_after_admission_even_when_it_fails() {
        let prefix = r#"{"version":1,"values":{},"ignored":""#;
        let suffix = r#""}"#;
        let input = format!("{prefix}{}{suffix}", "x".repeat(200_000 - prefix.len() - suffix.len()));
        assert_eq!(input.len(), 200_000, "the probe should use a 200 kB admitted document");
        let document = JsonDecoder::new(JsonDecodeSession::from_limits(crate::default_json_decode_limits()))
            .decode_value_utf8(input.as_bytes())
            .expect("valid JSON should be admitted");
        let version_seed_count = std::cell::Cell::new(0);
        let version = decode_from_unique_tree(document.as_value(), || {
            version_seed_count.set(version_seed_count.get() + 1);
            MetadataWireVersionSeed
        })
        .expect("version seed should read the cached tree");
        assert_eq!(version, 1);
        assert_eq!(
            version_seed_count.get(),
            1,
            "version seed should consume the cached tree once"
        );

        let v1_seed_count = std::cell::Cell::new(0);
        let result = decode_from_unique_tree(document.as_value(), || {
            v1_seed_count.set(v1_seed_count.get() + 1);
            metadata_seed()
        });

        assert!(result.is_err(), "unknown V1 envelope field should fail deserialization");
        assert_eq!(v1_seed_count.get(), 1, "V1 seed should consume the cached tree once");
    }

    #[test]
    fn test_safe_tree_matches_unique_seed_numeric_boundaries_and_reencoding() {
        let input = br#"{"version":1,"values":{"int64_min":{"scalar":{"int64":-9223372036854775808}},"int64_max":{"scalar":{"int64":9223372036854775807}},"uint64_max":{"scalar":{"uint64":18446744073709551615}},"float64_precise":{"scalar":{"float64":0.12345678901234567890123456789}}}}"#;
        let limits = crate::default_json_decode_limits();
        let baseline = JsonDecoder::new(JsonDecodeSession::from_limits(limits))
            .decode_unique_seed_utf8(metadata_seed(), input)
            .expect("baseline unique-seed decoder should accept representable V1 numbers");
        let fast = fast_decode(input).expect("SafeJsonValue path should accept representable V1 numbers");
        assert_eq!(baseline.version, fast.version);
        assert_eq!(baseline.values.0, fast.values.0);
        assert_eq!(reencode(&baseline), reencode(&fast));
    }

    #[test]
    fn test_safe_tree_matches_unique_seed_out_of_range_numeric_errors() {
        for input in [
            br#"{"version":1,"values":{"value":{"scalar":{"int64":9223372036854775808}}}}"#.as_slice(),
            br#"{"version":1,"values":{"value":{"scalar":{"int64":-9223372036854775809}}}}"#.as_slice(),
            br#"{"version":1,"values":{"value":{"scalar":{"uint64":18446744073709551616}}}}"#.as_slice(),
        ] {
            let limits = crate::default_json_decode_limits();
            let baseline = match JsonDecoder::new(JsonDecodeSession::from_limits(limits))
                .decode_unique_seed_utf8(metadata_seed(), input)
            {
                Ok(_) => panic!("out-of-range numeric token must be rejected by baseline decoder"),
                Err(error) => error,
            };
            let fast = match fast_decode(input) {
                Ok(_) => panic!("SafeJsonValue path must reject same token"),
                Err(error) => error,
            };
            let baseline = MetadataWireDecodeError::from(baseline);
            assert_eq!(
                std::mem::discriminant(&baseline),
                std::mem::discriminant(&fast),
                "numeric error category differs: {baseline:?} vs {fast:?}"
            );
            assert_eq!(baseline.to_string(), fast.to_string());
        }
    }

    #[cfg(feature = "big-integer")]
    #[test]
    fn test_safe_tree_matches_unique_seed_wide_integer_decimal_strings() {
        let input = br#"{"version":1,"values":{"int128_min":{"scalar":{"int128":"-170141183460469231731687303715884105728"}},"uint128_max":{"scalar":{"uint128":"340282366920938463463374607431768211455"}}}}"#;
        let limits = crate::default_json_decode_limits();
        let baseline = JsonDecoder::new(JsonDecodeSession::from_limits(limits))
            .decode_unique_seed_utf8(metadata_seed(), input)
            .expect("baseline unique-seed decoder should accept canonical wide integer strings");
        let fast = fast_decode(input).expect("SafeJsonValue path should preserve wide integers");
        assert_eq!(baseline.values.0, fast.values.0);
        assert_eq!(reencode(&baseline), reencode(&fast));
    }

    #[test]
    fn test_unknown_version_still_precedes_valid_uninterpreted_numeric_body() {
        for input in [
            br#"{"version":255,"values":{"ignored":{"scalar":{"float64":0.12345678901234567890123456789}}}}"#
                .as_slice(),
            br#"{"version":255,"values":{"ignored":{"scalar":{"int64":9223372036854775808}}}}"#.as_slice(),
        ] {
            assert!(matches!(
                fast_decode(input),
                Err(MetadataWireDecodeError::UnsupportedVersion {
                    expected: 1,
                    actual: 255
                })
            ));
        }
    }

    #[test]
    fn test_serde_json_baseline_and_safe_tree_agree_on_number_tree() {
        struct ValueSeed;

        impl<'de> serde::de::DeserializeSeed<'de> for ValueSeed {
            type Value = serde_json::Value;

            fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                serde_json::Value::deserialize(deserializer)
            }
        }

        use serde::Deserialize;

        for input in [
            br#"[-9223372036854775808,9223372036854775807,18446744073709551615,0.12345678901234567890123456789]"#
                .as_slice(),
            br#"[9223372036854775808,-9223372036854775809,18446744073709551616]"#.as_slice(),
        ] {
            let limits = crate::default_json_decode_limits();
            let baseline =
                JsonDecoder::new(JsonDecodeSession::from_limits(limits)).decode_unique_seed_utf8(ValueSeed, input);
            let tree = JsonDecoder::new(JsonDecodeSession::from_limits(limits)).decode_value_utf8(input);
            match (baseline, tree) {
                (Ok(baseline), Ok(tree)) => assert_eq!(baseline, *tree.as_value()),
                (Err(baseline), Err(tree)) => assert_eq!(baseline.kind(), tree.kind()),
                (baseline, tree) => panic!("numeric tree acceptance differs: {baseline:?} vs {tree:?}"),
            }
        }
    }
}
