// SPDX-License-Identifier: CC0-1.0

//! Type definitions reached by more than one operation: the modelled failures both
//! reads of the Extension's cache answer with, and the one wording each of them has.
//!
//! Each structure/union is declared exactly once across this service's `types/`
//! modules, and `types/mod.rs` re-exports them all.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-appconfigcloudextension-appconfig.json");

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#ValidationException")]
#[derive(Debug, Clone, Default)]
pub struct ValidationException {
    pub message: String,
    pub reason: String,
    pub errors: Option<Vec<ValidationError>>,
}

#[smithy_macros::smithy(union_for = "com.amazonaws.appconfigcloudextension#ValidationError")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum ValidationError {
    fieldConstraint(FieldConstraint),
    semanticError(SemanticError),
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#SemanticError")]
#[derive(Debug, Clone, Default)]
pub struct SemanticError {
    pub problem: String,
    pub item: Option<String>,
    pub value: Option<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#FieldConstraint")]
#[derive(Debug, Clone)]
pub struct FieldConstraint {
    pub field: String,
    pub value: Option<String>,
    pub constraint: Constraint,
}

#[smithy_macros::smithy(union_for = "com.amazonaws.appconfigcloudextension#Constraint")]
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Constraint {
    Required(bool),
    Type(TypeConstraint),
    Length(LengthConstraint),
    Range(RangeConstraint),
    Pattern(PatternConstraint),
    Enum(EnumConstraint),
    Union(bool),
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#TypeConstraint")]
#[derive(Debug, Clone, Default)]
pub struct TypeConstraint {
    pub expected: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#LengthConstraint")]
#[derive(Debug, Clone, Default)]
pub struct LengthConstraint {
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub tested: i64,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#RangeConstraint")]
#[derive(Debug, Clone, Default)]
pub struct RangeConstraint {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#PatternConstraint")]
#[derive(Debug, Clone, Default)]
pub struct PatternConstraint {
    pub pattern: String,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#EnumConstraint")]
#[derive(Debug, Clone, Default)]
pub struct EnumConstraint {
    pub allowed: Vec<String>,
}

#[smithy_macros::smithy(shape = "com.amazonaws.appconfigcloudextension#InternalServerException")]
#[derive(Debug, Clone, Default)]
pub struct InternalServerException {
    pub message: String,
}

/// The values `ValidationExceptionReason` accepts on the wire.
pub const VALIDATION_EXCEPTION_REASON_VALUES: &[&str] =
    &["FIELD_VALIDATION_FAILED", "CANNOT_PARSE", "UNKNOWN_OPERATION"];

/// The reason a refusal of a request's own members carries: one or more members
/// failed validation, or the request was refused for a reason named in `errors`.
pub const REASON_FIELD_VALIDATION_FAILED: &str = VALIDATION_EXCEPTION_REASON_VALUES[0];

/// The `SemanticError::problem` of a request naming a configuration the Extension holds
/// nothing for, as `ValidationException` itself documents its `errors` member ("A
/// configuration or flag that doesn't exist is a semanticError with problem
/// RESOURCE_NOT_FOUND or FLAG_NOT_FOUND").
pub const PROBLEM_RESOURCE_NOT_FOUND: &str = "RESOURCE_NOT_FOUND";

/// The `SemanticError::problem` of a request naming a flag the cached configuration
/// profile does not configure; see [`PROBLEM_RESOURCE_NOT_FOUND`].
pub const PROBLEM_FLAG_NOT_FOUND: &str = "FLAG_NOT_FOUND";

/// The input member a [`PROBLEM_RESOURCE_NOT_FOUND`] refusal is about: the
/// configuration profile, which is what identifies the configuration a read is over.
const CONFIGURATION_MEMBER: &str = "configuration";

/// The input member a [`PROBLEM_FLAG_NOT_FOUND`] refusal is about.
const FLAG_MEMBER: &str = "flag";

/// The modelled `ValidationException` (HTTP 400) for a triple the Extension's cache
/// holds no configuration for — the refusal BOTH reads answer, so neither can word it
/// differently from the other.
///
/// The `message` describes the failure, as the shape documents ("The message describes
/// every failure"), and every part of it that is not fixed text comes from the request:
/// the three identifiers the read named. What a client branches on is `reason` and
/// `errors`, so the semantic failure travels there too, with the member the problem
/// concerns and the value that could not be resolved.
pub fn no_cached_configuration(
    application: &str,
    environment: &str,
    configuration: &str,
) -> ValidationException {
    ValidationException {
        message: format!(
            "1 validation error detected: no configuration is cached for application \
             '{application}', environment '{environment}', configuration '{configuration}'"
        ),
        reason: REASON_FIELD_VALIDATION_FAILED.to_string(),
        errors: Some(vec![ValidationError::semanticError(SemanticError {
            problem: PROBLEM_RESOURCE_NOT_FOUND.to_string(),
            item: Some(CONFIGURATION_MEMBER.to_string()),
            value: Some(configuration.to_string()),
        })]),
    }
}

/// The modelled `ValidationException` (HTTP 400) for a flag the cached configuration
/// profile does not configure — including a profile that is not a feature flag profile
/// at all, which configures no flag under any key.
///
/// Worded like [`no_cached_configuration`]: fixed text plus the flag key and the
/// configuration profile the request named.
pub fn no_such_flag(configuration: &str, flag: &str) -> ValidationException {
    ValidationException {
        message: format!(
            "1 validation error detected: the configuration profile '{configuration}' \
             configures no flag '{flag}'"
        ),
        reason: REASON_FIELD_VALIDATION_FAILED.to_string(),
        errors: Some(vec![ValidationError::semanticError(SemanticError {
            problem: PROBLEM_FLAG_NOT_FOUND.to_string(),
            item: Some(FLAG_MEMBER.to_string()),
            value: Some(flag.to_string()),
        })]),
    }
}

/// What the Extension says when its own cache cannot be reached at all: the modelled
/// `InternalServerException` (HTTP 500), whose shape documents it as "An unexpected
/// internal error occurred. Retry the request."
///
/// Fixed text that carries nothing from the request — the request is not what went
/// wrong. Reached only when this service's store is absent from the engine the
/// operation was constructed with, which no client can cause.
pub const CACHE_UNREACHABLE_MESSAGE: &str =
    "The Extension's configuration cache is unavailable. Retry the request.";

/// The modelled `InternalServerException` for a cache that cannot be read; see
/// [`CACHE_UNREACHABLE_MESSAGE`].
pub fn cache_unreachable() -> InternalServerException {
    InternalServerException {
        message: CACHE_UNREACHABLE_MESSAGE.to_string(),
    }
}
