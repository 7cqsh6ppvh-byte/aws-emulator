// SPDX-License-Identifier: CC0-1.0

//! The sentences this service refuses a request with.
//!
//! An error's HTTP status and code come from the model; its MESSAGE does not, so each
//! sentence AppFlow words is stated ONCE here and built by whichever operation raises it.
//! That is what keeps two operations refusing the same thing from wording it differently
//! — the flow a read cannot find and the flow a run cannot find are the same absence, and
//! say so with the same sentence.
//!
//! The same goes for a reason an operation reports INSIDE a successful answer rather than
//! raising — the per-run context a cancellation carries for a run it could not cancel
//! ([`no_record_for_execution`], [`execution_not_in_progress`]): it is a sentence this
//! service words for one class of failure, so it is stated here with the rest of them.
//!
//! Every sentence below is FIXED text plus the values the request and the store supply:
//! the flow name a request named, never anything about one particular call.

/// How AppFlow opens the message of a request it refuses as a conflict with the state the
/// named resource is in.
///
/// Shared by every [`crate::ops::types::ConflictException`] whose message states WHICH
/// conflict it is, so the opening cannot drift between them. The one conflict that is not
/// about a resource's state — two runs of one flow racing
/// ([`CONCURRENT_RUN_CONFLICT`]) — states the race itself and carries no resource at all.
const CONFLICT_OPENING: &str = "Conflict executing request: ";

/// One conflict message: [`CONFLICT_OPENING`] followed by the conflict this request is in.
///
/// The ONE place the opening is written, so an operation that states a conflict of its own —
/// a second connector profile of one name
/// ([`super::connector_profile_name_already_exists`]) — cannot open it differently from the
/// sentences below.
pub fn conflict(detail: &str) -> String {
    format!("{CONFLICT_OPENING}{detail}")
}

/// The message of the `ResourceNotFoundException` every operation that ADDRESSES a flow by
/// name answers when the account holds no such flow.
///
/// One sentence for the whole class: a flow that was never created, and one a `DeleteFlow`
/// has taken away, are the same absence to the caller, so `DescribeFlow`, `StartFlow`,
/// `StopFlow`, `UpdateFlow`, `DeleteFlow` and `DescribeFlowExecutionRecords` all state it
/// this way. The flow name is the only variable part and is taken verbatim from the
/// request, at the END of the sentence, which is where a client parsing it out looks.
///
/// `CancelFlowExecutions` is the one operation that words the same absence differently —
/// AppFlow states the DEFINITION it failed to find there ([`no_flow_definition`]).
pub fn no_such_flow(flow_name: &str) -> String {
    format!("There is no flow with the name {flow_name}")
}

/// The message of the `ResourceNotFoundException` `CancelFlowExecutions` answers when the
/// account holds no flow of the name whose runs it was asked to cancel.
///
/// A per-operation sentence, not a second wording of [`no_such_flow`]: AppFlow states this
/// absence as the flow DEFINITION it looked the name up in. Fixed text plus the flow name,
/// taken verbatim from the request and placed at the END of the sentence, after the colon,
/// which is where a client parsing it out looks.
pub fn no_flow_definition(flow_name: &str) -> String {
    format!("No Flow Definition with flow name found: {flow_name}")
}

/// The sentence a `CancelFlowExecutions` reports beside a run id the named flow has no run
/// for, in the per-run context its answer carries
/// ([`super::NamedRunCancellation::to_invalid_execution`]).
///
/// Fixed text plus the run id, taken verbatim from the request's `executionIds` and placed at
/// the END of the sentence, after the colon, which is where a client parsing it out looks —
/// the same way [`no_flow_definition`] states the flow name this operation looked for. It is
/// not a refusal of the request: the id comes back inside a 200 answer.
pub fn no_record_for_execution(execution_id: &str) -> String {
    format!("No record found for ExecutionId: {execution_id}")
}

/// The sentence a `CancelFlowExecutions` reports beside a run of the named flow that had
/// already reached a terminal status, so there was nothing left to cancel — a run is
/// cancellable "only when the run is in progress"
/// (`smithy_query(query="doc", shape="CancelFlowExecutions")`).
///
/// Fixed text plus the two variable parts: the run id the request named and the status the
/// store holds for that run.
pub fn execution_not_in_progress(execution_id: &str, execution_status: &str) -> String {
    format!("Flow Execution {execution_id} is not in progress: {execution_status}")
}

/// The message of the `ValidationException` a `CancelFlowExecutions` is refused with when it
/// names more runs than this emulator classifies in one request
/// ([`super::MAX_NAMED_EXECUTIONS_PER_CANCELLATION`]).
///
/// The ceiling and the count the request named are the variable parts: the first is this
/// emulator's own, the second comes from the request. It stays inside the character class
/// `ErrorMessage` declares (`smithy_query(query="shape", shape="ErrorMessage")` — no colon,
/// comma or apostrophe).
pub fn too_many_named_executions(named: usize, ceiling: usize) -> String {
    format!(
        "At most {ceiling} flow executions may be cancelled in one request but {named} were \
         named"
    )
}

/// The message of the `ValidationException` a request carrying a value AppFlow does not accept
/// for one member is refused with: the rejected value and the member it was stated under.
///
/// AppFlow words this class of refusal one way whatever the member and whatever it was about the
/// value that failed — fixed text around the two variable parts, both of which come from the
/// request: the value VERBATIM, so a client parsing the sentence reads back exactly what it sent,
/// and the member's name as the wire spells it, so the client knows which input to correct.
///
/// Raised by the configuration reading in [`super::unacceptable_connector_profile_url`], which is
/// the one thing that decides WHICH values are refused this way.
pub fn invalid_input_for_member(value: &str, member: &str) -> String {
    format!("Invalid inputs: {value} has an invalid character for {member}")
}

/// The message of the `ResourceNotFoundException` a FLOW DEFINITION naming a connector
/// profile the account does not hold is refused with — a `CreateFlow` or an `UpdateFlow`
/// whose source or destination configuration REFERENCES a profile that is not there.
///
/// The profile name is the only variable part and comes from the request, and the sentence
/// closes with a period.
///
/// Not the sentence a connector-profile operation ADDRESSED to a missing profile states:
/// AppFlow words that absence with a colon after the resource kind and no terminating
/// period ([`no_such_connector_profile_addressed`]), so the two are stated separately
/// rather than one formatter serving both.
pub fn no_such_connector_profile_in_definition(connector_profile_name: &str) -> String {
    format!("Connector Profile with name {connector_profile_name} does not exist.")
}

/// The message of the `ResourceNotFoundException` a connector-profile operation ADDRESSED
/// to a profile the account does not hold is refused with — the profile itself is what the
/// request names, rather than a flow definition that references it.
///
/// The profile name is the only variable part and is taken verbatim from the request, after
/// the colon that follows the resource kind; the sentence has no terminating period. That
/// is how AppFlow words the absence of a profile a request addressed directly, and it is
/// why this is not [`no_such_connector_profile_in_definition`].
pub fn no_such_connector_profile_addressed(connector_profile_name: &str) -> String {
    format!("Connector Profile with name: {connector_profile_name} does not exist")
}

/// The message of the `ResourceNotFoundException` an `UpdateConnectorProfile` addressing a
/// connector profile the account does not hold is refused with.
///
/// AppFlow words THAT absence generically: the sentence is fixed from end to end and interpolates
/// nothing at all — not the name the request addressed, not the configuration it carried — so an
/// update's refusal echoes none of the request back. Which is why it is not
/// [`no_such_connector_profile_addressed`], the sentence a `DeleteConnectorProfile` states the
/// same absence with.
pub const DESIRED_RESOURCE_ABSENT: &str = "The desired resource does not exist.";

/// The message of the `ConflictException` a `CreateFlow` is refused with when the account
/// already holds a flow of that name — "a flow with the given name already exists within
/// the account" (`smithy_query(query="shape", shape="ConflictException")`).
///
/// The flow name is the only variable part and is taken verbatim from the request.
pub fn flow_name_already_exists(flow_name: &str) -> String {
    format!("{CONFLICT_OPENING}Flow with name {flow_name} already exists.")
}

/// The message of the `ConflictException` an unforced `DeleteFlow` is refused with while
/// the flow is active, naming the two ways the caller can proceed: ask for the delete to
/// be forced, or deactivate the flow first.
pub fn flow_is_active(flow_name: &str) -> String {
    format!(
        "{CONFLICT_OPENING}Flow is in active state, please set forceDelete to true or \
         deactivate the flow: {flow_name}"
    )
}

/// The message of the `ConflictException` a `StopFlow` is refused with when there is no
/// armed trigger left to deactivate — a flow that runs only on demand, or one whose
/// trigger is already disarmed.
pub fn flow_already_deactivated(flow_name: &str) -> String {
    format!("{CONFLICT_OPENING}Flow is already deactivated: {flow_name}")
}

/// The message of the `ConflictException` a `StartFlow` is refused with when the flow's
/// trigger is already armed, so there is nothing left for the call to activate.
pub fn flow_already_activated(flow_name: &str) -> String {
    format!("{CONFLICT_OPENING}Flow is already activated: {flow_name}")
}

/// The message of the `ConflictException` the LOSER of two concurrent `StartFlow` calls on
/// one flow is refused with: the conflict is between the two calls rather than with the
/// state of a resource, so the sentence names neither the flow nor the run that won — it
/// has no variable part at all.
pub const CONCURRENT_RUN_CONFLICT: &str = "Conflicts detected while executing request";
