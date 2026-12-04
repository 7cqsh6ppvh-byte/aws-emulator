// SPDX-License-Identifier: CC0-1.0

//! WHICH ARN member of this service is read as an ARN BEFORE the modelled constraints of
//! the request it sits in — and which is left to those constraints.
//!
//! # The rule
//!
//! The ARN reading that runs AHEAD of a request's modelled constraint walk is this
//! service's EXECUTION addressing, and only that: the value of the member an operation
//! names an EXECUTION by is read as an ARN before any bound of the request is reported, so
//! a value that is an ARN and is MALFORMED as one is the modelled `InvalidArn` whatever
//! bound the same value also falls outside of, and a value carrying no ARN at all is the
//! ARN it could not be read as. Every OTHER ARN member of this service is subject to the
//! constraint walk FIRST: a value of it outside a modelled bound is reported by that
//! bound, with the member it was measured on and the limit it broke, and its ARN is read
//! by the handler that serves the request once the walk has let it through.
//!
//! RECORDED, on both sides of that split. For an `executionArn`: an over-long value that
//! IS an ARN whose resource path names no execution is answered with the ARN diagnosis
//! rather than with its bound (`describe-state-machine-for-execution-arn-length-bound#task#9`),
//! and an EMPTY one — which carries no ARN and no text to measure either — is answered
//! `InvalidArn`, "Invalid Arn: 'Invalid ARN prefix: '", rather than with the clause about
//! the member's modelled minimum (`describe-execution-arn-length-bounds`). For the other
//! ARN members: a `mapRunArn`, a `stateMachineArn` and a `stateMachineVersionArn` left
//! EMPTY are each answered with the clause about that member's modelled minimum, and the
//! same three members carrying a value past their modelled maximum are answered with the
//! clause about that maximum (`describe-map-run-arn-length-bounds`,
//! `states-delete-state-machine-arn-length-bounds`,
//! `states-delete-state-machine-version-arn-length-bounds`).
//!
//! Within the execution member, what is screened is the ARN's SHAPE and nothing else: a
//! value carrying no `arn:` prefix has no ARN to diagnose, so a bound it breaks is the
//! whole answer, and the ARN's REGION stays the handler's own question — both of those
//! readings, and the empty value that is the one exception to the first, are stated once
//! in [`crate::state::states_arn_syntax`], where their recordings are cited.
//!
//! Every handler of this service reads its ARN member that way before it resolves anything
//! ([`crate::state::read_execution_arn`] and its siblings), so the only requests the rule
//! had to be stated for at the boundary are the ones that never reach a handler: the
//! centralized constraint walk refuses them where no handler has run. This module is that
//! one stage, applied to the execution member of the operation being served — read off
//! [`super::identity_authorization::ADDRESSED_BY`], the catalog of which member each
//! operation names its resource in, checked against the Smithy model by this crate's tests
//! — over the whole-ARN reading the handlers' own readers are built from, so the boundary
//! and the handler cannot judge one ARN differently.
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

/// The input member this service names an EXECUTION by, which is the one member whose ARN
/// is read ahead of the request's modelled constraints.
///
/// Source: the member every operation of this model that addresses an execution declares
/// it under — `DescribeExecution`, `DescribeStateMachineForExecution`,
/// `GetExecutionHistory`, `StopExecution`, `RedriveExecution` and `ListMapRuns`
/// (`smithy_query(query="operation",operation="DescribeExecution,DescribeStateMachineForExecution,GetExecutionHistory,StopExecution,RedriveExecution,ListMapRuns",model_path="services/service-com-amazonaws-sfn-awsstepfunctions/smithy-model/com-amazonaws-sfn-awsstepfunctions.json")`),
/// each of them `Arn`, `@length` 1..256. No other member of this model names an
/// execution, so this one name is the whole catalog of what the stage screens.
const EXECUTION_MEMBER: &str = "executionArn";

/// The ARN refusal `violations` earn, or `None` when none of them is about the member this
/// operation names an EXECUTION in — which is every refusal this stage leaves to
/// [`super::validation`] untouched, the refusals about this service's other ARN members
/// included.
pub(super) fn invalid_arn_refusal(operation: &str, violations: &[Violation]) -> Option<Refused> {
    let addressed = super::identity_authorization::addressed_by(operation);
    if !addressed.contains(&EXECUTION_MEMBER) {
        return None;
    }
    let value = violations
        .iter()
        // The whole path, not its last segment: the member is a TOP-LEVEL member of its
        // operation's input, and nothing nested under another member is this stage's
        // business.
        .find(|violation| violation.path == EXECUTION_MEMBER)?
        .value
        .as_deref()?;
    crate::state::states_arn_syntax(value).map(|message| Refused {
        code: INVALID_ARN_CODE.to_string(),
        message,
    })
}
