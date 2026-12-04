// SPDX-License-Identifier: CC0-1.0

//! Which FORMS of `Resource` the Amazon States Language defines for a `Task` state, so a
//! definition naming work in none of them is refused where it is written.
//!
//! A `Task` state's `Resource` "uniquely identifies the specific task to execute": it is
//! an ARN, and the language defines the shapes that ARN takes — a service integration of
//! this service's own namespace, an activity of this service, or a function invoked
//! directly. Text outside those shapes names no task at all, for any execution's data, so
//! it is a defect of the DEFINITION rather than a failure of one run
//! ([`super::super::asl::diagnose`] reports it as the schema defect it is, stated by the
//! sentence the service words such a value with).
//!
//! This is a reading of the FORM and of nothing else, and it is the create-time reading
//! rather than the data plane's ([`super::read`]): `read` answers what CALL a `Resource`
//! names and declines, with a cause an execution fails under, both text that names no task
//! at all and text that names work this emulator makes no call for — including an ACTIVITY,
//! whose work is a worker's rather than a call. Only the first of those is a defect of the
//! DEFINITION, so the question this answers is the narrower one. WHICH service and which
//! action an integration ARN names is the published integration catalogue's fact and not
//! the language's, so a well-formed ARN naming an integration this emulator makes no call
//! for — or one Amazon Web Services publishes for no service at all — is created exactly as
//! before and reported at the state when the execution reaches it. What the language itself
//! fixes is the shape: the namespace, that the integration forms carry no region and no
//! account, the integration family's own segment, that an action is named, and that a
//! pattern written after the action is one of the patterns the language defines
//! ([`super::pattern_after_a_dot`]).

use super::*;

/// Whether `resource` names a `Task` state's work in one of the forms the language
/// defines for it.
///
/// The three forms, each read by the same reading the data plane uses for it:
///
/// * a FUNCTION invoked directly, whose ARN is a function of the Lambda namespace
///   ([`names_a_function`]);
/// * an ACTIVITY of this service, whose ARN carries this service's namespace and the
///   `activity` resource type ([`crate::state::ACTIVITY_RESOURCE`]) followed by the
///   activity's name;
/// * a SERVICE INTEGRATION, written in this service's namespace with no region and no
///   account: `<service>:<action>` for the optimized family and
///   `aws-sdk:<service>:<action>` for the AWS SDK one ([`AWS_SDK_SEGMENT`]), with an
///   optional `.<pattern>` after the action.
#[must_use]
pub fn names_a_task(resource: &str) -> bool {
    if names_a_function(resource).is_some() {
        return true;
    }
    let fields: Vec<&str> = resource.splitn(6, ':').collect();
    let ["arn", partition, namespace, region, account, rest] = fields.as_slice() else {
        return false;
    };
    if partition.is_empty() || *namespace != STATES_NAMESPACE {
        return false;
    }
    // An ACTIVITY is named by its resource type and a name. The name is a caller-chosen
    // one and the language puts no structure in it — a `.` in it is part of the name —
    // so what makes the form a task is that a name is there at all.
    if let Some(named) = rest
        .strip_prefix(crate::state::ACTIVITY_RESOURCE)
        .and_then(|named| named.strip_prefix(':'))
    {
        return !named.is_empty();
    }
    // An INTEGRATION is not a resource of an account in a Region: it names work this
    // service performs, so the language leaves both fields empty.
    if !region.is_empty() || !account.is_empty() {
        return false;
    }
    // An INTEGRATION names a service and, after it, the action called on that service —
    // the AWS SDK family naming the service after its own segment.
    let Some((first, tail)) = rest.split_once(':') else {
        return false;
    };
    let (service, action) = match first == AWS_SDK_SEGMENT {
        true => match tail.split_once(':') {
            Some(pair) => pair,
            None => return false,
        },
        false => (first, tail),
    };
    !service.is_empty() && !named_after_a_pattern(action).is_empty()
}

/// What is left of the `action` an integration ARN names once the integration PATTERN
/// written after it is dropped.
///
/// Text carrying a `.` followed by none of the patterns the language defines
/// ([`pattern_after_a_dot`]) names no action, so it answers the empty string — the same
/// answer the empty action itself gets, since neither names work to do.
fn named_after_a_pattern(named: &str) -> &str {
    let Some((named, pattern)) = named.split_once('.') else {
        return named;
    };
    match pattern_after_a_dot(pattern) {
        Some(_) => named,
        None => "",
    }
}
