// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Internal strict wire envelopes for core metadata types.

mod internal;
#[cfg(feature = "schema")]
mod metadata_schema_wire_v1;
#[cfg(feature = "schema")]
mod metadata_schema_wire_v1_seed;
mod metadata_wire_v1;
mod metadata_wire_v1_seed;
mod metadata_wire_values_ref;
#[cfg(feature = "json")]
mod metadata_wire_version_seed;
#[cfg(feature = "json")]
mod metadata_wire_version_visitor;
mod strict_string_map;
mod strict_string_map_seed;
mod strict_string_map_value_seed;

#[cfg(feature = "schema")]
pub(crate) use metadata_schema_wire_v1::METADATA_SCHEMA_WIRE_VERSION_V1;
#[cfg(feature = "schema")]
pub(crate) use metadata_schema_wire_v1::MetadataSchemaWireV1;
#[cfg(feature = "schema")]
pub(crate) use metadata_schema_wire_v1_seed::MetadataSchemaWireV1Seed;
pub(crate) use metadata_wire_v1::METADATA_WIRE_VERSION_V1;
pub(crate) use metadata_wire_v1::MetadataWireV1;
pub(crate) use metadata_wire_v1_seed::MetadataWireV1Seed;
pub(crate) use metadata_wire_values_ref::MetadataWireValuesRef;
#[cfg(feature = "json")]
pub(crate) use metadata_wire_version_seed::MetadataWireVersionSeed;
#[cfg(feature = "json")]
pub(crate) use metadata_wire_version_seed::admit_metadata_wire_json;
#[cfg(feature = "json")]
pub(crate) use metadata_wire_version_seed::admitted_tree_decode_error;
#[cfg(feature = "json")]
pub(crate) use metadata_wire_version_seed::decode_from_unique_tree;
pub(crate) use strict_string_map::StrictStringMap;
#[cfg(all(feature = "json", feature = "schema"))]
pub(crate) use strict_string_map_seed::StrictStringMapSeed;
pub(crate) use strict_string_map_value_seed::StrictStringMapValueSeed;
