// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
use std::error::Error;

use qubit_budget::json::JsonResource;
use qubit_json::decode::JsonDecodeError;
use qubit_json::decode::JsonDecoder;
use qubit_json::decode::JsonSyntaxError;
use qubit_metadata::Metadata;
use qubit_metadata::MetadataWireDecodeError;

#[test]
fn test_json_errors_keep_the_shared_source_identity() {
    let direct_error: JsonDecodeError<JsonResource> = JsonDecoder::<JsonResource>::unlimited()
        .decode_value_str("{")
        .expect_err("invalid JSON must fail");
    let converted: MetadataWireDecodeError = direct_error.into();
    assert!(matches!(converted, MetadataWireDecodeError::Syntax(_)));

    match Metadata::decode_json_slice(b"{").expect_err("invalid JSON must fail") {
        MetadataWireDecodeError::Syntax(syntax) => {
            let _: &JsonSyntaxError = &syntax;
        }
        error => panic!("expected Syntax, got {error:?}"),
    }

    let decode_error = Metadata::decode_json_slice(b"\xff").expect_err("invalid UTF-8 must fail");
    let _: &JsonDecodeError<JsonResource> = match &decode_error {
        MetadataWireDecodeError::Decode(error) => error,
        error => panic!("expected Decode, got {error:?}"),
    };
    let source = Error::source(&decode_error).expect("Decode retains its shared source");
    assert!(source.downcast_ref::<JsonDecodeError<JsonResource>>().is_some());
}
