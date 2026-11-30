// SPDX-License-Identifier: CC0-1.0

//! How this service words a value outside a member's modelled `@pattern`.
//!
//! A member whose target shape carries a `@pattern` is walked by the framework while the
//! request is validated, so a value the pattern excludes is refused BEFORE the handler runs —
//! structurally, as a [`Refusal::Invalid`] carrying a [`ViolationKind::Pattern`] at the
//! member's path. The framework's own wording for that violation reports the regular
//! expression under the generic validation code, which is a code NO operation of this service
//! models: a client catching the modelled `InvalidParameterValueException` — the error every
//! operation taking such a member declares for a value it cannot take — never catches it, so
//! the repair logic keyed on that modelled class is dead code against a malformed identifier.
//! ElastiCache states such a value as the bad parameter value it is — HTTP 400,
//! `InvalidParameterValue` — with the sentence it words for THAT member.
//!
//! The rule is therefore the one [`super::enum_value`] states for the sibling class of
//! modelled constraint, and this module is the same shape: a TABLE ([`WORDED_MEMBERS`]) keyed
//! by the member the violation is at, holding the sentence the service words for it. The
//! sentence belongs to the member rather than to the operation, because this seam is
//! service-wide — it is handed the member the violation is at and not the operation that was
//! refused — and because the service words one member's form rule the same way wherever it
//! states it, so every operation taking the member answers one refusal for a value no
//! resource of that kind could be named by.
//!
//! A member the table does not hold keeps the framework's whole answer, for the reasons
//! [`super::enum_value`] records: the code and the sentence are one choice, and a member joins
//! the table when the sentence AWS words for it is known.

use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// The awsQuery error code ElastiCache names a bad parameter value with, which is what the
/// `InvalidParameterValueException` the operations taking these members model renders as.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The form rule ElastiCache states over an RBAC user id: wholly fixed text for the whole
/// error class, naming neither the member nor the value the request sent, so a client reads
/// the same sentence whichever id it asked for.
///
/// `UserId` is the one member of this API whose form the model expresses as a `@pattern`
/// (`^[a-zA-Z][a-zA-Z0-9\-]*$`, `smithy_query(query="shape", shape="UserId")`); the sentence
/// states that rule in the service's own words, as the identifier grammar every name of this
/// service shares (compare [`crate::state::identifier_refusal`], which words the same grammar
/// for the members the service refuses in its handlers).
pub const INVALID_USER_ID_FORM: &str = "User id must begin with a letter; must contain only \
     ASCII letters, digits, and hyphens; and must not end with a hyphen or contain two \
     consecutive hyphens.";

/// One member whose `@pattern` refusal this service words itself.
///
/// A named record rather than a tuple, so each part says what it is where it is read.
struct WordedMember {
    /// The member, as the framework spells the LEADING segment of a violation's path:
    /// lowerCamel, with the position inside a collection following it.
    member: &'static str,
    /// The sentence the refusal carries. Fixed text: a form rule is about the shape of a
    /// value, so the service states the rule rather than the value that missed it.
    sentence: &'static str,
}

/// Every member of this API whose `@pattern` refusal ElastiCache words itself.
///
/// `userId` is `CreateUser`, `ModifyUser` and `DeleteUser`'s `UserId` — the members targeting
/// the `UserId` shape whose form this service states, whose pattern carries the form rule
/// [`INVALID_USER_ID_FORM`] states.
///
/// `DescribeUsers`' own `UserId` is deliberately out of reach of this table: that READ
/// resolves the id it was given and answers the modelled `UserNotFoundFault` for an id no
/// user carries, so the member keeps its constraints off the boundary walk altogether
/// (`skip_validation` on `crate::ops::types::describe_users_types::DescribeUsersInput`) and no
/// pattern violation is ever raised for it.
///
/// The user-id LIST members (`CreateUserGroup$UserIds`, `ModifyUserGroup$UserIdsToAdd` /
/// `UserIdsToRemove`) are deliberately absent: their handlers RESOLVE each id against the
/// account's users and answer `UserNotFoundFault` for one no user carries, and what the
/// service words for an element outside the form is not recorded — so they keep the
/// framework's own diagnosis, which at least names the value and the constraint it missed.
const WORDED_MEMBERS: &[WordedMember] = &[WordedMember {
    member: "userId",
    sentence: INVALID_USER_ID_FORM,
}];

/// How this service words `refusal` when it is a value outside a modelled `@pattern` at a
/// member [`WORDED_MEMBERS`] holds, or `None` to leave it to the renderer that would otherwise
/// answer.
///
/// Only a PATTERN violation is reworded, and only at those members: a request refused for
/// anything else keeps the diagnosis that names what it failed — including the `@length`
/// minimum of a LIST member, which is about how many elements the request sent rather than
/// about the form of any one of them.
pub fn pattern_value_refusal(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    // The FIRST such violation, which is the value a caller fixing the request changes next.
    let worded = violations.iter().find_map(|violation| {
        if !matches!(violation.kind, ViolationKind::Pattern(_)) {
            return None;
        }
        worded_member(violation)
    })?;
    Some(Refused {
        code: INVALID_PARAMETER_VALUE.to_string(),
        message: worded.sentence.to_string(),
    })
}

/// The table row for the member `violation` is at, or `None` when this service words no
/// sentence of its own for it.
fn worded_member(violation: &Violation) -> Option<&'static WordedMember> {
    let member = violation
        .path
        .split('.')
        .next()
        .unwrap_or(violation.path.as_str());
    WORDED_MEMBERS
        .iter()
        .find(|worded| worded.member == member)
}
