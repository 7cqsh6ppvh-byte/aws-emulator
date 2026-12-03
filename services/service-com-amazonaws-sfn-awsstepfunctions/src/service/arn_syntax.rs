// SPDX-License-Identifier: CC0-1.0

//! WHEN an ARN member's syntax is judged: before the modelled constraints of the
//! request it sits in, not after them.
//!
//! # The rule
//!
//! A value an ARN member of this service carries is read as an ARN BEFORE the modelled
//! constraints of the request it sits in are reported — so long as there is an ARN to
//! read: a value that IS an ARN and is MALFORMED as one is the modelled `InvalidArn`,
//! whatever bound the same value also falls outside of. An `executionArn` that is both
//! longer than its modelled `@length` maximum and names no execution path is therefore
//! reported as the ARN defect — the diagnosis points at the resource path rather than at
//! the length — because the ARN screen is what the service runs first.
//!
//! A value carrying no ARN prefix at all is NOT screened: there is no ARN to diagnose, so
//! what is wrong with such a value is its own bound, and the constraint clause is the
//! whole answer ([`crate::state::states_arn_syntax`], where the recordings for both
//! readings are cited). Inside its bound it reaches the handler, whose own reader states
//! the prefix diagnosis.
//!
//! An EMPTY member is the one value with no bound left to report: it carries no ARN and
//! no text to measure either, so what the service states about it is the ARN it could not
//! read — the prefix diagnosis, over the value the request sent. RECORDED
//! (`describe-execution-arn-length-bounds` answers `executionArn: ""` with `InvalidArn`,
//! "Invalid Arn: 'Invalid ARN prefix: '", where an over-long value that is no ARN is
//! answered with the `@length` clause), and it is the same sentence the handlers' own
//! readers state for an empty ARN that reaches them ([`crate::state::states_arn_syntax`]),
//! so the boundary and the handler cannot judge one empty ARN differently.
//!
//! Every handler of this service already reads its ARN member that way before it
//! resolves anything ([`crate::state::read_execution_arn`] and its siblings), so the
//! only requests the rule was not stated for are the ones that never reach a handler:
//! the centralized constraint walk refuses them at the boundary, where no handler of
//! this service has run and the framework's own clause is all that is left. This module
//! is that one stage, applied to the member the operation ADDRESSES its resource by
//! ([`super::identity_authorization::ADDRESSED_BY`], the catalog of which member each
//! operation names its resource in, checked against the Smithy model by this crate's
//! tests), over the whole-ARN reading the handlers' own readers are built from
//! ([`crate::state::states_arn_syntax`]) — so the boundary and the handler cannot judge
//! one ARN differently, and no other member is read as an ARN of this service.
//!
//! The refusal it answers is the modelled `InvalidArn` (client, HTTP 400), reached
//! through the framework's refusal channel because the stage runs in front of the
//! operation that owns the error enum — the same way every other pre-handler refusal of
//! this service is worded ([`super::validation`]).

use ::smithy_server_runtime::{Refused, Violation};

/// The error code this stage refuses with: the modelled
/// `com.amazonaws.sfn#InvalidArn`, "The provided Amazon Resource Name (ARN) is not
/// valid", declared `@error("client")` with `@httpError(400)` by every operation of
/// this service that takes an ARN
/// (`smithy_query(query="operation",operation="DescribeStateMachineForExecution")`).
/// It is the code a client's catch block names for an ARN it got wrong, so the screen
/// answers that code and not the constraint walk's `ValidationException`.
const INVALID_ARN_CODE: &str = "InvalidArn";

/// The ARN refusal `violations` earn, or `None` when none of them is about a member
/// this operation names an ARN of this service in — which is every refusal this stage
/// leaves to [`super::validation`] untouched.
///
/// The FIRST such member decides, in the order the catalog states them, exactly as the
/// first component of one ARN decides its diagnosis: one defect is the whole answer,
/// because the ARN screen runs ahead of the constraint walk and the walk's other
/// clauses were therefore never reported.
pub(super) fn invalid_arn_refusal(operation: &str, violations: &[Violation]) -> Option<Refused> {
    let addressed = super::identity_authorization::addressed_by(operation);
    addressed.iter().find_map(|member| {
        let value = violations
            .iter()
            // The whole path, not its last segment: every member of this catalog is a
            // TOP-LEVEL member of its operation's input, and nothing nested under
            // another member is this stage's business.
            .find(|violation| violation.path == *member)?
            .value
            .as_deref()?;
        crate::state::states_arn_syntax(value).map(|message| Refused {
            code: INVALID_ARN_CODE.to_string(),
            message,
        })
    })
}
