// SPDX-License-Identifier: CC0-1.0

//! How this service states a refusal of a resource id that does not match its modelled
//! pattern.
//!
//! Every id of this API is a string shape carrying a `@pattern` of one fixed form —
//! `^<prefix>-[0-9a-f]{32}$`, with a trailing element index on the two ids that carry one
//! (`smithy_query(query="shape", shape="FarmId,WorkerId,TaskId,SessionActionId")`) — and a
//! request naming one of them is refused by that pattern before any handler runs. The
//! framework states such a refusal in the sentence most services use
//! ("<n> validation error detected: Value '<value>' at '<member>' …"); this service does not
//! word it that way.
//!
//! Recorded behaviour for this class: HTTP 400 `ValidationException` whose message is
//! `Total <n> validation error found`, followed by one indented pair of lines per violation —
//! the member the request named, then `string does not match regex "<pattern>"` with the
//! pattern as the model declares it, anchors included. The variable parts are the number of
//! violations, each member's own path and each member's modelled pattern; the request's value
//! is NOT echoed, which is the other half of the difference from the framework's sentence.
//!
//! Only this class is reworded here. A refusal of any other kind — an absent required member,
//! a value outside a `@length` or `@range` bound, a value outside an enum's value set — keeps
//! the framework's wording, because nothing records this service stating those in these
//! words.

use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::smithy_server_runtime::{Refusal, Refused};

/// The error code this service names a refused request with, as the model declares the
/// shape (`com.amazonaws.deadline#ValidationException`, HTTP 400).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The middle of every id pattern of this API: the hyphen and the 32 hexadecimal characters
/// that follow the resource's own prefix. A `@pattern` carrying this is a pattern on one of
/// this service's ids, which is the class this module words.
const ID_PATTERN_BODY: &str = "-[0-9a-f]{32}";

/// How this service states `refusal`, or `None` to keep the framework's wording.
///
/// `Some` only when EVERY violation is an id-pattern violation: a request that broke one of
/// those rules and something else as well is a refusal this service has no recorded wording
/// for, so it keeps the framework's.
pub fn refused(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    if violations.is_empty() {
        return None;
    }
    let mut stated = String::new();
    for violation in violations {
        stated.push_str(&id_pattern_clause(violation)?);
    }
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!(
            "Total {} validation error found{stated}",
            violations.len()
        ),
    })
}

/// The lines this service states about one id-pattern violation, or `None` when the
/// violation is not of that class.
///
/// The member is named by its own path, so an id nested inside a request body names the
/// whole path to it, exactly as the member the request carried is reached.
fn id_pattern_clause(violation: &Violation) -> Option<String> {
    let ViolationKind::Pattern(pattern) = &violation.kind else {
        return None;
    };
    if !pattern.contains(ID_PATTERN_BODY) {
        return None;
    }
    Some(format!(
        "\n {}\n string does not match regex \"{pattern}\"",
        violation.path
    ))
}
