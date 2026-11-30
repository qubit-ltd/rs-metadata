// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Serde map visitor for extracting a metadata wire version.

use std::fmt;

use serde::de::Error as DeError;
use serde::de::IgnoredAny;
use serde::de::MapAccess;
use serde::de::Visitor;

/// Extracts the required top-level `version` field and ignores all other
/// fields.
pub(super) struct MetadataWireVersionVisitor;

impl<'de> Visitor<'de> for MetadataWireVersionVisitor {
    /// The unsigned version extracted from the envelope.
    type Value = u8;

    /// Describes the envelope shape accepted by this visitor.
    ///
    /// # Parameters
    ///
    /// * `formatter` - Receives the expected value description.
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a wire envelope with an unsigned 8-bit version")
    }

    /// Reads the version and consumes all other map values without interpreting
    /// them.
    ///
    /// # Type Parameters
    ///
    /// * `A` - Map access implementation supplied by Serde.
    ///
    /// # Parameters
    ///
    /// * `map` - The envelope fields to inspect.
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
