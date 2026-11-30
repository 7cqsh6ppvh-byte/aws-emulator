// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS a refusal — the one place each of its modelled errors is built.
//!
//! Three of this service's error shapes say in the model that their `message` is "A short
//! summary that is the same for every" instance of that error, and name the members that
//! carry the details instead: `resourceType`/`identifier` on `ResourceNotFoundException`,
//! `conflict` on `ConflictException`, `reason`/`errors` on `ValidationException`,
//! `resourceType`/`resourceId` on `ServiceQuotaExceededException`. So the summary is a
//! CONSTANT here and the details are built per refusal, which is also what keeps two
//! operations from stating one failure two ways.

use crate::ops::types::*;

/// The summary every `ResourceNotFoundException` of this service carries, the shape's own
/// sentence for the failure it reports.
pub const RESOURCE_NOT_FOUND_MESSAGE: &str =
    "The specified resource does not exist or the caller does not have permission to \
     access it.";

/// The summary every `ConflictException` of this service carries.
pub const CONFLICT_MESSAGE: &str = "The request conflicts with the current state of the resource.";

/// The summary every `ValidationException` of this service carries.
pub const VALIDATION_MESSAGE: &str =
    "The request was malformed or contained invalid parameter values.";

/// The summary every `ServiceQuotaExceededException` of this service carries.
pub const QUOTA_EXCEEDED_MESSAGE: &str = "The request would exceed a service quota for the account.";

/// The summary every `InternalServerException` of this service carries, the shape's own
/// sentence for the failure it reports.
pub const INTERNAL_SERVER_MESSAGE: &str =
    "The service couldn't process the request because of an internal error. Retry with \
     capped exponential backoff and jitter.";

/// The modelled `InternalServerException` for a request that reached a handler mounted on
/// an engine that holds no store for this service: the one failure on this side of the
/// wire that cannot be answered from state.
pub fn store_unavailable() -> InternalServerException {
    InternalServerException {
        message: INTERNAL_SERVER_MESSAGE.to_string(),
        // Nothing here is rate-limited, so there is no wait to report: "When present, the
        // number of seconds to wait before retrying".
        retry_after_seconds: None,
    }
}

/// The `ValidationExceptionReason` for a request whose fields did not validate: "One or
/// more input fields failed validation."
pub const REASON_FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// How `resourceType` names a profile — the model's own name for the resource
/// (`com.amazonaws.cloudextensions#Profile`).
pub const PROFILE_RESOURCE_TYPE: &str = "Profile";

/// How `resourceType` names a profile entry.
pub const PROFILE_ENTRY_RESOURCE_TYPE: &str = "ProfileEntry";

/// How `resourceType` names an extension.
pub const EXTENSION_RESOURCE_TYPE: &str = "Extension";

/// How `resourceType` names the account a quota is measured over: "such as the account
/// that holds a set of profiles" (`ServiceQuotaExceededException$resourceType`).
pub const ACCOUNT_RESOURCE_TYPE: &str = "Account";

/// The `UpdateStrategy` value under which an entry does NOT adopt a later release: "The
/// update strategy to use when a new extension version is available."
pub const UPDATE_STRATEGY_MANUAL: &str = "MANUAL";

/// The modelled `ResourceNotFoundException` for an identifier that names no resource of
/// `resource_type`: the constant summary, the type that was not found, and "The identifier
/// that was used in the lookup."
pub fn not_found(resource_type: &str, identifier: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: RESOURCE_NOT_FOUND_MESSAGE.to_string(),
        resource_type: Some(resource_type.to_string()),
        identifier: Some(identifier.to_string()),
    }
}

/// The modelled `ConflictException` for a request giving `field` a `value` that
/// `conflicts_with` already uses: "A field that must be unique has a value another
/// resource already uses."
pub fn duplicate_value(field: &str, value: &str, conflicts_with: &str) -> ConflictException {
    ConflictException {
        message: CONFLICT_MESSAGE.to_string(),
        conflict: Some(Conflict::duplicateValue(DuplicateValueConflict {
            field: field.to_string(),
            value: value.to_string(),
            conflicts_with: Some(conflicts_with.to_string()),
        })),
    }
}

/// The modelled `ValidationException` for one field whose value failed a constraint:
/// `field` is "The path of the field that failed validation, with nested members joined by
/// dots", and `constraint` is "The reason why the field's value is invalid."
///
/// `value` is the field's own value, carried only where the member is not `@sensitive`: a
/// refusal never echoes a value the model marks sensitive.
pub fn field_constraint(field: &str, value: Option<&str>, constraint: &str) -> ValidationException {
    ValidationException {
        message: VALIDATION_MESSAGE.to_string(),
        reason: REASON_FIELD_VALIDATION_FAILED.to_string(),
        errors: Some(vec![ValidationError::fieldConstraint(FieldConstraint {
            field: Some(field.to_string()),
            value: value.map(str::to_string),
            constraint: Some(constraint.to_string()),
            constraint_values_from: None,
        })]),
    }
}

/// The modelled `ValidationException` for "A problem with the request that a single field
/// constraint doesn't describe": `problem` is "An uppercase code naming the problem",
/// `item` "The field or item the problem applies to", and `value` "The value that caused
/// the problem, when there is one" — left out for a value the model marks sensitive.
pub fn semantic_error(problem: &str, item: &str, value: Option<&str>) -> ValidationException {
    ValidationException {
        message: VALIDATION_MESSAGE.to_string(),
        reason: REASON_FIELD_VALIDATION_FAILED.to_string(),
        errors: Some(vec![ValidationError::semanticError(SemanticError {
            problem: problem.to_string(),
            item: Some(item.to_string()),
            value: value.map(str::to_string),
        })]),
    }
}

/// The `problem` code for an `approve` entry naming a capability the extension version
/// does not declare — the code the model itself gives as an example of one
/// (`SemanticError$problem`: "such as `UNKNOWN_CAPABILITY`").
pub const PROBLEM_UNKNOWN_CAPABILITY: &str = "UNKNOWN_CAPABILITY";

/// The `problem` code for a `settings` member naming a setting the extension version does
/// not declare. The submitted settings "will be validated against the extension's
/// settings' definitions" (`CreateProfileEntryOutput$effectiveSettings`), and a setting
/// the schema does not declare has no definition to validate against.
pub const PROBLEM_UNKNOWN_SETTING: &str = "UNKNOWN_SETTING";

/// The `problem` code for an `interfaces` key naming an interface the extension version
/// does not declare. The member is "keyed by the id of an interface the extension
/// declares", so a key that names none configures nothing.
pub const PROBLEM_UNKNOWN_INTERFACE: &str = "UNKNOWN_INTERFACE";

/// The modelled `ServiceQuotaExceededException` for a request that would take
/// `resource_id` past the quota on `resource_type`.
pub fn quota_exceeded(resource_type: &str, resource_id: &str) -> ServiceQuotaExceededException {
    ServiceQuotaExceededException {
        message: QUOTA_EXCEEDED_MESSAGE.to_string(),
        resource_type: Some(resource_type.to_string()),
        resource_id: Some(resource_id.to_string()),
        // "The service code for quota lookup" is this service's own code, the name its
        // requests are signed with; there is no published quota code to report beside it.
        service_code: Some(super::ARN_NAMESPACE.to_string()),
        quota_code: None,
    }
}

/// The dotted path of the `nextToken` member, as a refusal names it.
pub const NEXT_TOKEN_FIELD: &str = "nextToken";

/// Why a `nextToken` this service did not issue is refused. A continuation token is
/// opaque and meaningful only to the listing that minted it, so the requirement is its
/// provenance, not its shape.
pub const NEXT_TOKEN_CONSTRAINT: &str =
    "must be a pagination token a previous call of this operation returned";

/// The modelled `ValidationException` for a `nextToken` that names no position in the
/// listing replaying it. The token's own text is not echoed: it tells the caller nothing
/// it does not already hold, and the refusal is about where the token came from.
pub fn invalid_next_token() -> ValidationException {
    field_constraint(NEXT_TOKEN_FIELD, None, NEXT_TOKEN_CONSTRAINT)
}
