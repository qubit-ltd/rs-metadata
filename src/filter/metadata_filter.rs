// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! [`MetadataFilter`].

use std::cell::RefCell;
use std::fmt;
#[cfg(feature = "json")]
use std::io::Write;
use std::rc::Rc;

#[cfg(feature = "json")]
use qubit_budget::json::JsonEncodeLimits;
#[cfg(feature = "json")]
use qubit_budget::json::JsonEncodeSession;
#[cfg(feature = "json")]
use qubit_json::encode::JsonEncoder;
use qubit_redact::Redact;
use qubit_redact::RedactionWriter;
use qubit_redact::Redactor;
use qubit_utils::Transient;
#[cfg(feature = "json")]
use qubit_value::ValueWireEncodePreflight;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de;
use serde::de::DeserializeSeed;
use serde::ser::Error as SerError;
use stacker::maybe_grow;

use super::metadata_filter_builder::MetadataFilterBuilder;
#[cfg(feature = "json")]
use super::wire::METADATA_FILTER_WIRE_VERSION_V1;
use super::wire::MetadataFilterWireV1Ref;
use super::wire::MetadataFilterWireV1Seed;
#[cfg(feature = "schema")]
use crate::Condition;
use crate::FilterExpression;
#[cfg(feature = "json")]
use crate::FilterExpressionView;
use crate::FilterLimits;
use crate::FilterMatchOptions;
use crate::Metadata;
#[cfg(feature = "schema")]
use crate::MetadataResult;
#[cfg(feature = "json")]
use crate::metadata_limits::MetadataLimits;
#[cfg(feature = "json")]
use crate::wire::MetadataWireVersionSeed;
#[cfg(feature = "json")]
use crate::wire::admit_metadata_wire_json;
#[cfg(feature = "json")]
use crate::wire::admitted_tree_decode_error;
#[cfg(feature = "json")]
use crate::wire::decode_from_unique_tree;

/// An expression, its matching policy, and its resource limits.
///
/// Boolean composition belongs to [`FilterExpression`]. This type only binds
/// an already-built expression to the options and limits used to evaluate it.
///
/// # Examples
///
/// ```
/// use qubit_metadata::FilterExpression;
/// use qubit_metadata::Metadata;
/// use qubit_metadata::MetadataFilter;
///
/// # fn main() -> qubit_metadata::MetadataResult<()> {
/// let metadata = Metadata::new().with("tenant", "acme");
/// let expression = FilterExpression::builder()
///     .eq("tenant", "acme")
///     .build()?;
/// let filter = MetadataFilter::builder().expression(expression).build()?;
/// assert!(filter.matches(&metadata));
/// # Ok(())
/// # }
/// ```
#[derive(Clone, PartialEq)]
#[must_use]
pub struct MetadataFilter {
    /// Root Boolean expression.
    expression: FilterExpression,
    /// Evaluation options.
    options: FilterMatchOptions,
    /// Bounds that the expression satisfies.
    limits: Transient<FilterLimits>,
}

impl Drop for MetadataFilter {
    /// Drops filter operands on a grown stack because embedded JSON values use
    /// recursive destruction in the underlying value representation.
    fn drop(&mut self) {
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || {
            drop(std::mem::replace(&mut self.expression, FilterExpression::match_none()));
        });
    }
}

impl fmt::Debug for MetadataFilter {
    /// Writes the strict-policy diagnostic representation.
    ///
    /// # Parameters
    ///
    /// * `formatter` - Formatter that receives the output.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let output = Redactor::strict().redact_text(self);
        let text = output.text_or_marker("<redaction incomplete>");
        formatter.write_str(text.as_ref())
    }
}

impl Redact for MetadataFilter {
    /// Writes the filter through one cumulative diagnostic budget.
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination that receives the encoded or redacted output.
    fn write_redacted(&self, writer: &mut RedactionWriter<'_>) {
        writer.record("MetadataFilter", |fields| {
            fields.nested("expression", &self.expression);
            fields.unmarked("options", || self.options);
            fields.unmarked("limits", || self.limits());
        });
    }
}

impl MetadataFilter {
    /// Creates a filter that matches every metadata object.
    ///
    /// # Returns
    ///
    /// A constant-true filter using default match options and library hard
    /// limits.
    #[inline]
    pub fn all() -> Self {
        Self::new(
            FilterExpression::match_all(),
            FilterMatchOptions::default(),
            FilterLimits::MAX,
        )
    }

    /// Creates a filter that matches no metadata object.
    ///
    /// # Returns
    ///
    /// A constant-false filter using default match options and library hard
    /// limits.
    #[inline]
    pub fn none() -> Self {
        Self::new(
            FilterExpression::match_none(),
            FilterMatchOptions::default(),
            FilterLimits::MAX,
        )
    }

    /// Creates a builder for a metadata filter.
    #[inline]
    #[must_use]
    pub const fn builder() -> MetadataFilterBuilder {
        MetadataFilterBuilder::new()
    }

    /// Creates a filter from already validated parts.
    ///
    /// # Parameters
    ///
    /// * `expression` - Filter expression stored by the filter.
    /// * `options` - Options used when matching.
    /// * `limits` - Resource limits applied by this operation.
    ///
    /// # Returns
    ///
    /// A filter containing the supplied validated parts.
    #[inline]
    pub(crate) const fn new(expression: FilterExpression, options: FilterMatchOptions, limits: FilterLimits) -> Self {
        Self {
            expression,
            options,
            limits: Transient::new(limits),
        }
    }

    /// Deserializes a filter and validates a receiver-controlled AST bound.
    ///
    /// The receiver bound is charged while the AST is being decoded. Callers
    /// must separately bound raw input bytes and any deserializer-specific
    /// resources before accepting untrusted data.
    ///
    /// # Type Parameters
    ///
    /// * `D` - Deserializer that provides the encoded representation.
    ///
    /// # Parameters
    ///
    /// * `deserializer` - Source of the versioned filter representation.
    /// * `receiver_limits` - Local upper bounds applied to the decoded AST.
    ///
    /// # Returns
    ///
    /// The decoded filter using the supplied receiver limits.
    ///
    /// # Errors
    ///
    /// Returns a deserialization error for malformed V1 data or an unsupported
    /// version. The underlying deserializer's error type receives the
    /// structured filter-limit or policy failure through `D::Error::custom`;
    /// this generic API cannot return `MetadataWireDecodeError` directly.
    pub fn deserialize_with_filter_limits<'de, D>(
        deserializer: D,
        receiver_limits: FilterLimits,
    ) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let error_slot = Rc::new(RefCell::new(None));
        let wire = MetadataFilterWireV1Seed::new(receiver_limits, Rc::clone(&error_slot))
            .deserialize(deserializer)
            .map_err(|error| {
                error_slot
                    .borrow_mut()
                    .take()
                    .map_or_else(|| de::Error::custom(error), de::Error::custom)
            })?;
        wire.into_filter(receiver_limits).map_err(de::Error::custom)
    }

    /// Decodes a strict metadata-filter JSON envelope using the default wire
    /// byte and receiver AST limits.
    ///
    /// # Parameters
    ///
    /// * `input` - Complete untrusted JSON input.
    ///
    /// # Returns
    ///
    /// The decoded filter.
    ///
    /// # Errors
    ///
    /// Returns `Budget` or `Quantity` when shared JSON traversal exceeds a
    /// configured budget, `Filter` when the receiver AST or filter contract
    /// exceeds its limit, `UnsupportedVersion` for a version mismatch,
    /// `InvalidLimits` for invalid metadata limits, and `Syntax` for empty
    /// input or lexical JSON errors. Shared decoder failures such as invalid
    /// UTF-8, unexpected top-level types, or deserialization failures return
    /// `Decode`. A missing `value` in an `eq` node is a shape-deserialization
    /// failure and returns `Decode`; a captured AST-limit failure and a later
    /// `wire.into_filter` conversion failure return `Filter`.
    ///
    /// The complete unique-key source tree is materialized under shared JSON
    /// budgets before the filter seed checks receiver AST and membership
    /// limits. Tightening `FilterLimits` does not stop that materialization, so
    /// configure both generic JSON budgets and domain limits. A legal unknown
    /// version is classified after shared syntax, duplicate-key, and budget
    /// validation but before the V1 body is interpreted. If initial tree
    /// materialization fails, the decoder rechecks the input in an independent
    /// session with the same limits; a syntax or budget error from that
    /// recheck takes precedence, otherwise the original materialization error
    /// is retained when rechecking succeeds. Any failed recheck returns its
    /// own error. This admission recheck runs only for materialization errors.
    #[cfg(feature = "json")]
    #[inline]
    pub fn decode_json_slice(input: &[u8]) -> Result<Self, crate::MetadataWireDecodeError> {
        Self::decode_json_slice_with_limits(input, MetadataLimits::default(), FilterLimits::MAX)
    }

    /// Decodes a strict metadata-filter JSON envelope after validating the
    /// shared metadata limits. The complete unique-key source tree is
    /// materialized under shared JSON decode budgets before the domain seed
    /// checks receiver AST and membership limits. Tightening
    /// `receiver_filter_limits` does not stop that materialization, so
    /// configure both generic JSON budgets and domain limits. A legal unknown
    /// version is classified after shared syntax, duplicate-key, and budget
    /// validation but before the V1 body is interpreted. If initial tree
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
    /// * `receiver_filter_limits` - Local AST limits charged while decoding the
    ///   expression tree.
    ///
    /// # Returns
    ///
    /// The decoded filter constrained by receiver-controlled limits.
    ///
    /// # Errors
    ///
    /// Returns `Budget` or `Quantity` when generic JSON traversal exceeds a
    /// configured budget, `Filter` when domain traversal detects an AST limit
    /// or the decoded filter violates its contract, `UnsupportedVersion` for a
    /// version mismatch, and `InvalidLimits` for invalid metadata limits.
    /// Empty input and lexical JSON errors return `Syntax`; shared decoder
    /// failures such as invalid UTF-8, unexpected top-level types, or other
    /// deserialization failures return `Decode`. In particular, a missing
    /// `value` in an `eq` node is a shape-deserialization failure. A captured
    /// AST-limit failure and a later `wire.into_filter` conversion failure
    /// return `Filter`; these receiver-side failures do not retain source
    /// coordinates.
    /// Individual JSON strings and embedded value payloads remain bounded by
    /// the outer input-byte limit.
    #[cfg(feature = "json")]
    pub fn decode_json_slice_with_limits(
        input: &[u8],
        limits: MetadataLimits,
        receiver_filter_limits: FilterLimits,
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
        if version != METADATA_FILTER_WIRE_VERSION_V1 {
            return Err(crate::MetadataWireDecodeError::UnsupportedVersion {
                expected: METADATA_FILTER_WIRE_VERSION_V1,
                actual: version,
            });
        }
        let error_slot = Rc::new(RefCell::new(None));
        let wire = decode_from_unique_tree(document.as_value(), || {
            MetadataFilterWireV1Seed::new(receiver_filter_limits, Rc::clone(&error_slot))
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
                crate::MetadataWireDecodeError::Filter,
            )
        })?;
        maybe_grow(512 * 1024, 4 * 1024 * 1024, || wire.into_filter(receiver_filter_limits))
            .map_err(crate::MetadataWireDecodeError::Filter)
    }

    /// Encodes this filter with the default JSON budget profile.
    ///
    /// Uses [`crate::default_json_encode_limits`]. Decode limits do not
    /// affect output budgets. Successful filter construction does not
    /// guarantee that the encoded document fits these JSON budgets.
    ///
    /// # Returns
    ///
    /// Compact JSON bytes representing this filter in the V1 wire format.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when operand preflight,
    /// JSON budget checks, or serialization fails.
    #[cfg(feature = "json")]
    pub fn to_json_vec(&self) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.to_json_vec_with_limits(crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this filter with caller-provided JSON budgets.
    ///
    /// The supplied limits apply to this encoding operation independently
    /// of the AST limits enforced during filter construction. A successfully
    /// constructed filter can still exceed these JSON budgets.
    ///
    /// # Parameters
    ///
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Returns
    ///
    /// Compact JSON bytes representing this filter in the V1 wire format.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when operand preflight,
    /// JSON budget checks, or serialization fails.
    #[cfg(feature = "json")]
    pub fn to_json_vec_with_limits(&self, limits: JsonEncodeLimits) -> Result<Vec<u8>, crate::MetadataWireEncodeError> {
        self.preflight_wire_values(limits)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session).to_vec(self).map_err(Into::into)
    }

    /// Encodes this filter to a writer with the default JSON budget profile.
    ///
    /// The complete compact JSON document is buffered after operand preflight
    /// and budget checks, before any bytes are written to the destination. A
    /// preflight, budget, or serialization error therefore leaves the writer
    /// untouched. An I/O error during writing may leave a prefix in the writer;
    /// this method does not provide atomicity, rollback, or automatic retries.
    /// Applications are responsible for persistence and retry decisions.
    /// Passing `&mut writer` retains access to the writer after this call.
    /// This method does not call `flush`; if buffered output must be flushed,
    /// call `flush` yourself and handle its separate I/O error. The default
    /// profile is returned by
    /// [`crate::default_json_encode_limits`]; decode limits do not affect
    /// the output budget.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer that receives the encoded representation.
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination receiving the compact JSON document.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` after the complete document is written.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when operand preflight,
    /// budget checks, serialization, or destination I/O fails. Only destination
    /// I/O errors can occur after writing has started.
    #[cfg(feature = "json")]
    pub fn to_json_writer<W>(&self, writer: W) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.to_json_writer_with_limits(writer, crate::metadata_limits::default_json_encode_limits())
    }

    /// Encodes this filter to a writer with caller-provided JSON budgets.
    ///
    /// The complete compact JSON document is buffered after operand preflight
    /// and budget checks, before any bytes are written to the destination. A
    /// preflight, budget, or serialization error therefore leaves the writer
    /// untouched. An I/O error during writing may leave a prefix in the writer;
    /// this method does not provide atomicity, rollback, or automatic retries.
    /// Applications are responsible for persistence and retry decisions.
    /// Passing `&mut writer` retains access to the writer after this call.
    /// This method does not call `flush`; if buffered output must be flushed,
    /// call `flush` yourself and handle its separate I/O error. The supplied
    /// [`JsonEncodeLimits`] controls encoding; decode limits do not
    /// affect the output budget.
    ///
    /// # Type Parameters
    ///
    /// * `W` - Writer that receives the encoded representation.
    ///
    /// # Parameters
    ///
    /// * `writer` - Destination receiving the compact JSON document.
    /// * `limits` - Output and JSON-value budgets for this operation.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` after the complete document is written.
    ///
    /// # Errors
    ///
    /// Returns [`crate::MetadataWireEncodeError`] when operand preflight,
    /// budget checks, serialization, or destination I/O fails. Only destination
    /// I/O errors can occur after writing has started.
    #[cfg(feature = "json")]
    pub fn to_json_writer_with_limits<W>(
        &self,
        mut writer: W,
        limits: JsonEncodeLimits,
    ) -> Result<(), crate::MetadataWireEncodeError>
    where
        W: Write,
    {
        self.preflight_wire_values(limits)?;
        let session = JsonEncodeSession::from_limits(limits);
        JsonEncoder::new(session)
            .write_buffered(&mut writer, self)
            .map_err(Into::into)
    }

    /// Returns the root expression.
    ///
    /// # Returns
    ///
    /// The expression evaluated by this filter.
    #[inline]
    #[must_use = "the filter expression should be inspected"]
    pub const fn expression(&self) -> &FilterExpression {
        &self.expression
    }

    /// Returns the evaluation options.
    ///
    /// # Returns
    ///
    /// The policy used when evaluating conditions.
    #[inline]
    #[must_use]
    pub const fn options(&self) -> FilterMatchOptions {
        self.options
    }

    /// Returns the resource limits.
    ///
    /// # Returns
    ///
    /// The limits validated when this filter was constructed.
    #[inline]
    #[must_use = "the filter limits should be inspected"]
    pub const fn limits(&self) -> FilterLimits {
        *self.limits.get()
    }

    /// Returns whether `metadata` satisfies this filter.
    ///
    /// # Parameters
    ///
    /// * `metadata` - Metadata inspected by the filter.
    ///
    /// # Returns
    ///
    /// `true` when the metadata satisfies the expression and match options.
    #[inline]
    #[must_use]
    pub fn matches(&self, metadata: &Metadata) -> bool {
        self.expression.evaluate(metadata, self.options).is_match()
    }

    /// Visits every leaf condition in the expression.
    ///
    /// # Type Parameters
    ///
    /// * `F` - Callback invoked for each visited condition.
    ///
    /// # Parameters
    ///
    /// * `visitor` - Callback applied to each leaf condition.
    ///
    /// # Errors
    ///
    /// Returns the first error produced by `visitor`.
    #[cfg(feature = "schema")]
    #[inline]
    pub(crate) fn visit_conditions<F>(&self, mut visitor: F) -> MetadataResult<()>
    where
        F: FnMut(&Condition) -> MetadataResult<()>,
    {
        self.expression.visit_conditions(&mut visitor)
    }

    /// Preflights every operand against the shared JSON encoding budget.
    ///
    /// # Parameters
    ///
    /// * `limits` - Resource limits applied by this operation.
    ///
    /// # Errors
    ///
    /// Returns an encoding error if any operand exceeds the budget.
    #[cfg(feature = "json")]
    fn preflight_wire_values(&self, limits: JsonEncodeLimits) -> Result<(), crate::MetadataWireEncodeError> {
        /// Checks every value operand in one expression subtree.
        ///
        /// # Parameters
        ///
        /// * `expression` - Filter expression stored by the filter.
        /// * `checker` - Shared preflight checker for encoded values.
        ///
        /// # Returns
        ///
        /// `Ok(())` after every operand in the subtree passes preflight.
        ///
        /// # Errors
        ///
        /// Returns an encoding error when an operand exceeds the shared budget.
        fn visit(
            expression: &FilterExpression,
            checker: &mut ValueWireEncodePreflight,
        ) -> Result<(), crate::MetadataWireEncodeError> {
            match expression.view() {
                FilterExpressionView::Condition(condition) => condition.visit_operands(&mut |value| {
                    checker.check_value(value).map_err(crate::MetadataWireEncodeError::from)
                }),
                FilterExpressionView::And(children) | FilterExpressionView::Or(children) => {
                    for child in children {
                        visit(child, checker)?;
                    }
                    Ok(())
                }
                FilterExpressionView::Not(inner) => visit(inner, checker),
                FilterExpressionView::True | FilterExpressionView::False => Ok(()),
            }
        }
        let mut checker = ValueWireEncodePreflight::new(limits);
        visit(&self.expression, &mut checker)
    }
}

impl Serialize for MetadataFilter {
    /// Serializes this filter through its versioned wire representation.
    ///
    /// # Type Parameters
    ///
    /// * `S` - Serializer that receives the encoded representation.
    ///
    /// # Parameters
    ///
    /// * `serializer` - Serializer receiving the filter representation.
    ///
    /// # Returns
    ///
    /// The serializer's representation of this filter.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error if conversion to the wire form or
    /// serialization fails.
    #[inline]
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        MetadataFilterWireV1Ref::try_from(self)
            .map_err(<S::Error as SerError>::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MetadataFilter {
    /// Deserializes a filter using library hard limits as receiver limits.
    ///
    /// # Type Parameters
    ///
    /// * `D` - Deserializer that provides the encoded representation.
    ///
    /// # Parameters
    ///
    /// * `deserializer` - Deserializer providing the filter representation.
    ///
    /// # Returns
    ///
    /// The reconstructed filter.
    ///
    /// # Errors
    ///
    /// Returns the deserializer's error if the versioned representation is
    /// malformed or violates the filter limits.
    #[inline]
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::deserialize_with_filter_limits(deserializer, FilterLimits::MAX)
    }
}
