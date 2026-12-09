// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Provides the [`Metadata`] type — a structured, key-sorted, typed key-value
//! store.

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
use qubit_datatype::ConversionLimits;
use qubit_datatype::ConversionPolicy;
use qubit_datatype::DataConversionTarget;
use qubit_datatype::DataType;
#[cfg(feature = "json")]
use qubit_json::encode::JsonEncoder;
use qubit_redact::Redact;
use qubit_redact::RedactionWriter;
use qubit_redact::Redactor;
use qubit_value::IntoValueDefault;
use qubit_value::StrictValueRead;
use qubit_value::Value;
use qubit_value::ValueError;
#[cfg(feature = "json")]
use qubit_value::ValueWireEncodePreflight;
use qubit_value::ValueWirePayloadV1;
use qubit_value::ValueWirePayloadV1Seed;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de;
use serde::de::DeserializeSeed;
#[cfg(feature = "json")]
use serde::de::Error as DeError;
use serde::ser::Error as SerError;
use stacker::maybe_grow;

use crate::MetadataError;
use crate::MetadataResult;
#[cfg(feature = "schema")]
use crate::MetadataSchema;
use crate::constants::STRICT_STRING_MAP_MAX_ENTRIES;
use crate::constants::STRICT_STRING_MAP_MAX_KEY_BYTES;
use crate::internal::MetadataValues;
#[cfg(feature = "json")]
use crate::metadata_limits::MetadataLimits;
use crate::wire::METADATA_WIRE_VERSION_V1;
use crate::wire::MetadataWireV1;
use crate::wire::MetadataWireV1Seed;
use crate::wire::MetadataWireValuesRef;
#[cfg(feature = "json")]
use crate::wire::MetadataWireVersionSeed;
use crate::wire::StrictStringMap;
use crate::wire::StrictStringMapValueSeed;
#[cfg(feature = "json")]
use crate::wire::admit_metadata_wire_json;
#[cfg(feature = "json")]
use crate::wire::admitted_tree_decode_error;
#[cfg(feature = "json")]
use crate::wire::decode_from_unique_tree;

/// A structured, key-sorted, typed key-value store for metadata fields.
///
/// `Metadata` stores values as [`qubit_value::Value`], preserving concrete Rust
/// scalar types such as `i64`, `u32`, `f64`, `String`, and `bool`.  This avoids
/// the ambiguity of a single JSON number type while still allowing callers to
/// store explicit `Value::Json` values when they really need JSON payloads.
/// [`Value::Unset`] retains a declared type but represents no concrete metadata
/// value: typed reads report [`MetadataError::ValueAccess`]. When the optional
/// `schema` or `filter` features are enabled, their validation and matching
/// APIs treat it as a missing concrete value.
///
/// Use [`Metadata::with`] for fluent construction and [`Metadata::set`] when
/// mutating an existing object. The typed [`Metadata::get`] and
/// [`Metadata::get_ref`] accessors read strictly; [`Metadata::convert`]
/// explicitly converts stored values. Use [`Metadata::get_raw`] when
/// the stored runtime [`qubit_value::Value`] must be inspected without
/// conversion.
///
/// # Examples
///
/// ```
/// use qubit_metadata::Metadata;
///
/// # fn main() -> qubit_metadata::MetadataResult<()> {
/// let metadata = Metadata::new().with("tenant", "acme");
/// assert_eq!(metadata.get_ref::<str>("tenant")?, "acme");
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq, Default)]
pub struct Metadata(
    /// Stored values indexed by metadata key.
    BTreeMap<String, Value>,
);

impl Drop for Metadata {
    /// Drops stored values on a grown stack because embedded JSON values use
    /// recursive destruction in the underlying value representation.
    fn drop(&mut self) {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            drop(std::mem::take(&mut self.0));
        });
    }
}

impl Metadata {
    /// Creates an empty metadata object.
    ///
    /// # Returns
    ///
    /// An empty metadata object.
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Checks the metadata wire contract and all values against JSON limits.
    ///
    /// # Parameters
    ///
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the wire contract and every value pass preflight.
    ///
    /// # Errors
    ///
    /// Returns the wire-contract error before checking JSON value budgets.
    /// Values are checked in key order with one shared preflight, so value
    /// budgets accumulate across all metadata values.
    #[cfg(feature = "json")]
    fn preflight_json_encoding(&self, limits: JsonEncodeLimits) -> Result<(), crate::MetadataWireEncodeError> {
        self.validate_wire_contract()
            .map_err(crate::MetadataWireEncodeError::Domain)?;
        let mut preflight = ValueWireEncodePreflight::new_value_limits(*limits.value_limits());
        for value in self.0.values() {
            preflight
                .check_value(value)
                .map_err(crate::MetadataWireEncodeError::from)?;
        }
        Ok(())
    }

    /// Decodes a strict metadata JSON envelope using the metadata profile.
    ///
    /// The complete unique-key JSON source tree is first materialized under
    /// the shared JSON decode budgets. The metadata wire seed then enforces
    /// metadata entry and key limits while constructing the domain value.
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
    /// The decoded metadata object.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireDecodeError::Budget`] or
    /// [`crate::MetadataWireDecodeError::Quantity`] when shared JSON traversal
    /// exceeds a configured limit, [`crate::MetadataWireDecodeError::Syntax`]
    /// for empty input or lexical JSON errors, and
    /// [`crate::MetadataWireDecodeError::Decode`] for shared decoder failures
    /// such as invalid UTF-8, unexpected top-level types, or deserialization
    /// failures. Domain limits return
    /// [`crate::MetadataWireDecodeError::Domain`]; invalid metadata
    /// limit configuration returns
    /// [`crate::MetadataWireDecodeError::InvalidLimits`]; unsupported
    /// versions return
    /// [`crate::MetadataWireDecodeError::UnsupportedVersion`]. A metadata
    /// value conversion failure after wire materialization returns
    /// [`crate::MetadataWireDecodeError::InvalidJson`]; such a failure may no
    /// longer have source coordinates.
    #[cfg(feature = "json")]
    #[inline]
    pub fn decode_json_slice(input: &[u8]) -> Result<Self, crate::MetadataWireDecodeError> {
        Self::decode_json_slice_with_limits(input, MetadataLimits::default())
    }

    /// Decodes a strict metadata JSON envelope after applying `limits`.
    ///
    /// The complete unique-key JSON source tree is first materialized under
    /// the shared JSON decode budgets. The metadata wire seed then enforces
    /// metadata entry and key limits while constructing the domain value.
    /// A shared budget failure therefore takes precedence when both stages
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
    /// The decoded metadata object.
    ///
    /// # Errors
    ///
    /// Returns `Budget` or `Quantity` when shared JSON traversal exceeds a
    /// configured limit, `Domain` for entry/key limits, `UnsupportedVersion`
    /// for a version mismatch, and `InvalidLimits` for invalid metadata limits.
    /// Empty input and lexical JSON errors return `Syntax`; shared decoder
    /// failures such as invalid UTF-8, unexpected top-level types, or
    /// deserialization failures return `Decode`. A metadata value conversion
    /// failure after wire materialization returns `InvalidJson` and may no
    /// longer have source coordinates.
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
        if version != METADATA_WIRE_VERSION_V1 {
            return Err(crate::MetadataWireDecodeError::UnsupportedVersion {
                expected: METADATA_WIRE_VERSION_V1,
                actual: version,
            });
        }
        let error_slot = Rc::new(RefCell::new(None));
        let wire = decode_from_unique_tree(document.as_value(), || {
            MetadataWireV1Seed::new(
                StrictStringMapValueSeed::new(
                    limits.max_metadata_entries(),
                    limits.max_key_bytes(),
                    ValueWirePayloadV1Seed::new(),
                )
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
        let values = maybe_grow(512 * 1024, 4 * 1024 * 1024, || Self::from_wire(wire))
            .map_err(|error| {
                crate::MetadataWireDecodeError::InvalidJson(
                    <serde_json::Error as DeError>::custom(error),
                )
            })?;
        let metadata = Self(values);
        Ok(metadata)
    }

    /// Encodes this metadata object with the default JSON budget profile.
    ///
    /// # Returns
    ///
    /// Compact JSON bytes accepted by the strict metadata wire format.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when the JSON value or
    /// metadata wire contract rejects the value, output exceeds a configured
    /// budget, or serialization fails. This method writes to its owned `Vec`
    /// and does not return a destination-writer I/O error. Wire-contract
    /// failures preserve their [`MetadataError::WireLimitExceeded`] source in
    /// the `Domain` variant.
    #[cfg(feature = "json")]
    pub fn to_json_vec(&self) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.to_json_vec_with_limits(crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this metadata object with caller-provided JSON budgets.
    ///
    /// # Parameters
    ///
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Returns
    ///
    /// Compact JSON bytes accepted by the strict metadata wire format.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when the metadata wire
    /// contract rejects the value, the JSON value or output exceeds a
    /// configured budget, or serialization fails. Wire-contract failures
    /// preserve their [`MetadataError::WireLimitExceeded`] source in the
    /// `Domain` variant. The outer metadata wire contract is checked before
    /// value budgets.
    #[cfg(feature = "json")]
    pub fn to_json_vec_with_limits(&self, limits: JsonEncodeLimits) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.preflight_json_encoding(limits)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session).to_vec(self).map_err(Into::into)
    }

    /// Validates that this metadata object can be encoded within
    /// caller-provided JSON budgets.
    ///
    /// This performs the same wire-contract and value-preflight checks as
    /// [`Self::to_json_vec_with_limits`], then applies the `OutputBytes` budget
    /// incrementally to bytes emitted by the serializer. Only successful
    /// completion accounts for the complete encoded length. This method does
    /// not retain the encoded JSON bytes. Use it when validating metadata
    /// before another operation encodes it.
    ///
    /// # Parameters
    ///
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Returns
    ///
    /// `Ok(())` when the metadata can be encoded within the supplied budgets.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] with the same structured
    /// error categories and preflight order as
    /// [`Self::to_json_vec_with_limits`]. The metadata V1 wire contract and
    /// JSON value budgets are checked before output accounting. Incremental
    /// output accounting can report different `BudgetError::Insufficient`
    /// `remaining` and `requested` values than buffered encoding, which checks
    /// the complete output length in one budget request. On incremental
    /// failure, those values do not represent the length of a complete JSON
    /// document. Buffered encoding checks the prospective appended length
    /// before each append and accounts for the complete length only after
    /// encoding succeeds. Failure fields report the measured state at the
    /// failing check. Output byte limits apply to compact encoded JSON.
    #[cfg(feature = "json")]
    #[inline]
    pub fn validate_json_with_limits(&self, limits: JsonEncodeLimits) -> Result<(), crate::MetadataWireEncodeError> {
        self.preflight_json_encoding(limits)?;
        JsonEncoder::new(JsonEncodeSession::from_limits(limits))
            .write_incremental(&mut std::io::sink(), self)
            .map_err(Into::into)
    }

    /// Encodes this metadata object to a writer with the default JSON budget
    /// profile ([`crate::default_json_encode_limits`]).
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination receiving the complete compact JSON document.
    ///
    /// The complete compact JSON document is buffered and validated before
    /// the first write to `writer`. A budget or serialization failure leaves
    /// the destination untouched by this operation. A destination I/O error
    /// may leave a written prefix; this method does not provide atomic writes
    /// or rollback. Applications own persistence and retry semantics. Pass
    /// `&mut writer` to retain access to the writer after this call. This
    /// method does not call `flush`; if buffered output must be flushed, call
    /// `flush` yourself and handle its separate I/O error.
    ///
    /// Output budgets use the default encoding profile. Decode limits do not
    /// affect them; use [`Self::to_json_writer_with_limits`] to provide
    /// explicit output budgets.
    ///
    /// # Returns
    ///
    /// `Ok(())` after the buffered document is written successfully.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when the metadata wire
    /// contract rejects the value, encoding exceeds a budget, serialization
    /// fails, or `writer` rejects the output. Wire-contract failures
    /// preserve their [`MetadataError::WireLimitExceeded`] source in the
    /// `Domain` variant. The outer metadata wire contract is checked before
    /// value budgets.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer that receives the encoded document.
    #[cfg(feature = "json")]
    pub fn to_json_writer<W>(&self, writer: W) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.to_json_writer_with_limits(writer, crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this metadata object to a writer with caller-provided budgets.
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
    /// only from the explicitly supplied `limits`; decode limits do not
    /// affect them.
    ///
    /// # Returns
    ///
    /// `Ok(())` after the buffered document is written successfully.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when the metadata wire
    /// contract rejects the value, encoding exceeds a budget, serialization
    /// fails, or `writer` rejects the output. Wire-contract failures
    /// preserve their [`MetadataError::WireLimitExceeded`] source in the
    /// `Domain` variant.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer that receives the encoded document.
    #[cfg(feature = "json")]
    pub fn to_json_writer_with_limits<W>(
        &self,
        mut writer: W,
        limits: JsonEncodeLimits,
    ) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.preflight_json_encoding(limits)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session)
            .write_buffered(&mut writer, self)
            .map_err(Into::into)
    }

    /// Returns `true` if there are no entries.
    ///
    /// # Returns
    ///
    /// `true` when this object contains no entries.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns the number of key-value pairs.
    ///
    /// # Returns
    ///
    /// The number of stored entries.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if the given key exists, including when it stores
    /// [`Value::Unset`].
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to inspect.
    ///
    /// # Returns
    ///
    /// `true` when an entry exists for `key`.
    #[inline]
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Strictly reads `key` as `T` without coercing the stored runtime type.
    /// Use [`Self::convert`] when the stored value must be explicitly
    /// converted.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The requested type, which must support strict value reads.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to read.
    ///
    /// # Returns
    ///
    /// The owned value read as `T`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingKey`] when `key` is absent, or
    /// [`MetadataError::ValueAccess`] when the stored value is unset or its
    /// runtime type does not match `T`. The value access error preserves the
    /// underlying type and unset details.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_metadata::Metadata;
    /// use qubit_metadata::MetadataError;
    ///
    /// let metadata = Metadata::new().with("port", "8080");
    /// assert!(matches!(metadata.get::<u16>("port"),
    ///     Err(MetadataError::ValueAccess { .. })));
    /// assert_eq!(metadata.convert::<u16>("port").unwrap(), 8080);
    /// assert_eq!(metadata.get_ref::<str>("port").unwrap(), "8080");
    /// ```
    pub fn get<T: StrictValueRead>(&self, key: &str) -> MetadataResult<T> {
        T::read_scalar(self.entry(key)?).map_err(|source| Self::map_access_error(key, source))
    }

    /// Borrows the concrete payload under `key` without copying it.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The borrowed payload type. Its reference conversion must accept
    ///   a borrow of the stored value.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to read.
    ///
    /// # Returns
    ///
    /// A reference to the payload. Its lifetime is tied to the borrow of
    /// `self`, not to `key`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingKey`] when `key` is absent, or
    /// [`MetadataError::ValueAccess`] when the stored value is unset or cannot
    /// be borrowed as `T`.
    pub fn get_ref<'a, T: ?Sized>(&'a self, key: &str) -> MetadataResult<&'a T>
    where
        &'a T: TryFrom<&'a Value, Error = ValueError>,
    {
        self.entry(key)?
            .get_ref::<T>()
            .map_err(|source| Self::map_access_error(key, source))
    }

    /// Strictly reads `key`, returning `None` only for an absent key or unset
    /// storage declared as `T`.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The requested type, which must support strict value reads.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to read.
    ///
    /// # Returns
    ///
    /// `Some(value)` when a concrete value is read as `T`; `None` when the key
    /// is absent or stores an unset value declared as `T`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::ValueAccess`] when the stored concrete value
    /// has a different runtime type, or when unset storage is declared as a
    /// different type than `T`.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_datatype::DataType;
    /// use qubit_metadata::Metadata;
    /// use qubit_value::Value;
    ///
    /// let metadata = Metadata::new().with("count", Value::Unset(DataType::Int64));
    /// assert_eq!(metadata.get_optional::<i64>("absent").unwrap(), None);
    /// assert_eq!(metadata.get_optional::<i64>("count").unwrap(), None);
    /// assert!(metadata.get_optional::<i32>("count").is_err());
    /// ```
    pub fn get_optional<T: StrictValueRead>(&self, key: &str) -> MetadataResult<Option<T>> {
        match self.get(key) {
            Ok(value) => Ok(Some(value)),
            Err(error) if Self::is_defaultable(&error, false) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Strictly reads `key`, adapting `default` only for an absent key or
    /// unset storage declared as `T`.
    ///
    /// The default adapter is invoked only when this read permits fallback.
    /// Rust still evaluates the argument expression before calling this method.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The requested type, which must support strict value reads.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to read.
    /// * `default` - A value or adapter that can provide a default `T`.
    ///
    /// # Returns
    ///
    /// The stored value read as `T`, or the adapted default when the key is
    /// absent or contains matching unset storage.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::ValueAccess`] for a type mismatch, including
    /// unset storage declared as a different type. Such errors are propagated
    /// without using the default.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_datatype::DataType;
    /// use qubit_metadata::Metadata;
    /// use qubit_value::Value;
    ///
    /// let metadata = Metadata::new()
    ///     .with("count", Value::Unset(DataType::Int64))
    ///     .with("text", "invalid");
    /// assert_eq!(metadata.get_or::<i64>("count", 7_i64).unwrap(), 7);
    /// assert_eq!(metadata.get_or::<i64>("absent", 7_i64).unwrap(), 7);
    /// assert!(metadata.get_or::<i64>("text", 7_i64).is_err());
    /// ```
    pub fn get_or<T: StrictValueRead>(&self, key: &str, default: impl IntoValueDefault<T>) -> MetadataResult<T> {
        self.get_optional(key)
            .map(|value| value.unwrap_or_else(|| default.into_value_default()))
    }

    /// Converts the stored value under `key` to `T` using the default
    /// conversion policy and limits. For strict reads, see [`Self::get`].
    ///
    /// # Type Parameters
    ///
    /// * `T` - The conversion target type.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to convert.
    ///
    /// # Returns
    ///
    /// The stored value converted to `T`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingKey`] when `key` is absent, or
    /// [`MetadataError::ValueAccess`] when conversion fails. The latter retains
    /// the underlying missing, invalid, unsupported, precision-loss, or
    /// resource-limit error and its source chain.
    pub fn convert<T: DataConversionTarget>(&self, key: &str) -> MetadataResult<T> {
        self.convert_with(key, ConversionPolicy::default_ref(), ConversionLimits::default_ref())
    }

    /// Converts the stored value under `key` to `T` with an explicit
    /// [`ConversionPolicy`] and [`ConversionLimits`]. Each call has an
    /// independent conversion budget and leaves the stored value unchanged.
    /// For default policy and limits, see [`Self::convert`].
    ///
    /// # Type Parameters
    ///
    /// * `T` - The conversion target type.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to convert.
    /// * `policy` - The policy controlling which conversions are allowed.
    /// * `limits` - The per-call resource limits and budget.
    ///
    /// # Returns
    ///
    /// The stored value converted to `T`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingKey`] when `key` is absent, or
    /// [`MetadataError::ValueAccess`] when conversion fails. The latter
    /// preserves the underlying conversion facts and any exceeded limits.
    pub fn convert_with<T: DataConversionTarget>(
        &self,
        key: &str,
        policy: &ConversionPolicy,
        limits: &ConversionLimits,
    ) -> MetadataResult<T> {
        self.entry(key)?
            .to_with(policy, limits)
            .map_err(|source| Self::map_access_error(key, source))
    }

    /// Converts the value under `key`, returning `None` for an absent key,
    /// unset storage, or a scalar classified as missing by `policy`.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The conversion target type.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to convert.
    /// * `policy` - The policy controlling conversion and missing-value
    ///   handling.
    /// * `limits` - The per-call resource limits and budget.
    ///
    /// # Returns
    ///
    /// `Some(value)` when conversion succeeds; `None` for an absent key, unset
    /// storage, or a policy-missing scalar.
    ///
    /// # Errors
    ///
    /// Propagates all other errors as [`MetadataError::ValueAccess`], retaining
    /// the key and the underlying conversion error. See [`Self::convert_with`]
    /// for explicit policy and budget behavior.
    pub fn convert_optional_with<T: DataConversionTarget>(
        &self,
        key: &str,
        policy: &ConversionPolicy,
        limits: &ConversionLimits,
    ) -> MetadataResult<Option<T>> {
        match self.convert_with(key, policy, limits) {
            Ok(value) => Ok(Some(value)),
            Err(error) if Self::is_defaultable(&error, true) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Converts the value under `key`, adapting `default` only when the result
    /// is a defaultable missing value. See [`Self::convert_optional_with`] for
    /// the conditions that produce `None`.
    ///
    /// The default adapter is invoked only when this conversion permits
    /// fallback. Rust still evaluates the argument expression before calling
    /// this method.
    ///
    /// # Type Parameters
    ///
    /// * `T` - The conversion target type.
    ///
    /// # Parameters
    ///
    /// * `key` - The metadata key to convert.
    /// * `default` - A value or adapter that can provide a default `T`.
    /// * `policy` - The policy controlling conversion and missing-value
    ///   handling.
    /// * `limits` - The per-call resource limits and budget.
    ///
    /// # Returns
    ///
    /// The converted value, or the adapted default when the conversion result
    /// is a defaultable missing value.
    ///
    /// # Errors
    ///
    /// Errors other than defaultable missing values propagate as
    /// [`MetadataError::ValueAccess`]. Invalid values, unsupported conversions,
    /// precision loss, and resource-limit errors never use the default.
    pub fn convert_or_with<T: DataConversionTarget>(
        &self,
        key: &str,
        default: impl IntoValueDefault<T>,
        policy: &ConversionPolicy,
        limits: &ConversionLimits,
    ) -> MetadataResult<T> {
        self.convert_optional_with(key, policy, limits)
            .map(|value| value.unwrap_or_else(|| default.into_value_default()))
    }

    /// Returns a reference to the stored [`Value`] for `key`, or `None` if
    /// absent.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to retrieve.
    ///
    /// # Returns
    ///
    /// The stored value, or `None` when `key` is absent.
    #[inline]
    pub fn get_raw(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Returns the concrete data type of the value stored under `key`.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to inspect.
    ///
    /// # Returns
    ///
    /// The stored value's data type, or `None` when `key` is absent.
    #[inline]
    pub fn data_type(&self, key: &str) -> Option<DataType> {
        self.0.get(key).map(Value::data_type)
    }

    /// Inserts a typed value and returns the previous value.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to store.
    ///
    /// # Returns
    ///
    /// The previous value when the key was already present, or `None`.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[inline]
    pub fn insert<T>(&mut self, key: &str, value: T) -> Option<Value>
    where
        T: Into<Value>,
    {
        self.0.insert(key.to_string(), value.into())
    }

    /// Sets a typed value and returns this metadata object for chaining.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to store.
    ///
    /// # Returns
    ///
    /// A mutable reference to this metadata object.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[inline]
    pub fn set<T>(&mut self, key: &str, value: T) -> &mut Self
    where
        T: Into<Value>,
    {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            let _ = self.insert(key, value);
        });
        self
    }

    /// Returns a new metadata object with `key` set to `value`.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to store.
    ///
    /// # Returns
    ///
    /// This metadata object after inserting the value.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[inline]
    #[must_use]
    pub fn with<T>(mut self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.set(key, value);
        self
    }

    /// Inserts a typed value after validating it against `schema` and returns
    /// the previous value.
    ///
    /// # Parameters
    ///
    /// * `schema` - Schema used to validate the entry.
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to validate and store.
    ///
    /// # Returns
    ///
    /// The previous value when the key was already present, or `None`.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::UnknownField`] when `key` is rejected by the
    /// schema, [`MetadataError::MissingRequiredField`] when a required field is
    /// assigned [`Value::Unset`], or [`MetadataError::TypeMismatch`] when the
    /// constructed value's concrete type does not match the schema field type.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[cfg(feature = "schema")]
    #[inline]
    pub fn insert_checked<T>(&mut self, schema: &MetadataSchema, key: &str, value: T) -> MetadataResult<Option<Value>>
    where
        T: Into<Value>,
    {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            let value = value.into();
            schema.validate_entry(key, &value)?;
            Ok(self.insert(key, value))
        })
    }

    /// Sets a typed value after schema validation and returns this metadata
    /// object for chaining.
    ///
    /// # Parameters
    ///
    /// * `schema` - Schema used to validate the entry.
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to validate and store.
    ///
    /// # Returns
    ///
    /// A mutable reference to this metadata object.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::UnknownField`] when `key` is rejected by the
    /// schema, [`MetadataError::MissingRequiredField`] when a required field is
    /// assigned [`Value::Unset`], or [`MetadataError::TypeMismatch`] when the
    /// constructed value's concrete type does not match the schema field type.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[cfg(feature = "schema")]
    #[inline]
    pub fn set_checked<T>(&mut self, schema: &MetadataSchema, key: &str, value: T) -> MetadataResult<&mut Self>
    where
        T: Into<Value>,
    {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            let _ = self.insert_checked(schema, key, value)?;
            Ok::<(), MetadataError>(())
        })?;
        Ok(self)
    }

    /// Returns a new metadata object with a typed value validated and inserted.
    ///
    /// # Parameters
    ///
    /// * `schema` - Schema used to validate the entry.
    /// * `key` - Metadata key to replace.
    /// * `value` - Typed value to validate and store.
    ///
    /// # Returns
    ///
    /// This metadata object after inserting the validated value.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::UnknownField`] when `key` is rejected by the
    /// schema, [`MetadataError::MissingRequiredField`] when a required field is
    /// assigned [`Value::Unset`], or [`MetadataError::TypeMismatch`] when the
    /// constructed value's concrete type does not match the schema field type.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Input type convertible into a stored [`Value`].
    #[cfg(feature = "schema")]
    #[inline]
    pub fn with_checked<T>(mut self, schema: &MetadataSchema, key: &str, value: T) -> MetadataResult<Self>
    where
        T: Into<Value>,
    {
        self.set_checked(schema, key, value)?;
        Ok(self)
    }

    /// Removes the entry for `key` and returns the stored [`Value`] if it
    /// existed.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to remove.
    ///
    /// # Returns
    ///
    /// The removed value, or `None` when `key` was absent.
    #[inline]
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.0.remove(key)
    }

    /// Removes all entries.
    #[inline]
    pub fn clear(&mut self) {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || self.0.clear());
    }

    /// Returns an iterator over `(&str, &Value)` pairs in key-sorted order.
    ///
    /// # Returns
    ///
    /// A borrowing iterator over entries in key order.
    #[inline]
    #[must_use = "the metadata iterator must be consumed to inspect entries"]
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    /// Returns an iterator over the keys in sorted order.
    ///
    /// # Returns
    ///
    /// A borrowing iterator over keys in sorted order.
    #[inline]
    #[must_use = "the metadata key iterator must be consumed to inspect keys"]
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Returns an iterator over the values in key-sorted order.
    ///
    /// # Returns
    ///
    /// A borrowing iterator over values in key order.
    #[inline]
    #[must_use = "the metadata value iterator must be consumed to inspect values"]
    pub fn values(&self) -> impl Iterator<Item = &Value> {
        self.0.values()
    }

    /// Merges all entries from `other` into `self`, overwriting existing keys.
    ///
    /// # Parameters
    ///
    /// * `other` - Metadata entries to consume and merge.
    pub fn merge(&mut self, mut other: Metadata) {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            self.0.append(&mut other.0);
        });
    }

    /// Returns a new `Metadata` that contains entries from `self` and `other`.
    ///
    /// Entries from `other` take precedence on key conflicts.
    ///
    /// # Parameters
    ///
    /// * `other` - Metadata entries to merge.
    ///
    /// # Returns
    ///
    /// A merged copy without modifying either input.
    #[must_use]
    pub fn merged(&self, other: &Metadata) -> Metadata {
        let mut result = self.clone();
        let mut right = other.0.clone();
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            result.0.append(&mut right);
        });
        result
    }

    /// Retains only the entries for which `predicate` returns `true`.
    ///
    /// # Parameters
    ///
    /// * `predicate` - Callback invoked for each key and value; returning
    ///   `false` removes that entry.
    ///
    /// # Type Parameters
    ///
    /// * `F` - Callback type used to decide which entries to retain.
    #[inline]
    pub fn retain<F>(&mut self, mut predicate: F)
    where
        F: FnMut(&str, &Value) -> bool,
    {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            self.0.retain(|key, value| predicate(key.as_str(), value));
        });
    }

    /// Converts this metadata object into its underlying map.
    ///
    /// # Returns
    ///
    /// The owned, key-sorted map of metadata values.
    #[inline]
    #[must_use]
    pub fn into_inner(mut self) -> BTreeMap<String, Value> {
        std::mem::take(&mut self.0)
    }

    /// Validates that this metadata object fits the strict V1 wire contract.
    ///
    /// This preflight checks the same entry-count and key-byte limits enforced
    /// by [`Serialize::serialize`], allowing callers to reject invalid metadata
    /// at the write boundary instead of discovering the error during encoding.
    ///
    /// # Returns
    ///
    /// `Ok(())` when every entry can satisfy the metadata map limits.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::WireLimitExceeded`] when the entry count or a
    /// key exceeds the strict V1 limit.
    #[inline]
    pub fn validate_wire_contract(&self) -> MetadataResult<()> {
        if self.0.len() > STRICT_STRING_MAP_MAX_ENTRIES {
            return Err(MetadataError::WireLimitExceeded {
                kind: crate::MetadataWireLimitKind::Entries,
                value: self.0.len(),
                maximum: STRICT_STRING_MAP_MAX_ENTRIES,
            });
        }
        if let Some(key) = self.0.keys().find(|key| key.len() > STRICT_STRING_MAP_MAX_KEY_BYTES) {
            return Err(MetadataError::WireLimitExceeded {
                kind: crate::MetadataWireLimitKind::KeyBytes,
                value: key.len(),
                maximum: STRICT_STRING_MAP_MAX_KEY_BYTES,
            });
        }
        Ok(())
    }

    /// Looks up storage, leaving unset and type classification to the value
    /// layer.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key to look up.
    ///
    /// # Returns
    ///
    /// The stored value for the key.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::MissingKey`] when the key is absent.
    fn entry(&self, key: &str) -> MetadataResult<&Value> {
        self.get_raw(key)
            .ok_or_else(|| MetadataError::MissingKey(key.to_owned()))
    }

    /// Wraps a value access error with its metadata key while retaining the
    /// original error as the source.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key associated with the access error.
    /// * `source` - Original value access error.
    ///
    /// # Returns
    ///
    /// A metadata value access error containing `key` and `source`.
    fn map_access_error(key: &str, source: ValueError) -> MetadataError {
        MetadataError::ValueAccess {
            key: key.to_owned(),
            source: Box::new(source),
        }
    }

    /// Determines whether a metadata error represents a defaultable missing
    /// value under the selected read policy.
    ///
    /// # Parameters
    ///
    /// * `error` - Metadata error to classify.
    /// * `conversion` - Whether conversion fallback rules apply.
    ///
    /// # Returns
    ///
    /// `true` when the error represents a missing value eligible for the
    /// selected fallback; otherwise, `false`.
    fn is_defaultable(error: &MetadataError, conversion: bool) -> bool {
        match error {
            MetadataError::MissingKey(_) => true,
            MetadataError::ValueAccess { source, .. } => source.missing().is_some_and(|missing| {
                if conversion {
                    missing.is_defaultable_for_conversion()
                } else {
                    missing.is_defaultable_for_strict_read()
                }
            }),
            _ => false,
        }
    }

    /// Converts a decoded wire envelope into scalar metadata values.
    ///
    /// # Parameters
    ///
    /// * `wire` - Decoded metadata envelope containing scalar value payloads.
    ///
    /// # Returns
    ///
    /// The metadata values indexed by key.
    ///
    /// # Errors
    ///
    /// Returns an error message when an envelope value is not a scalar V1
    /// payload.
    fn from_wire(
        wire: MetadataWireV1<StrictStringMap<ValueWirePayloadV1>>,
    ) -> Result<BTreeMap<String, Value>, &'static str> {
        wire.values
            .into_inner()
            .into_iter()
            .map(|(key, value)| {
                value
                    .into_container()
                    .into_scalar()
                    .map(|value| (key, value))
                    .map_err(|_| "metadata values must use scalar V1 payloads")
            })
            .collect()
    }
}

impl Redact for Metadata {
    /// Writes a policy-redacted metadata representation.
    ///
    /// Metadata is pure domain structure, so this traversal consumes nodes,
    /// collection items, and output bytes but no diagnostic input bytes. The
    /// metadata node and its map field are admitted before the stored map is
    /// accessed. The map writer then enters exactly one map node and admits
    /// each exact remaining entry before iterator advancement. Its admitted-
    /// item path classifies entries without charging duplicate keyed root and
    /// field nodes; pass-through values still enter their legitimate nested
    /// value scopes.
    ///
    /// # Parameters
    ///
    /// * `writer` - Redaction writer receiving the metadata representation.
    ///
    /// # Returns
    ///
    /// Returns `()` after writing through the redaction writer.
    fn write_redacted(&self, writer: &mut RedactionWriter<'_>) {
        writer.record("Metadata", |fields| {
            fields.nested("values", &MetadataValues(&self.0));
        });
    }
}

impl fmt::Debug for Metadata {
    /// Writes the strict-policy redacted representation.
    ///
    /// # Parameters
    ///
    /// * `formatter` - Formatter receiving the redacted representation.
    #[inline]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let output = Redactor::strict().redact_text(self);
        let text = output.text_or_marker("<redaction incomplete>");
        formatter.write_str(text.as_ref())
    }
}

impl fmt::Display for Metadata {
    /// Writes a bounded, strict-policy redacted representation as
    /// single-line diagnostic text.
    ///
    /// The strict policy redacts values according to the diagnostic policy, but
    /// this output is not a confidentiality boundary for arbitrary user-defined
    /// keys or error text.
    ///
    /// # Parameters
    ///
    /// * `formatter` - Formatter receiving the redacted representation.
    #[inline]
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let output = Redactor::strict().redact_text(self);
        let text = output.text_or_marker("<redaction incomplete>");
        formatter.write_str(text.as_ref())
    }
}

impl Serialize for Metadata {
    /// Serializes metadata as the strict v1 envelope.
    ///
    /// # Type Parameters
    ///
    /// * `S` - Serializer used to produce the wire envelope.
    ///
    /// # Parameters
    ///
    /// * `serializer` - Serializer receiving the metadata envelope.
    ///
    /// # Returns
    ///
    /// The serializer's result containing the encoded envelope.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error if wire validation or serialization
    /// fails.
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.validate_wire_contract().map_err(<S::Error as SerError>::custom)?;
        MetadataWireV1 {
            version: METADATA_WIRE_VERSION_V1,
            values: MetadataWireValuesRef(&self.0),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Metadata {
    /// Deserializes only the strict v1 envelope.
    ///
    /// # Type Parameters
    ///
    /// * `D` - Deserializer providing the wire envelope.
    ///
    /// # Parameters
    ///
    /// * `deserializer` - Source of the serialized metadata envelope.
    ///
    /// # Returns
    ///
    /// The decoded metadata object.
    ///
    /// # Errors
    ///
    /// Returns the deserializer's error if the envelope is malformed,
    /// unsupported, or contains invalid metadata values.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire: MetadataWireV1<StrictStringMap<ValueWirePayloadV1>> =
            MetadataWireV1Seed::new(StrictStringMapValueSeed::new(
                STRICT_STRING_MAP_MAX_ENTRIES,
                STRICT_STRING_MAP_MAX_KEY_BYTES,
                ValueWirePayloadV1Seed::new(),
            ))
            .deserialize(deserializer)?;
        if wire.version != METADATA_WIRE_VERSION_V1 {
            return Err(de::Error::custom("unsupported Metadata wire format version"));
        }
        let values = Self::from_wire(wire).map_err(de::Error::custom)?;
        Ok(Self(values))
    }
}

impl From<BTreeMap<String, Value>> for Metadata {
    /// Takes ownership of a sorted map without validating schema or wire
    /// limits. Wire encoding can still reject keys or entry counts outside
    /// the V1 contract.
    ///
    /// # Parameters
    ///
    /// * `map` - Sorted metadata map to take ownership of.
    ///
    /// # Returns
    ///
    /// Metadata containing the supplied entries.
    #[inline]
    fn from(map: BTreeMap<String, Value>) -> Self {
        Self(map)
    }
}

impl From<Metadata> for BTreeMap<String, Value> {
    /// Consumes metadata and returns its owned sorted map.
    ///
    /// # Parameters
    ///
    /// * `meta` - Metadata object to consume.
    ///
    /// # Returns
    ///
    /// The owned sorted map of metadata values.
    #[inline]
    fn from(mut meta: Metadata) -> Self {
        std::mem::take(&mut meta.0)
    }
}

impl FromIterator<(String, Value)> for Metadata {
    /// Collects entries into metadata using `BTreeMap` duplicate-key
    /// replacement. The resulting keys are sorted; collection does not
    /// validate schema or wire limits.
    ///
    /// # Type Parameters
    ///
    /// * `I` - Iterator type yielding owned metadata key-value pairs.
    ///
    /// # Parameters
    ///
    /// * `iter` - Source of metadata key-value pairs.
    ///
    /// # Returns
    ///
    /// Metadata containing the collected entries.
    #[inline]
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(iter: I) -> Self {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || Self(iter.into_iter().collect()))
    }
}

impl IntoIterator for Metadata {
    /// Owning B-tree iterator, yielding entries in key order.
    type IntoIter = std::collections::btree_map::IntoIter<String, Value>;
    /// Owned key-value pair moved from the consumed metadata.
    type Item = (String, Value);

    /// Consumes metadata and moves its sorted entries without cloning.
    ///
    /// # Parameters
    ///
    /// * `self` - Metadata object whose entries are moved into the iterator.
    ///
    /// # Returns
    ///
    /// An owning iterator over sorted metadata entries.
    #[inline]
    fn into_iter(mut self) -> Self::IntoIter {
        std::mem::take(&mut self.0).into_iter()
    }
}

impl<'a> IntoIterator for &'a Metadata {
    /// Borrowed B-tree iterator tied to the metadata borrow.
    type IntoIter = std::collections::btree_map::Iter<'a, String, Value>;
    /// References to an entry's key and value; neither is cloned.
    type Item = (&'a String, &'a Value);

    /// Borrows sorted entries for the lifetime of the metadata borrow without
    /// cloning. This yields `(&String, &Value)`, unlike [`Metadata::iter`]
    /// which yields `(&str, &Value)`.
    ///
    /// # Parameters
    ///
    /// * `self` - Borrowed metadata whose entries are exposed by the iterator.
    ///
    /// # Returns
    ///
    /// A borrowed iterator over sorted metadata entries.
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Extend<(String, Value)> for Metadata {
    /// Adds entries, replacing duplicate keys according to `BTreeMap` behavior.
    /// The resulting keys remain sorted; no input iteration order is promised.
    ///
    /// # Type Parameters
    ///
    /// * `I` - Iterator type yielding owned metadata key-value pairs.
    ///
    /// # Parameters
    ///
    /// * `iter` - Source of metadata key-value pairs to add.
    #[inline]
    fn extend<I: IntoIterator<Item = (String, Value)>>(&mut self, iter: I) {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || self.0.extend(iter));
    }
}
