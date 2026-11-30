// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Seed that extracts a top-level wire version without interpreting its body.

use std::fmt;

use serde::de::DeserializeSeed;
use serde::de::Deserializer;
use serde::de::Error as DeError;
use serde::de::IgnoredAny;
use serde::de::MapAccess;
use serde::de::Visitor;

/// Extracts the required top-level `version` field and ignores every other
/// field. The JSON admission pass still validates the complete document,
/// rejects duplicate keys, and charges the shared resource budget.
pub(crate) struct MetadataWireVersionSeed;

impl<'de> DeserializeSeed<'de> for MetadataWireVersionSeed {
    type Value = u8;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(MetadataWireVersionVisitor)
    }
}

struct MetadataWireVersionVisitor;

impl<'de> Visitor<'de> for MetadataWireVersionVisitor {
    type Value = u8;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a wire envelope with an unsigned 8-bit version")
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut version = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "version" {
                if version.is_some() {
                    return Err(DeError::duplicate_field("version"));
                }
                version = Some(map.next_value::<u8>()?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        version.ok_or_else(|| DeError::missing_field("version"))
    }
}
