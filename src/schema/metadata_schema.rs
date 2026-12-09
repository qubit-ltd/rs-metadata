// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! [`MetadataSchema`] — schema validation for metadata and filters.

// Implements filter validation and its private compatibility checks.
mod filter_validation;

#[cfg(feature = "json")]
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
#[cfg(feature = "json")]
use std::io::Write;
#[cfg(feature = "json")]
use std::rc::Rc;

#[cfg(feature = "json")]
use qubit_budget::json::JsonEncodeLimits;
#[cfg(feature = "json")]
use qubit_budget::json::JsonEncodeSession;
use qubit_datatype::DataType;
#[cfg(feature = "json")]
use qubit_json::encode::JsonEncoder;
use qubit_redact::Redact;
use qubit_redact::RedactionWriter;
use qubit_redact::Redactor;
use qubit_value::Value;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de;
use serde::ser::Error as SerError;

use crate::Metadata;
use crate::MetadataError;
use crate::MetadataResult;
use crate::MetadataValidationError;
use crate::MetadataValidationResult;
use crate::constants::STRICT_STRING_MAP_MAX_ENTRIES;
use crate::constants::STRICT_STRING_MAP_MAX_KEY_BYTES;
#[cfg(feature = "json")]
use crate::metadata_limits::MetadataLimits;
use crate::schema::MetadataField;
use crate::schema::MetadataSchemaBuilder;
use crate::schema::UnknownFilterFieldPolicy;
use crate::schema::UnknownMetadataFieldPolicy;
use crate::schema::internal::SchemaFields;
use crate::wire::METADATA_SCHEMA_WIRE_VERSION_V1;
use crate::wire::MetadataSchemaWireV1;
#[cfg(feature = "json")]
use crate::wire::MetadataSchemaWireV1Seed;
#[cfg(feature = "json")]
use crate::wire::MetadataWireVersionSeed;
use crate::wire::StrictStringMap;
#[cfg(feature = "json")]
use crate::wire::StrictStringMapSeed;
#[cfg(feature = "json")]
use crate::wire::admit_metadata_wire_json;
#[cfg(feature = "json")]
use crate::wire::admitted_tree_decode_error;
#[cfg(feature = "json")]
use crate::wire::decode_from_unique_tree;

/// Schema for metadata fields.
///
/// A schema declares valid keys, their concrete [`DataType`], and whether they
/// are required. It can validate actual [`Metadata`] values and validate that a
/// [`crate::MetadataFilter`] references known fields with compatible operators.
///
/// # Examples
///
/// ```
/// use qubit_datatype::DataType;
/// use qubit_metadata::Metadata;
/// use qubit_metadata::MetadataSchema;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let metadata = Metadata::new().with("tenant", "acme");
/// let schema = MetadataSchema::builder()
///     .required("tenant", DataType::String)
///     .build()?;
/// schema.validate(&metadata)?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct MetadataSchema {
    /// Field definitions keyed by metadata key.
    fields: BTreeMap<String, MetadataField>,
    /// How validation handles unknown metadata keys.
    unknown_metadata_field_policy: UnknownMetadataFieldPolicy,
    /// How validation handles unknown filter keys.
    unknown_filter_field_policy: UnknownFilterFieldPolicy,
}

impl fmt::Debug for MetadataSchema {
    /// Writes the strict-policy diagnostic representation.
    ///
    /// # Parameters
    ///
    /// * `formatter` - Formatter receiving the redacted representation.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let output = Redactor::strict().redact_text(self);
        let text = output.text_or_marker("<redaction incomplete>");
        formatter.write_str(text.as_ref())
    }
}

impl Redact for MetadataSchema {
    /// Writes schema fields through one cumulative diagnostic budget.
    ///
    /// # Parameters
    ///
    /// * `writer` - Redaction writer receiving the schema representation.
    fn write_redacted(&self, writer: &mut RedactionWriter<'_>) {
        writer.record("MetadataSchema", |fields| {
            fields.nested("fields", &SchemaFields(&self.fields));
            fields.unmarked("unknown_metadata_field_policy", || self.unknown_metadata_field_policy);
            fields.unmarked("unknown_filter_field_policy", || self.unknown_filter_field_policy);
        });
    }
}

impl MetadataSchema {
    /// Creates a schema builder.
    ///
    /// # Returns
    ///
    /// An empty schema builder using the default unknown-field policy.
    #[inline]
    #[must_use]
    pub fn builder() -> MetadataSchemaBuilder {
        MetadataSchemaBuilder::default()
    }

    /// Creates a schema from field definitions and unknown-field policies.
    ///
    /// # Parameters
    ///
    /// * `fields` - Field definitions keyed by metadata key.
    /// * `unknown_metadata_field_policy` - Policy for undeclared metadata keys.
    /// * `unknown_filter_field_policy` - Policy for undeclared filter keys.
    ///
    /// # Returns
    ///
    /// A new immutable schema.
    #[must_use]
    #[inline]
    pub(crate) fn new(
        fields: BTreeMap<String, MetadataField>,
        unknown_metadata_field_policy: UnknownMetadataFieldPolicy,
        unknown_filter_field_policy: UnknownFilterFieldPolicy,
    ) -> Self {
        Self {
            fields,
            unknown_metadata_field_policy,
            unknown_filter_field_policy,
        }
    }

    /// Decodes a strict metadata-schema JSON envelope using the metadata
    /// profile.
    ///
    /// The complete unique-key JSON source tree is first materialized under
    /// the shared JSON decode budgets. The schema wire seed then enforces
    /// schema field and key limits while constructing the domain value.
    /// Version dispatch occurs after shared syntax, duplicate-key, and budget
    /// validation. A legal unknown version returns
    /// [`crate::MetadataWireDecodeError::UnsupportedVersion`] before the body
    /// or V1 domain limits are interpreted. If initial tree
    /// materialization fails, the decoder rechecks the input in an independent
    /// session with the same limits; a syntax or budget error from that
    /// recheck takes precedence, otherwise the original materialization error
    /// is retained when rechecking succeeds. Any failed recheck returns its
    /// own error. This admission recheck runs only for materialization errors.
    ///
    /// # Parameters
    ///
    /// * `input` - Complete untrusted JSON input.
    ///
    /// # Returns
    ///
    /// The decoded metadata schema.
    ///
    /// # Errors
    ///
    /// Returns `Budget` or `Quantity` when shared JSON traversal exceeds a
    /// configured limit, `Domain` for schema field/key limits,
    /// `UnsupportedVersion` for a version mismatch, and `InvalidLimits` for
    /// invalid metadata limits. Empty input and lexical JSON errors return
    /// `Syntax`; shared decoder failures such as invalid UTF-8, unexpected
    /// top-level types, or deserialization failures return `Decode`.
    #[cfg(feature = "json")]
    #[inline]
    pub fn decode_json_slice(input: &[u8]) -> Result<Self, crate::MetadataWireDecodeError> {
        Self::decode_json_slice_with_limits(input, MetadataLimits::default())
    }

    /// Decodes a strict metadata-schema JSON envelope after applying
    /// `limits`.
    ///
    /// The complete unique-key JSON source tree is first materialized under
    /// the shared JSON decode budgets. The schema wire seed then enforces
    /// schema field and key limits while constructing the domain value. A
    /// shared budget failure therefore takes precedence when both stages
    /// would reject the input. A legal unknown version returns
    /// `UnsupportedVersion` before its body or V1 domain limits are
    /// interpreted, and only after the complete JSON source has passed shared
    /// syntax, duplicate-key, and budget checks. If initial tree
    /// materialization fails, the decoder rechecks the input in an independent
    /// session with the same limits; a syntax or budget error from that
    /// recheck takes precedence, otherwise the original materialization error
    /// is retained when rechecking succeeds. Any failed recheck returns its
    /// own error. This admission recheck runs only for materialization errors.
    ///
    /// # Parameters
    ///
    /// * `input` - Complete untrusted JSON input.
    /// * `limits` - Shared JSON limits for this decoding session.
    ///
    /// # Returns
    ///
    /// The decoded metadata schema.
    ///
    /// # Errors
    ///
    /// Returns `Budget` or `Quantity` when shared JSON traversal exceeds a
    /// configured limit, `Domain` for schema field/key limits,
    /// `UnsupportedVersion` for a version mismatch, and `InvalidLimits` for
    /// invalid metadata limits. Empty input and lexical JSON errors return
    /// `Syntax`; shared decoder failures such as invalid UTF-8, unexpected
    /// top-level types, or deserialization failures return `Decode`.
    #[cfg(feature = "json")]
    pub fn decode_json_slice_with_limits(
        input: &[u8],
        limits: MetadataLimits,
    ) -> Result<Self, crate::MetadataWireDecodeError> {
        limits
            .validate()
            .map_err(crate::MetadataWireDecodeError::InvalidLimits)?;
        let document =
            admit_metadata_wire_json(input, limits.json_decode()).map_err(crate::MetadataWireDecodeError::from)?;
        let version = decode_from_unique_tree(document.as_value(), || MetadataWireVersionSeed).map_err(|error| {
            crate::MetadataWireDecodeError::from(admitted_tree_decode_error(
                error,
                input.len(),
                qubit_json::decode::DiagnosticPolicy::Redacted,
            ))
        })?;
        if version != METADATA_SCHEMA_WIRE_VERSION_V1 {
            return Err(crate::MetadataWireDecodeError::UnsupportedVersion {
                expected: METADATA_SCHEMA_WIRE_VERSION_V1,
                actual: version,
            });
        }
        let error_slot = Rc::new(RefCell::new(None));
        let wire = decode_from_unique_tree(document.as_value(), || {
            MetadataSchemaWireV1Seed::new(
                StrictStringMapSeed::new(limits.max_schema_fields(), limits.max_key_bytes())
                    .with_error_slot(Rc::clone(&error_slot)),
            )
        })
        .map_err(|error| {
            error_slot.borrow_mut().take().map_or_else(
                || {
                    crate::MetadataWireDecodeError::from(admitted_tree_decode_error(
                        error,
                        input.len(),
                        qubit_json::decode::DiagnosticPolicy::Redacted,
                    ))
                },
                crate::MetadataWireDecodeError::Domain,
            )
        })?;
        Ok(Self::new(
            wire.fields.into_inner(),
            wire.unknown_metadata_field_policy,
            wire.unknown_filter_field_policy,
        ))
    }

    /// Encodes this schema with the default JSON budget profile
    /// ([`crate::default_json_encode_limits`]).
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError::Domain`] when the schema
    /// exceeds a V1 wire limit, before checking JSON output budgets.
    /// Returns [`crate::MetadataWireEncodeError`] when encoding exceeds a
    /// default JSON budget or serialization fails.
    ///
    /// # Returns
    ///
    /// The compact JSON bytes representing this schema.
    #[cfg(feature = "json")]
    pub fn to_json_vec(&self) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.to_json_vec_with_limits(crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this schema with caller-provided JSON budgets.
    ///
    /// # Parameters
    ///
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when a schema field count or
    /// key exceeds the V1 wire limit, encoding exceeds a JSON budget, or
    /// serialization fails. Schema wire-limit errors are reported as
    /// `Domain(MetadataError::WireLimitExceeded { .. })` before JSON budgets.
    ///
    /// # Returns
    ///
    /// The compact JSON bytes representing this schema.
    #[cfg(feature = "json")]
    pub fn to_json_vec_with_limits(&self, limits: JsonEncodeLimits) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.validate_wire_contract()
            .map_err(crate::MetadataWireEncodeError::Domain)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session).to_vec(self).map_err(Into::into)
    }

    /// Encodes this schema to a writer with the default JSON budget profile
    /// ([`crate::default_json_encode_limits`]).
    ///
    /// The complete compact JSON document is buffered and validated before
    /// the first write to `writer`. A budget or serialization failure leaves
    /// the destination untouched by this operation. A destination I/O error
    /// may leave a written prefix; this method does not provide atomic writes
    /// or rollback. Applications own persistence and retry semantics. Passing
    /// `&mut writer` retains access to the writer after this call. This method
    /// does not call `flush`; if buffered output must be flushed, call
    /// `flush` yourself and handle its separate I/O error. Decode limits do
    /// not affect output budgets; use
    /// [`Self::to_json_writer_with_limits`] to provide explicit output budgets.
    ///
    /// # Returns
    ///
    /// `Ok(())` after the buffered document is written successfully.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer receiving the encoded JSON document.
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination receiving the complete compact JSON document.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when a schema field count or
    /// key exceeds the V1 wire limit, a JSON budget or serialization failure
    /// occurs before writing, or the destination writer rejects bytes. Schema
    /// wire-limit errors are reported as
    /// `Domain(MetadataError::WireLimitExceeded { .. })` before JSON budgets.
    #[cfg(feature = "json")]
    pub fn to_json_writer<W>(&self, writer: W) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.to_json_writer_with_limits(writer, crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this schema to a writer with caller-provided JSON budgets.
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination receiving the complete compact JSON document.
    /// * `limits` - Explicit output and JSON-value budgets for this operation.
    ///
    /// The complete compact JSON document is buffered and validated before
    /// the first write to `writer`. A budget or serialization failure leaves
    /// the destination untouched by this operation. A destination I/O error
    /// may leave a written prefix; this method does not provide atomic writes
    /// or rollback. Applications own persistence and retry semantics. Passing
    /// `&mut writer` retains access to the writer after this call. This method
    /// does not call `flush`; if buffered output must be flushed, call
    /// `flush` yourself and handle its separate I/O error. Output budgets come
    /// only from the explicitly supplied `limits`; decode limits
    /// do not affect them.
    ///
    /// # Returns
    ///
    /// `Ok(())` after the buffered document is written successfully.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError::Domain`] when the schema
    /// exceeds a V1 wire limit. Wire-contract validation runs before JSON
    /// output budgets. Budget or serialization failures occur before any
    /// destination write; destination I/O errors may leave a written prefix.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer receiving the encoded JSON document.
    #[cfg(feature = "json")]
    pub fn to_json_writer_with_limits<W>(
        &self,
        mut writer: W,
        limits: JsonEncodeLimits,
    ) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.validate_wire_contract()
            .map_err(crate::MetadataWireEncodeError::Domain)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session)
            .write_buffered(&mut writer, self)
            .map_err(Into::into)
    }

    /// Returns the field definition for `key`.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to look up.
    ///
    /// # Returns
    ///
    /// `Some` field definition for a declared key; otherwise, `None`.
    #[inline]
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&MetadataField> {
        self.fields.get(key)
    }

    /// Returns the declared data type for `key`.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to look up.
    ///
    /// # Returns
    ///
    /// `Some` declared data type for a known key; otherwise, `None`.
    #[inline]
    #[must_use]
    pub fn field_type(&self, key: &str) -> Option<DataType> {
        self.field(key).map(MetadataField::data_type)
    }

    /// Returns the policy for undeclared metadata fields.
    ///
    /// # Returns
    ///
    /// The policy applied to undeclared metadata keys.
    #[inline]
    pub fn unknown_metadata_field_policy(&self) -> UnknownMetadataFieldPolicy {
        self.unknown_metadata_field_policy
    }

    /// Returns the policy for undeclared filter fields.
    ///
    /// # Returns
    ///
    /// The policy applied to filter keys not declared in this schema.
    #[inline]
    #[must_use]
    pub fn unknown_filter_field_policy(&self) -> UnknownFilterFieldPolicy {
        self.unknown_filter_field_policy
    }

    /// Returns an iterator over schema fields in key-sorted order.
    ///
    /// # Returns
    ///
    /// An iterator yielding key and field-definition pairs.
    #[inline]
    #[must_use = "the schema field iterator must be consumed to inspect fields"]
    pub fn fields(&self) -> impl Iterator<Item = (&str, &MetadataField)> {
        self.fields.iter().map(|(key, field)| (key.as_str(), field))
    }

    /// Validates a metadata object against this schema.
    ///
    /// # Parameters
    ///
    /// * `meta` - Metadata object to validate.
    ///
    /// # Returns
    ///
    /// `Ok(())` when every entry satisfies the schema.
    ///
    /// # Errors
    ///
    /// Returns an aggregate error containing every required-field,
    /// declared-type, and unknown-field issue discovered during this
    /// validation pass.
    pub fn validate(&self, meta: &Metadata) -> MetadataValidationResult<()> {
        let mut issues = Vec::new();
        for (key, field) in &self.fields {
            if field.is_required() && meta.get_raw(key).is_none_or(Value::is_unset) {
                issues.push(MetadataError::MissingRequiredField {
                    key: key.clone(),
                    expected: field.data_type(),
                });
            }
        }

        for (key, value) in meta.iter() {
            if self
                .field(key)
                .is_some_and(|field| field.is_required() && value.is_unset())
            {
                continue;
            }
            if let Err(error) = self.validate_entry(key, value) {
                issues.push(error);
            }
        }
        if let Some(error) = MetadataValidationError::from_issues(issues) {
            Err(error)
        } else {
            Ok(())
        }
    }

    /// Validates one metadata entry against this schema.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to validate.
    /// * `value` - Stored value to validate.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the entry is accepted.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingRequiredField`] when a required field
    /// stores an unset value, before checking its declared type. Returns
    /// [`MetadataError::UnknownField`] for a rejected undeclared key, or
    /// [`MetadataError::TypeMismatch`] for a declared type mismatch.
    pub(crate) fn validate_entry(&self, key: &str, value: &Value) -> MetadataResult<()> {
        match self.field(key) {
            Some(field) if field.is_required() && value.is_unset() => Err(MetadataError::MissingRequiredField {
                key: key.to_string(),
                expected: field.data_type(),
            }),
            Some(field) if field.data_type() != value.data_type() => {
                Err(MetadataError::type_mismatch(key, field.data_type(), value.data_type()))
            }
            Some(_) => Ok(()),
            None if matches!(self.unknown_metadata_field_policy, UnknownMetadataFieldPolicy::Reject) => {
                Err(MetadataError::UnknownField { key: key.to_string() })
            }
            None => Ok(()),
        }
    }

    /// Validates that this schema fits the strict V1 wire contract.
    ///
    /// This preflight checks the same field-count and key-byte limits enforced
    /// by [`Serialize::serialize`], allowing callers to reject invalid schemas
    /// before crossing a persistence or network boundary.
    ///
    /// # Returns
    ///
    /// `Ok(())` when every field can satisfy the schema map limits.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::WireLimitExceeded`] when the field count or a
    /// field key exceeds the strict V1 limit.
    #[inline]
    pub fn validate_wire_contract(&self) -> MetadataResult<()> {
        if self.fields.len() > STRICT_STRING_MAP_MAX_ENTRIES {
            return Err(MetadataError::WireLimitExceeded {
                kind: crate::MetadataWireLimitKind::Entries,
                value: self.fields.len(),
                maximum: STRICT_STRING_MAP_MAX_ENTRIES,
            });
        }
        if let Some(key) = self
            .fields
            .keys()
            .find(|key| key.len() > STRICT_STRING_MAP_MAX_KEY_BYTES)
        {
            return Err(MetadataError::WireLimitExceeded {
                kind: crate::MetadataWireLimitKind::KeyBytes,
                value: key.len(),
                maximum: STRICT_STRING_MAP_MAX_KEY_BYTES,
            });
        }
        Ok(())
    }
}

impl Serialize for MetadataSchema {
    /// Serializes this schema as its strict v1 envelope.
    ///
    /// # Type Parameters
    ///
    /// * `S` - Serializer receiving the schema envelope.
    ///
    /// # Parameters
    ///
    /// * `serializer` - Destination serializer for the schema.
    ///
    /// # Returns
    ///
    /// The serializer's success value after encoding the strict v1 envelope.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error when the schema exceeds wire limits or
    /// serialization fails.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate_wire_contract().map_err(<S::Error as SerError>::custom)?;
        MetadataSchemaWireV1 {
            version: METADATA_SCHEMA_WIRE_VERSION_V1,
            fields: &self.fields,
            unknown_metadata_field_policy: self.unknown_metadata_field_policy,
            unknown_filter_field_policy: self.unknown_filter_field_policy,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MetadataSchema {
    /// Deserializes only the strict v1 schema envelope.
    ///
    /// # Type Parameters
    ///
    /// * `D` - Deserializer providing the schema envelope.
    ///
    /// # Parameters
    ///
    /// * `deserializer` - Source of the serialized schema.
    ///
    /// # Returns
    ///
    /// The schema decoded from the strict v1 envelope.
    ///
    /// # Errors
    ///
    /// Returns the deserializer's error when the envelope is malformed or its
    /// version is unsupported.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire: MetadataSchemaWireV1<StrictStringMap<MetadataField>> =
            MetadataSchemaWireV1::deserialize(deserializer)?;
        if wire.version != METADATA_SCHEMA_WIRE_VERSION_V1 {
            return Err(de::Error::custom("unsupported MetadataSchema wire format version"));
        }
        Ok(Self::new(
            wire.fields.into_inner(),
            wire.unknown_metadata_field_policy,
            wire.unknown_filter_field_policy,
        ))
    }
}

impl Default for MetadataSchema {
    /// Creates an empty schema that rejects undeclared metadata and filter
    /// fields.
    #[inline]
    fn default() -> Self {
        Self {
            fields: BTreeMap::new(),
            unknown_metadata_field_policy: UnknownMetadataFieldPolicy::Reject,
            unknown_filter_field_policy: UnknownFilterFieldPolicy::Reject,
        }
    }
}
