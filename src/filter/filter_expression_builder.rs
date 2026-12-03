// =============================================================================
//    Copyright (c) 2025 - 2026 Haixing Hu.
//
//    SPDX-License-Identifier: Apache-2.0
//
//    Licensed under the Apache License, Version 2.0.
// =============================================================================
//! Fluent builder for [`crate::FilterExpression`].

use qubit_value::Value;

use crate::Condition;
use crate::FilterExpression;
use crate::FilterLimitKind;
use crate::FilterLimits;
use crate::MetadataError;
use crate::MetadataResult;
use crate::filter::condition::validate_operand;

/// Fluent builder for a non-empty [`FilterExpression`].
///
/// Predicates without an explicit connector are joined by logical AND.
/// Construction stops at the first invalid operand or resource limit. Later
/// operands are not converted, iterators are not consumed, and group callbacks
/// are not invoked. Argument expressions themselves are still evaluated by
/// Rust.
///
/// # Examples
///
/// ```
/// use qubit_metadata::FilterExpressionBuilder;
///
/// # fn main() -> qubit_metadata::MetadataResult<()> {
/// let expression = FilterExpressionBuilder::default()
///     .eq("tenant", "acme")
///     .build()?;
/// assert!(matches!(expression.view(), qubit_metadata::FilterExpressionView::Condition(_)));
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilterExpressionBuilder {
    /// Expression assembled so far, if at least one operation succeeded.
    expression: Option<FilterExpression>,
    /// First construction error captured for fail-closed builder chaining.
    error: Option<MetadataError>,
}

impl FilterExpressionBuilder {
    /// Creates an empty expression builder.
    #[inline]
    pub(crate) const fn new() -> Self {
        Self {
            expression: None,
            error: None,
        }
    }

    /// Builds the assembled expression.
    ///
    /// # Errors
    ///
    /// Returns [`MetadataError::InvalidFilterExpression`] for empty or invalid
    /// groups, [`MetadataError::FilterLimitExceeded`] for oversized trees, or
    /// [`MetadataError::InvalidFilterOperand`] for unset operands or operands
    /// that cannot be represented by the V1 wire format, including non-finite
    /// floating-point values. Chained construction retains the first error
    /// and returns it from this method.
    #[inline]
    pub fn build(self) -> MetadataResult<FilterExpression> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let expression = self.expression.ok_or(MetadataError::InvalidFilterExpression {
            message: "a filter expression must contain at least one condition".to_string(),
        })?;
        expression.validate_limits(FilterLimits::MAX)?;
        Ok(expression)
    }

    /// Appends `key == value` with logical AND.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn eq<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::Equal {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends `key != value` with logical AND.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn ne<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::NotEqual {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends `key < value` with logical AND.
    ///
    /// This constructs the predicate without checking a schema. At match time,
    /// numeric operands use the configured comparison policy, strings use
    /// their existing lexicographic order, and other type combinations produce
    /// an unknown match outcome. A schema check is separate and is performed
    /// by `MetadataFilterBuilder::build_checked`, which requires the `schema`
    /// feature and a metadata schema.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn lt<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::Less {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends `key <= value` with logical AND.
    ///
    /// This constructs the predicate without checking a schema. At match time,
    /// numeric operands use the configured comparison policy, strings use
    /// their existing lexicographic order, and other type combinations produce
    /// an unknown match outcome. A schema check is separate and is performed
    /// by `MetadataFilterBuilder::build_checked`, which requires the `schema`
    /// feature and a metadata schema.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn le<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::LessEqual {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends `key > value` with logical AND.
    ///
    /// This constructs the predicate without checking a schema. At match time,
    /// numeric operands use the configured comparison policy, strings use
    /// their existing lexicographic order, and other type combinations produce
    /// an unknown match outcome. A schema check is separate and is performed
    /// by `MetadataFilterBuilder::build_checked`, which requires the `schema`
    /// feature and a metadata schema.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn gt<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::Greater {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends `key >= value` with logical AND.
    ///
    /// This constructs the predicate without checking a schema. At match time,
    /// numeric operands use the configured comparison policy, strings use
    /// their existing lexicographic order, and other type combinations produce
    /// an unknown match outcome. A schema check is separate and is performed
    /// by `MetadataFilterBuilder::build_checked`, which requires the `schema`
    /// feature and a metadata schema.
    ///
    /// # Type Parameters
    ///
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `value` - Value supplied for the condition.
    #[inline]
    #[must_use]
    pub fn ge<T>(self, key: &str, value: T) -> Self
    where
        T: Into<Value>,
    {
        self.append(
            key,
            || Condition::GreaterEqual {
                key: key.to_string(),
                value: to_value(value),
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends a membership predicate with logical AND.
    ///
    /// # Type Parameters
    ///
    /// * `I` - Iterator that supplies candidate values.
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `values` - Candidate values used by the condition.
    #[inline]
    #[must_use]
    pub fn in_set<I, T>(mut self, key: &str, values: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<Value>,
    {
        if self.error.is_some() {
            return self;
        }
        if key.len() > FilterLimits::MAX.max_key_bytes() {
            self.error = Some(MetadataError::FilterLimitExceeded {
                kind: FilterLimitKind::KeyBytes,
                value: key.len(),
                maximum: FilterLimits::MAX.max_key_bytes(),
            });
            return self;
        }
        let values = match collect_values("in_set", values) {
            Ok(values) => values,
            Err(error) => {
                self.error = Some(error);
                return self;
            }
        };
        self.append(
            key,
            || Condition::In {
                key: key.to_string(),
                values,
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends a non-membership predicate with logical AND.
    ///
    /// # Type Parameters
    ///
    /// * `I` - Iterator that supplies candidate values.
    /// * `T` - Value type converted into the stored representation.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `values` - Candidate values used by the condition.
    #[inline]
    #[must_use]
    pub fn not_in_set<I, T>(mut self, key: &str, values: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<Value>,
    {
        if self.error.is_some() {
            return self;
        }
        if key.len() > FilterLimits::MAX.max_key_bytes() {
            self.error = Some(MetadataError::FilterLimitExceeded {
                kind: FilterLimitKind::KeyBytes,
                value: key.len(),
                maximum: FilterLimits::MAX.max_key_bytes(),
            });
            return self;
        }
        let values = match collect_values("not_in_set", values) {
            Ok(values) => values,
            Err(error) => {
                self.error = Some(error);
                return self;
            }
        };
        self.append(
            key,
            || Condition::NotIn {
                key: key.to_string(),
                values,
            },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends an existence predicate with logical AND.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    #[inline]
    #[must_use]
    pub fn exists(self, key: &str) -> Self {
        self.append(
            key,
            || Condition::Exists { key: key.to_string() },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends a non-existence predicate with logical AND.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    #[inline]
    #[must_use]
    pub fn not_exists(self, key: &str) -> Self {
        self.append(
            key,
            || Condition::NotExists { key: key.to_string() },
            FilterExpression::and_unchecked,
        )
    }

    /// Appends a grouped expression with logical AND.
    ///
    /// # Type Parameters
    ///
    /// * `F` - Callback that visits operands or constructs a nested group.
    ///
    /// # Parameters
    ///
    /// * `build` - Callback that constructs the nested group.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_metadata::FilterExpression;
    ///
    /// let expression = FilterExpression::builder()
    ///     .eq("tenant", "acme")
    ///     .and_group(|group| group.exists("region").ne("region", "blocked"))
    ///     .build()?;
    /// # Ok::<(), qubit_metadata::MetadataError>(())
    /// ```
    #[inline]
    #[must_use]
    pub fn and_group<F>(self, build: F) -> Self
    where
        F: FnOnce(Self) -> Self,
    {
        if self.error.is_some() {
            return self;
        }
        self.combine_group("AND", build(Self::new()), FilterExpression::and_unchecked)
    }

    /// Appends a grouped expression with logical OR.
    ///
    /// # Type Parameters
    ///
    /// * `F` - Callback that visits operands or constructs a nested group.
    ///
    /// # Parameters
    ///
    /// * `build` - Callback that constructs the nested group.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_metadata::{
    ///     FilterExpression,
    ///     Metadata,
    ///     MetadataFilter,
    /// };
    ///
    /// let expression = FilterExpression::builder()
    ///     .eq("tenant", "acme")
    ///     .or_group(|group| {
    ///         group
    ///             .eq("priority", 1_i64)
    ///             .or_group(|alternative| alternative.eq("priority", 2_i64))
    ///     })
    ///     .build()?;
    /// let filter = MetadataFilter::builder()
    ///     .expression(expression)
    ///     .build()?;
    /// let metadata = Metadata::new()
    ///     .with("tenant", "other")
    ///     .with("priority", 2_i64);
    ///
    /// assert!(filter.matches(&metadata));
    /// # Ok::<(), qubit_metadata::MetadataError>(())
    /// ```
    #[inline]
    #[must_use]
    pub fn or_group<F>(self, build: F) -> Self
    where
        F: FnOnce(Self) -> Self,
    {
        if self.error.is_some() {
            return self;
        }
        self.combine_group("OR", build(Self::new()), FilterExpression::or_unchecked)
    }

    /// Negates the expression built so far.
    ///
    /// # Examples
    ///
    /// ```
    /// use qubit_metadata::FilterExpression;
    ///
    /// let expression = FilterExpression::builder()
    ///     .eq("state", "deleted")
    ///     .not()
    ///     .build()?;
    /// # Ok::<(), qubit_metadata::MetadataError>(())
    /// ```
    #[allow(clippy::should_implement_trait)]
    #[inline]
    #[must_use]
    pub fn not(mut self) -> Self {
        if self.error.is_some() {
            return self;
        }
        let Some(expression) = self.expression.take() else {
            self.error = Some(MetadataError::InvalidFilterExpression {
                message: "cannot negate an empty filter expression".to_string(),
            });
            return self;
        };
        match expression.try_not() {
            Ok(expression) => self.expression = Some(expression),
            Err(error) => self.error = Some(error),
        }
        self
    }

    /// Adds a lazily constructed condition and enforces hard limits
    /// immediately.
    ///
    /// # Parameters
    ///
    /// * `key` - Metadata key used by the condition.
    /// * `condition` - Deferred constructor for the next condition, evaluated
    ///   only while the builder is still valid.
    /// * `combine` - Function that combines the existing expression with the
    ///   new condition.
    fn append(
        mut self,
        key: &str,
        condition: impl FnOnce() -> Condition,
        combine: fn(FilterExpression, FilterExpression) -> FilterExpression,
    ) -> Self {
        if self.error.is_some() {
            return self;
        }
        let maximum = FilterLimits::MAX.max_key_bytes();
        if key.len() > maximum {
            self.error = Some(MetadataError::FilterLimitExceeded {
                kind: FilterLimitKind::KeyBytes,
                value: key.len(),
                maximum,
            });
            return self;
        }
        let condition = condition();
        if let Err(error) = condition.validate_limits(FilterLimits::MAX) {
            self.error = Some(error);
            return self;
        }
        let next = match FilterExpression::condition(condition) {
            Ok(expression) => expression,
            Err(error) => {
                self.error = Some(error);
                return self;
            }
        };
        let expression = match self.expression.take() {
            Some(previous) => combine(previous, next),
            None => next,
        };
        if expression.validate_structure_limits(FilterLimits::MAX).is_ok() {
            self.expression = Some(expression);
        } else {
            match expression.validate_limits(FilterLimits::MAX) {
                Ok(()) => self.expression = Some(expression),
                Err(error) => self.error = Some(error),
            }
        }
        self
    }

    /// Combines a non-empty nested group and immediately enforces hard limits.
    ///
    /// # Parameters
    ///
    /// * `operator` - Logical operator included in an empty-group error.
    /// * `group` - Nested builder whose first error or completed expression is
    ///   incorporated into this builder.
    /// * `combine` - Function that joins the existing expression and group.
    fn combine_group(
        mut self,
        operator: &'static str,
        group: Self,
        combine: fn(FilterExpression, FilterExpression) -> FilterExpression,
    ) -> Self {
        if self.error.is_some() {
            return self;
        }
        let group = match (group.error, group.expression) {
            (Some(error), _) => {
                self.error = Some(error);
                return self;
            }
            (None, Some(expression)) => expression,
            (None, None) => {
                self.error = Some(empty_group_error(operator));
                return self;
            }
        };
        let expression = match self.expression.take() {
            Some(previous) => combine(previous, group),
            None => group,
        };
        if expression.validate_structure_limits(FilterLimits::MAX).is_ok() {
            self.expression = Some(expression);
        } else {
            match expression.validate_limits(FilterLimits::MAX) {
                Ok(()) => self.expression = Some(expression),
                Err(error) => self.error = Some(error),
            }
        }
        self
    }
}

/// Creates the invalid-expression error for a group with no conditions.
///
/// # Parameters
///
/// * `operator` - Logical operator named in the error message.
///
/// # Returns
///
/// An invalid-expression error whose message identifies `operator`.
fn empty_group_error(operator: &'static str) -> MetadataError {
    MetadataError::InvalidFilterExpression {
        message: format!("{operator} group must contain at least one condition"),
    }
}

/// Converts an input value into the representation stored in a condition.
///
/// # Type Parameters
///
/// * `T` - Input type convertible to the stored [`Value`] representation.
///
/// # Parameters
///
/// * `value` - Value supplied for the condition.
#[inline]
fn to_value<T>(value: T) -> Value
where
    T: Into<Value>,
{
    value.into()
}

/// Converts and validates membership operands in iterator order.
///
/// # Type Parameters
///
/// * `I` - Iterator source consumed in input order.
/// * `T` - Input type converted to [`Value`] before validation.
///
/// # Parameters
///
/// * `operator` - Membership operator named in any operand error.
/// * `values` - Candidate operands, consumed lazily until the first error.
///
/// # Returns
///
/// The converted operands when all values are valid and within the hard limit.
///
/// # Errors
///
/// Returns the first [`MetadataError::InvalidFilterOperand`] encountered.
/// If all preceding operands are valid, returns
/// [`MetadataError::FilterLimitExceeded`] when a 129th item is requested; that
/// item is consumed from the iterator but not converted.
fn collect_values<I, T>(operator: &'static str, values: I) -> MetadataResult<Vec<Value>>
where
    I: IntoIterator<Item = T>,
    T: Into<Value>,
{
    let maximum = FilterLimits::MAX.max_set_values();
    let mut result = Vec::new();
    for value in values {
        if result.len() == maximum {
            return Err(MetadataError::FilterLimitExceeded {
                kind: FilterLimitKind::SetValues,
                value: maximum + 1,
                maximum,
            });
        }
        let value = value.into();
        validate_operand(operator, &value)?;
        result.push(value);
    }
    Ok(result)
}
