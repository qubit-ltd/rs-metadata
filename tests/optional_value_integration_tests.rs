// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Integration coverage for optional scalar value families.

#[cfg(feature = "time")]
mod time_values {
    use qubit_datatype::DataType;
    use qubit_metadata::Metadata;
    use time::Date;
    use time::Month;
    use time::PrimitiveDateTime;
    use time::Time;
    use time::UtcDateTime;

    #[test]
    fn test_strict_reads_preserve_time_types() {
        let date = Date::from_calendar_date(2024, Month::February, 29).unwrap();
        let time = Time::from_hms(12, 34, 56).unwrap();
        let datetime = PrimitiveDateTime::new(date, time);
        let instant = UtcDateTime::from_unix_timestamp(1_709_212_496).unwrap();
        let metadata = Metadata::new()
            .with("date", date)
            .with("time", time)
            .with("datetime", datetime)
            .with("instant", instant);

        assert_eq!(metadata.get::<Date>("date").unwrap(), date);
        assert_eq!(metadata.get::<Time>("time").unwrap(), time);
        assert_eq!(metadata.get::<PrimitiveDateTime>("datetime").unwrap(), datetime);
        assert_eq!(metadata.get::<UtcDateTime>("instant").unwrap(), instant);
        assert!(metadata.get::<String>("date").is_err());
        assert_eq!(metadata.get_raw("date").unwrap().data_type(), DataType::Date);

        #[cfg(feature = "json")]
        {
            use qubit_budget::BudgetError;
            use qubit_budget::ResourceLimit;
            use qubit_budget::json::JsonEncodeLimits;
            use qubit_budget::json::JsonResource;
            use qubit_metadata::MetadataWireEncodeError;

            let bytes = metadata.to_json_vec().unwrap();
            assert_eq!(serde_json::to_vec(&metadata).unwrap(), bytes);
            let decoded = Metadata::decode_json_slice(&bytes).unwrap();
            assert_eq!(decoded, metadata);
            assert_eq!(decoded.get_raw("date").unwrap().data_type(), DataType::Date);
            assert_eq!(decoded.get_raw("time").unwrap().data_type(), DataType::Time);
            assert_eq!(decoded.get_raw("datetime").unwrap().data_type(), DataType::DateTime);
            assert_eq!(decoded.get_raw("instant").unwrap().data_type(), DataType::Instant);
            let limits = JsonEncodeLimits::builder()
                .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
                .build();
            assert!(matches!(
                metadata.to_json_vec_with_limits(limits),
                Err(MetadataWireEncodeError::Budget(BudgetError::Insufficient {
                    resource: JsonResource::OutputBytes,
                    ..
                }))
            ));
        }

        #[cfg(feature = "schema")]
        {
            let date_schema = qubit_metadata::MetadataSchema::builder()
                .required("date", DataType::Date)
                .build()
                .unwrap();
            assert!(date_schema.validate(&Metadata::new().with("date", date)).is_ok());
            let wrong_schema = qubit_metadata::MetadataSchema::builder()
                .required("date", DataType::String)
                .build()
                .unwrap();
            assert!(wrong_schema.validate(&Metadata::new().with("date", date)).is_err());
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn test_temporal_v1_wire_round_trips_through_metadata() {
        let date = Date::from_calendar_date(2024, Month::February, 29).unwrap();
        let time = Time::from_hms_nano(12, 34, 56, 120_000_000).unwrap();
        let datetime = PrimitiveDateTime::new(date, time);
        let instant = UtcDateTime::from_unix_timestamp(1_709_210_096).unwrap();
        let metadata = Metadata::new()
            .with("date", date)
            .with("time", time)
            .with("datetime", datetime)
            .with("instant", instant);

        let expected = r#"{"version":1,"values":{"date":{"scalar":{"date":"2024-02-29"}},"datetime":{"scalar":{"datetime":"2024-02-29T12:34:56.120"}},"instant":{"scalar":{"instant":"2024-02-29T12:34:56Z"}},"time":{"scalar":{"time":"12:34:56.120"}}}}"#;
        let encoded = metadata.to_json_vec().unwrap();
        assert_eq!(encoded, expected.as_bytes());
        assert_eq!(serde_json::to_vec(&metadata).unwrap(), encoded);
        let decoded = Metadata::decode_json_slice(&encoded).unwrap();
        assert_eq!(decoded, metadata);

        let mut writer = Vec::new();
        metadata.to_json_writer(&mut writer).unwrap();
        assert_eq!(writer, encoded);
    }

    #[cfg(feature = "json")]
    #[test]
    fn test_temporal_v1_fraction_widths_keep_canonical_bytes() {
        use serde_json::from_slice;

        // The first six spellings are historical canonical forms. The final
        // spelling exercises the parser's precision truncation at nanoseconds.
        let fractions = [
            (".001", ".001"),
            (".010", ".010"),
            (".000002", ".000002"),
            (".000020", ".000020"),
            (".123456789", ".123456789"),
            ("", ""),
            (".8", ".800"),
        ];

        for (input_fraction, canonical_fraction) in fractions {
            for (data_type, field, suffix) in [
                ("time", "time", ""),
                ("datetime", "datetime", ""),
                ("instant", "instant", "Z"),
            ] {
                let value = match data_type {
                    "time" => format!("12:34:56{input_fraction}"),
                    _ => format!("2024-02-29T12:34:56{input_fraction}{suffix}"),
                };
                let canonical = match data_type {
                    "time" => format!("12:34:56{canonical_fraction}"),
                    _ => format!("2024-02-29T12:34:56{canonical_fraction}{suffix}"),
                };
                let input = format!(r#"{{"version":1,"values":{{"v":{{"scalar":{{"{field}":"{value}"}}}}}}}}"#);
                let expected = format!(r#"{{"version":1,"values":{{"v":{{"scalar":{{"{field}":"{canonical}"}}}}}}}}"#);
                let metadata = Metadata::decode_json_slice(input.as_bytes())
                    .unwrap_or_else(|error| panic!("{data_type} {value} should decode: {error}"));
                let ordinary: Metadata = from_slice(input.as_bytes()).unwrap();
                assert_eq!(ordinary, metadata, "Serde disagreed for {data_type} {value}");
                assert_eq!(metadata.to_json_vec().unwrap(), expected.as_bytes());
                assert_eq!(serde_json::to_vec(&metadata).unwrap(), expected.as_bytes());
                assert_eq!(
                    Metadata::decode_json_slice_with_limits(
                        input.as_bytes(),
                        qubit_metadata::MetadataLimits::default(),
                    )
                    .unwrap(),
                    metadata,
                    "bounded decode disagreed for {data_type} {value}"
                );
                assert_eq!(
                    metadata
                        .to_json_vec_with_limits(qubit_metadata::default_json_encode_limits())
                        .unwrap(),
                    expected.as_bytes()
                );
                let mut writer = Vec::new();
                metadata.to_json_writer(&mut writer).unwrap();
                assert_eq!(writer, expected.as_bytes());
                metadata
                    .validate_json_with_limits(qubit_metadata::default_json_encode_limits())
                    .unwrap();
            }
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn test_temporal_v1_rejects_leap_seconds_without_panicking() {
        use qubit_metadata::MetadataWireDecodeError;

        let input = br#"{"version":1,"values":{"v":{"scalar":{"instant":"2016-12-31T23:59:60Z"}}}}"#;
        let decoded = std::panic::catch_unwind(|| Metadata::decode_json_slice(input));
        assert!(decoded.is_ok(), "decoding a leap second panicked");
        assert!(matches!(
            decoded.unwrap(),
            Err(MetadataWireDecodeError::InvalidJson(_) | MetadataWireDecodeError::Decode(_))
        ));
    }

    #[cfg(feature = "json")]
    #[test]
    fn test_temporal_v1_rejects_extended_instant_year_without_panicking() {
        use qubit_metadata::MetadataWireDecodeError;
        use qubit_metadata::MetadataWireEncodeError;

        let input = br#"{"version":1,"values":{"v":{"scalar":{"instant":"+10000-01-01T00:00:00Z"}}}}"#;
        let decoded = std::panic::catch_unwind(|| Metadata::decode_json_slice(input));
        assert!(decoded.is_ok(), "decoding an expanded instant year panicked");
        match decoded.unwrap() {
            Err(MetadataWireDecodeError::InvalidJson(_) | MetadataWireDecodeError::Decode(_)) => {}
            Ok(metadata) => {
                assert!(matches!(metadata.to_json_vec(), Err(MetadataWireEncodeError::Json(_))));
                assert!(matches!(
                    metadata.validate_json_with_limits(qubit_metadata::default_json_encode_limits()),
                    Err(MetadataWireEncodeError::Json(_))
                ));
                let mut writer = Vec::new();
                assert!(matches!(
                    metadata.to_json_writer(&mut writer),
                    Err(MetadataWireEncodeError::Json(_))
                ));
            }
            Err(error) => panic!("unexpected structured rejection for expanded year: {error}"),
        }
    }

    #[test]
    fn test_utc_conversion_rejects_year_boundary_crossings_without_panicking() {
        let metadata = Metadata::new()
            .with("below", "0000-01-01T00:00:00+00:01")
            .with("above", "9999-12-31T23:59:59-00:01");

        for key in ["below", "above"] {
            let result = std::panic::catch_unwind(|| metadata.convert::<UtcDateTime>(key));
            assert!(result.is_ok(), "conversion for {key} panicked");
            assert!(result.unwrap().is_err(), "conversion for {key} must be rejected");
        }
    }

    #[cfg(feature = "filter")]
    #[test]
    fn test_temporal_payloads_cover_filter_comparisons_and_sets() {
        use qubit_metadata::FilterExpression;
        use qubit_metadata::MetadataFilter;

        let date = Date::from_calendar_date(2024, Month::February, 29).unwrap();
        let expressions = [
            FilterExpression::builder().eq("date", date).build().unwrap(),
            FilterExpression::builder().ne("date", date).build().unwrap(),
            FilterExpression::builder().lt("date", date).build().unwrap(),
            FilterExpression::builder().le("date", date).build().unwrap(),
            FilterExpression::builder().gt("date", date).build().unwrap(),
            FilterExpression::builder().ge("date", date).build().unwrap(),
            FilterExpression::builder().in_set("date", [date]).build().unwrap(),
            FilterExpression::builder().not_in_set("date", [date]).build().unwrap(),
        ];

        for expression in expressions {
            let filter = MetadataFilter::builder().expression(expression).build().unwrap();
            let encoded = filter.to_json_vec().unwrap();
            assert_eq!(serde_json::to_vec(&filter).unwrap(), encoded);
            assert_eq!(MetadataFilter::decode_json_slice(&encoded).unwrap(), filter);
            assert_eq!(
                MetadataFilter::decode_json_slice_with_limits(
                    &encoded,
                    qubit_metadata::MetadataLimits::default(),
                    qubit_metadata::FilterLimits::MAX,
                )
                .unwrap(),
                filter
            );
            let mut writer = Vec::new();
            filter.to_json_writer(&mut writer).unwrap();
            assert_eq!(writer, encoded);
            assert!(std::str::from_utf8(&encoded).unwrap().contains("2024-02-29"));
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn test_temporal_fraction_filter_operations_keep_canonical_bytes() {
        use qubit_metadata::FilterExpression;
        use qubit_metadata::MetadataFilter;

        let time = Time::from_hms_milli(12, 34, 56, 10).unwrap();
        let payload = r#"{"scalar":{"time":"12:34:56.010"}}"#;
        let cases = [
            ("eq", FilterExpression::builder().eq("t", time).build().unwrap()),
            ("ne", FilterExpression::builder().ne("t", time).build().unwrap()),
            ("lt", FilterExpression::builder().lt("t", time).build().unwrap()),
            ("le", FilterExpression::builder().le("t", time).build().unwrap()),
            ("gt", FilterExpression::builder().gt("t", time).build().unwrap()),
            ("ge", FilterExpression::builder().ge("t", time).build().unwrap()),
            ("in", FilterExpression::builder().in_set("t", [time]).build().unwrap()),
            (
                "not_in",
                FilterExpression::builder().not_in_set("t", [time]).build().unwrap(),
            ),
        ];

        for (operator, expression) in cases {
            let filter = MetadataFilter::builder().expression(expression).build().unwrap();
            let values = match operator {
                "in" | "not_in" => format!("[{}]", payload),
                _ => payload.to_owned(),
            };
            let member = if operator == "in" || operator == "not_in" {
                "values"
            } else {
                "value"
            };
            let expected = format!(
                r#"{{"version":1,"expression":{{"kind":"{operator}","key":"t","{member}":{values}}},"options":{{"numeric_comparison_policy":"exact"}}}}"#
            );
            let encoded = filter.to_json_vec().unwrap();
            assert_eq!(encoded, expected.as_bytes());
            assert_eq!(
                filter
                    .to_json_vec_with_limits(qubit_metadata::default_json_encode_limits())
                    .unwrap(),
                expected.as_bytes()
            );
            assert_eq!(serde_json::to_vec(&filter).unwrap(), expected.as_bytes());
            assert_eq!(MetadataFilter::decode_json_slice(&encoded).unwrap(), filter);
            assert_eq!(
                MetadataFilter::decode_json_slice_with_limits(
                    &encoded,
                    qubit_metadata::MetadataLimits::default(),
                    qubit_metadata::FilterLimits::MAX,
                )
                .unwrap(),
                filter
            );
            let mut writer = Vec::new();
            filter.to_json_writer(&mut writer).unwrap();
            assert_eq!(writer, expected.as_bytes());
        }
    }
}

#[cfg(not(feature = "time"))]
#[test]
fn test_temporal_unset_datatypes_remain_available_without_time_payloads() {
    use std::str::FromStr;

    use qubit_datatype::DataType;
    use qubit_metadata::Metadata;
    use qubit_value::Value;

    for data_type in ["date", "time", "datetime", "instant"] {
        let data_type = DataType::from_str(data_type).unwrap();
        let metadata = Metadata::new().with("temporal", Value::Unset(data_type));
        assert!(metadata.get::<String>("temporal").is_err());
        assert_eq!(metadata.get_raw("temporal").unwrap().data_type(), data_type);
    }
}

#[cfg(feature = "big-integer")]
mod big_integer_values {
    use std::str::FromStr;

    use num_bigint::BigInt;
    use qubit_datatype::DataType;
    use qubit_metadata::Metadata;

    #[test]
    fn test_strict_reads_preserve_wide_integers() {
        let positive = BigInt::from_str("170141183460469231731687303715884105728").unwrap();
        let negative = BigInt::from_str("-170141183460469231731687303715884105729").unwrap();
        let metadata = Metadata::new()
            .with("positive", positive.clone())
            .with("negative", negative.clone());

        assert_eq!(metadata.get::<BigInt>("positive").unwrap(), positive);
        assert_eq!(metadata.get::<BigInt>("negative").unwrap(), negative);
        assert!(metadata.get::<i128>("positive").is_err());
        assert_eq!(metadata.get_raw("positive").unwrap().data_type(), DataType::BigInteger);

        #[cfg(feature = "json")]
        {
            use qubit_budget::BudgetError;
            use qubit_budget::ResourceLimit;
            use qubit_budget::json::JsonEncodeLimits;
            use qubit_budget::json::JsonResource;
            use qubit_metadata::MetadataWireEncodeError;

            let bytes = metadata.to_json_vec().unwrap();
            assert_eq!(serde_json::to_vec(&metadata).unwrap(), bytes);
            let decoded = Metadata::decode_json_slice(&bytes).unwrap();
            assert_eq!(decoded, metadata);
            assert_eq!(decoded.get_raw("positive").unwrap().data_type(), DataType::BigInteger);
            assert_eq!(decoded.get::<BigInt>("negative").unwrap(), negative);
            let limits = JsonEncodeLimits::builder()
                .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
                .build();
            assert!(matches!(
                metadata.to_json_vec_with_limits(limits),
                Err(MetadataWireEncodeError::Budget(BudgetError::Insufficient {
                    resource: JsonResource::OutputBytes,
                    ..
                }))
            ));
        }

        #[cfg(feature = "schema")]
        {
            let schema = qubit_metadata::MetadataSchema::builder()
                .required("positive", DataType::BigInteger)
                .build()
                .unwrap();
            let checked = Metadata::new()
                .with_checked(&schema, "positive", positive.clone())
                .unwrap();
            assert_eq!(checked.get::<BigInt>("positive").unwrap(), positive);
            let mismatch = qubit_metadata::MetadataSchema::builder()
                .required("positive", DataType::BigDecimal)
                .build()
                .unwrap();
            assert!(
                Metadata::new()
                    .with_checked(&mismatch, "positive", positive.clone())
                    .is_err()
            );
        }

        #[cfg(feature = "filter")]
        {
            let expression = qubit_metadata::FilterExpression::builder()
                .eq("positive", positive.clone())
                .build()
                .unwrap();
            let filter = qubit_metadata::MetadataFilter::builder()
                .expression(expression)
                .build()
                .unwrap();
            assert!(filter.matches(&Metadata::new().with("positive", positive)));
            assert!(!filter.matches(&Metadata::new().with("positive", BigInt::from(7))));
        }
    }
}

#[cfg(feature = "big-decimal")]
mod big_decimal_values {
    use std::str::FromStr;

    use bigdecimal::BigDecimal;
    use qubit_datatype::DataType;
    use qubit_metadata::Metadata;

    #[test]
    fn test_strict_reads_preserve_wide_decimals() {
        let decimal = BigDecimal::from_str("9007199254740993.1234567890123456789").unwrap();
        let metadata = Metadata::new().with("decimal", decimal.clone());

        assert_eq!(metadata.get::<BigDecimal>("decimal").unwrap(), decimal);
        assert!(metadata.get::<f64>("decimal").is_err());
        assert_eq!(metadata.get_raw("decimal").unwrap().data_type(), DataType::BigDecimal);

        #[cfg(feature = "json")]
        {
            use qubit_budget::BudgetError;
            use qubit_budget::ResourceLimit;
            use qubit_budget::json::JsonEncodeLimits;
            use qubit_budget::json::JsonResource;
            use qubit_metadata::MetadataWireEncodeError;

            let bytes = metadata.to_json_vec().unwrap();
            let decoded = Metadata::decode_json_slice(&bytes).unwrap();
            assert_eq!(decoded, metadata);
            assert_eq!(decoded.get::<BigDecimal>("decimal").unwrap(), decimal);
            assert_eq!(decoded.get_raw("decimal").unwrap().data_type(), DataType::BigDecimal);
            let limits = JsonEncodeLimits::builder()
                .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
                .build();
            assert!(matches!(
                metadata.to_json_vec_with_limits(limits),
                Err(MetadataWireEncodeError::Budget(BudgetError::Insufficient {
                    resource: JsonResource::OutputBytes,
                    ..
                }))
            ));
        }

        #[cfg(feature = "schema")]
        {
            let schema = qubit_metadata::MetadataSchema::builder()
                .required("decimal", DataType::BigDecimal)
                .build()
                .unwrap();
            let checked = Metadata::new()
                .with_checked(&schema, "decimal", decimal.clone())
                .unwrap();
            assert_eq!(checked.get::<BigDecimal>("decimal").unwrap(), decimal);
            let mismatch = qubit_metadata::MetadataSchema::builder()
                .required("decimal", DataType::BigInteger)
                .build()
                .unwrap();
            assert!(
                Metadata::new()
                    .with_checked(&mismatch, "decimal", decimal.clone())
                    .is_err()
            );
        }

        #[cfg(feature = "filter")]
        {
            let expression = qubit_metadata::FilterExpression::builder()
                .eq("decimal", decimal.clone())
                .build()
                .unwrap();
            let filter = qubit_metadata::MetadataFilter::builder()
                .expression(expression)
                .build()
                .unwrap();
            assert!(filter.matches(&Metadata::new().with("decimal", decimal)));
            assert!(!filter.matches(&Metadata::new().with("decimal", BigDecimal::from(2))));
        }
    }
}

#[cfg(feature = "url")]
mod url_values {
    use qubit_datatype::DataType;
    use qubit_metadata::Metadata;
    use url::Url;

    #[test]
    fn test_strict_reads_preserve_url_values() {
        let url = Url::parse("https://example.com/café/items?tag=rust&mode=full").unwrap();
        let metadata = Metadata::new().with("url", url.clone());

        assert_eq!(metadata.get::<Url>("url").unwrap(), url);
        assert!(metadata.get::<String>("url").is_err());
        assert_eq!(metadata.get_raw("url").unwrap().data_type(), DataType::Url);

        #[cfg(feature = "json")]
        {
            use qubit_budget::BudgetError;
            use qubit_budget::ResourceLimit;
            use qubit_budget::json::JsonEncodeLimits;
            use qubit_budget::json::JsonResource;
            use qubit_metadata::MetadataWireEncodeError;

            let bytes = metadata.to_json_vec().unwrap();
            let decoded = Metadata::decode_json_slice(&bytes).unwrap();
            assert_eq!(decoded, metadata);
            assert_eq!(decoded.get::<Url>("url").unwrap(), url);
            assert_eq!(decoded.get_raw("url").unwrap().data_type(), DataType::Url);
            let limits = JsonEncodeLimits::builder()
                .output_bytes_limit(ResourceLimit::new(JsonResource::OutputBytes, 1))
                .build();
            assert!(matches!(
                metadata.to_json_vec_with_limits(limits),
                Err(MetadataWireEncodeError::Budget(BudgetError::Insufficient {
                    resource: JsonResource::OutputBytes,
                    ..
                }))
            ));
        }

        #[cfg(feature = "schema")]
        {
            let schema = qubit_metadata::MetadataSchema::builder()
                .required("url", DataType::Url)
                .build()
                .unwrap();
            assert!(schema.validate(&Metadata::new().with("url", url.clone())).is_ok());
            let wrong_schema = qubit_metadata::MetadataSchema::builder()
                .required("url", DataType::String)
                .build()
                .unwrap();
            assert!(wrong_schema.validate(&Metadata::new().with("url", url)).is_err());
        }
    }
}
