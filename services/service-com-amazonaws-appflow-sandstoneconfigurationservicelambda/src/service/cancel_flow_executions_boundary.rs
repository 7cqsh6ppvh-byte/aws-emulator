// SPDX-License-Identifier: CC0-1.0

//! How a `CancelFlowExecutions` request is judged BEFORE its handler runs: the one
//! operation of this service whose answer to a value it cannot use is data rather than a
//! refusal.
//!
//! # The rule
//!
//! What this operation refuses is decided by the STORE, not by the shape of the values the
//! request carries:
//!
//! * the flow name is RESOLVED — a name the account holds no flow for is the modelled
//!   `ResourceNotFoundException` (404), whatever that name looks like, so a name no
//!   `FlowName` could match is looked up and not found rather than refused at the boundary;
//! * each run id is CLASSIFIED — "the runs the request named that the flow could not cancel
//!   come back in `invalidExecutions`"
//!   (`smithy_query(query="doc", shape="CancelFlowExecutions")`), so a run id this flow has
//!   no run of is reported back in the answer, however many ids were named and whatever
//!   they look like.
//!
//! The requirements this operation's input declares on those VALUES (`flowName`'s
//! `@length`/`@pattern`, `executionIds`' own `@length` and each `ExecutionId`'s
//! `@length`/`@pattern`) are therefore not applied on the wire: a request that breaks one of
//! them is served, and the answer is the lookup's or the classification's. Nothing else is
//! relaxed — the same requirements on the same shapes keep their refusals on every other
//! operation of this service, where a `DescribeFlow`, a `StartFlow` or a `DeleteFlow` naming
//! a flow outside `FlowName`'s pattern is still refused in the framework's constraint
//! envelope, which is why this judgement is attached to ONE operation.
//!
//! What IS refused ahead of the handler is a body that does not CARRY the required member:
//! there is then no name to resolve. AppFlow's REST front door answers that itself, ahead of
//! the code that owns the modelled errors — HTTP 400 with the front door's own error code
//! ([`::service_common::front_door::BAD_REQUEST_EXCEPTION`], which this service's model does
//! not declare) and a sentence that names the MEMBER and no value
//! ([`missing_in_request_body`]) — rather than in the modelled `ValidationException` the
//! framework's walk would word. A member the body OMITS and one it sends EMPTY are one and
//! the same to that door: each is a request that carries no value
//! for it ([`CARRIES_NO_FLOW_NAME`]). A member sent as JSON `null` is not one of them: such
//! a body does not READ as this input at all, so the codec refuses it in the framework's own
//! envelope, which is the conservative reading of evidence that covers the omitted member.
//!
//! # Why a layer in front of the framework's sequence
//!
//! The walk that refuses a request for a modelled constraint is model-driven and runs inside
//! the framework's own deserialize -> validate -> handle -> serialize sequence, before any
//! handler is reached, so a handler cannot admit a value the walk rejects; and the service's
//! own [`smithy_server_runtime::Service::override_refusal`] seam is handed the violations
//! ALONE — no operation, no request — so it can neither tell this operation's violations from
//! another's nor change the status the protocol gives a constraint refusal. A wrapper around
//! ONE operation has the operation, the request and the whole response, which is what both
//! halves above need. A request this wrapper neither refuses nor serves is handed to the
//! generated [`ErasedOperation::run`], which owns the framework's sequence, its telemetry
//! and every modelled error.
//!
//! The violations come from the framework's own machinery (the protocol's deserializer and
//! its constraint walk over the built input, reached through the one shared collecting
//! helper `service_common::validation::refusing_violations`), so this layer cannot find a
//! different set from the walk that follows it. The cost is that a request it does not
//! refuse is read twice, bounded by the body limits the framework already enforces.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema_server::{Violation, ViolationKind};
use ::service_common::front_door::{binds_to_body, worded_rejection, BAD_REQUEST_EXCEPTION};
use ::service_common::validation::refusing_violations;
use ::smithy_server_runtime::{
    BoxFuture, DeserializableStruct, ErasedOperation, Operation, OperationContext,
    OperationRoutingTable, Refused, ServerHttpProtocol, Service,
};
use std::sync::Arc;

use crate::ops::cancel_flow_executions::CancelFlowExecutions;
use crate::ops::types::CancelFlowExecutionsInput;

/// Which required member of a `CancelFlowExecutions` body the request carries no value for,
/// or `None` when it carries one.
///
/// The door in front of this operation asks whether the body CARRIES the member, not whether
/// the member is present: a `flowName` sent as the empty string names no flow to resolve,
/// exactly as one the body omits does, so both are the one refusal
/// (see the module docs). An absent member never reaches here — the codec reports
/// it as a violation first — so this is the empty half of the same question.
const CARRIES_NO_FLOW_NAME: fn(&CancelFlowExecutionsInput) -> Option<&'static str> =
    |input| input.flow_name.is_empty().then_some(FLOW_NAME);

/// The member name the front door's sentence states, and the path a violation of it carries:
/// the member's own name, as `aws_smithy_schema_server::constraints::path` spells a
/// top-level member.
const FLOW_NAME: &str = "flowName";

/// The sentence AppFlow's front door states for a request body that carries no value for
/// `member`.
///
/// Wholly FIXED apart from the member's own name: it names the member the body has to carry
/// and quotes no value, so nothing of the request reaches the caller but the member name the
/// model already publishes.
pub(super) fn missing_in_request_body(member: &str) -> String {
    format!("Missing {member} in request body")
}

/// The operations of this service served through [`PastTheValueChecks`], keyed by the
/// routing key the protocol resolves — the key the generated table is keyed by, read off the
/// operation itself so it cannot be spelled by hand.
///
/// Exactly one: the rule this module states is `CancelFlowExecutions`'s (see the module
/// docs), so every other operation resolves through the generated table untouched.
pub(super) fn judged_operations<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    table.add_operation(
        <CancelFlowExecutions<Eng> as Operation>::NAME,
        Box::new(PastTheValueChecks::new(
            CancelFlowExecutions::new(Arc::clone(engine)),
            CARRIES_NO_FLOW_NAME,
        )),
    );
    table
}

/// Whether `violation` is one of the requirements this operation does not apply on the wire:
/// any requirement on a VALUE the request carried.
///
/// Keyed on the CLASS of violation alone — everything the constraint walk can report except
/// a member the request carries no value for — because that is the whole of what the store
/// decides instead (see the module docs): a value outside a declared bound is resolved or
/// classified, while a member with no value names nothing to resolve.
fn decided_by_the_store(violation: &Violation) -> bool {
    !matches!(violation.kind, ViolationKind::MissingRequiredMember)
}

/// What this layer decided about one request, before anything is awaited.
///
/// Its own type rather than an `Option`, because there are THREE outcomes and only one of
/// them is an answer this layer built.
enum Judgement<I> {
    /// Refused here, in the words AppFlow's front door states a body that carries no value
    /// for a required member in. BOXED, because a response is far larger than the decision
    /// that carries nothing at all.
    Refused(Box<RtResponse>),
    /// Left to the framework's own deserialize -> validate -> handle -> serialize sequence,
    /// which is every ordinary request.
    TheFrameworksSequence,
    /// Served here, past the constraint walk: everything the walk found is a requirement
    /// this operation does not apply ([`decided_by_the_store`]). Carries the input already
    /// read, so the request is not read a third time.
    ServedPastTheWalk(Box<I>),
}

/// Serves one modelled operation whose answer to a value it cannot use is data rather than a
/// refusal: the requirements its input declares on those values are not applied ahead of its
/// handler, and a body that carries no value for a required member is refused in the front
/// door's words (see the module docs).
struct PastTheValueChecks<O: Operation> {
    operation: O,
    /// Which required member of a body that READ this operation's input carries no value,
    /// for the empty half of the front door's question ([`CARRIES_NO_FLOW_NAME`]).
    carries_no_value_for: fn(&O::Input) -> Option<&'static str>,
}

impl<O: Operation> PastTheValueChecks<O> {
    /// Wrap one operation, already constructed from the shared engine.
    fn new(operation: O, carries_no_value_for: fn(&O::Input) -> Option<&'static str>) -> Self {
        Self {
            operation,
            carries_no_value_for,
        }
    }

    /// How `req` is served: refused in the front door's words, handed to the framework's
    /// sequence, or served past the walk.
    ///
    /// A request the codec cannot read at all yields no violation and so falls through to the
    /// framework's sequence, which answers it in this service's own envelope.
    ///
    /// The protocol is read, used and dropped inside this one function, so nothing borrowed
    /// from the service definition is held across the caller's await: `&dyn
    /// ErasedServiceDefinition` is not `Sync`.
    fn judged(&self, svc: &dyn Service, req: &RtRequest) -> Judgement<O::Input> {
        let protocol = svc.definition().protocol();
        let violations: Vec<Violation> = refusing_violations::<O>(protocol, req);
        // A required BODY member the request carries no value for is the front door's
        // refusal, and it comes first: the body is what that door stands in front of. Which
        // members travel in the body is read off this operation's own input schema, through
        // the shared rule, so a member bound to the URI is left to the layers behind the
        // door.
        let absent = violations.iter().find(|violation| {
            !decided_by_the_store(violation) && binds_to_body(O::INPUT_SCHEMA, &violation.path)
        });
        if let Some(absent) = absent {
            return Judgement::Refused(Box::new(self.front_door(svc, req, &absent.path)));
        }
        let Some(input) = read_input::<O>(protocol, req) else {
            // A body no codec can read names no values to judge: the framework's sequence
            // answers it in this service's own envelope.
            return Judgement::TheFrameworksSequence;
        };
        if let Some(member) = (self.carries_no_value_for)(&input) {
            return Judgement::Refused(Box::new(self.front_door(svc, req, member)));
        }
        if violations.is_empty() {
            Judgement::TheFrameworksSequence
        } else {
            Judgement::ServedPastTheWalk(Box::new(input))
        }
    }

    /// The front door's answer to a body that carries no value for `member`.
    ///
    /// The envelope and the status stay the framework's, through the shared renderer every
    /// service that words its own pre-handler refusal answers from: a refusal of a body is a
    /// 400 in every protocol. Only the code and the sentence are the front door's.
    fn front_door(&self, svc: &dyn Service, req: &RtRequest, member: &str) -> RtResponse {
        let chosen = Refused {
            code: BAD_REQUEST_EXCEPTION.to_string(),
            message: missing_in_request_body(member),
        };
        let stated = vec![Violation {
            path: member.to_string(),
            kind: ViolationKind::MissingRequiredMember,
            value: None,
            sensitive: false,
        }];
        worded_rejection(svc, req, stated, chosen)
    }
}

impl<O> ErasedOperation for PastTheValueChecks<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            match self.judged(svc, req) {
                Judgement::Refused(refused) => *refused,
                Judgement::TheFrameworksSequence => self.operation.run(svc, req, ctx).await,
                Judgement::ServedPastTheWalk(input) => {
                    served_past_the_walk(&self.operation, svc, req, *input, ctx).await
                }
            }
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// Serve `input` HERE, past the constraint walk that would have refused it for a requirement
/// this operation does not apply.
///
/// The SAME sequence the framework's own runs — call the operation's `handle` on the input
/// already read, serialize its output or its modelled error — and nothing else, so the
/// behaviour answered is still the operation's own.
async fn served_past_the_walk<O: Operation + ErasedOperation>(
    operation: &O,
    svc: &dyn Service,
    req: &RtRequest,
    input: O::Input,
    ctx: &OperationContext<'_>,
) -> RtResponse {
    let answered = operation.handle(input, ctx).await;
    // The protocol is read, used and dropped after the await, for the reason
    // [`PastTheValueChecks::judged`] states.
    let protocol = svc.definition().protocol();
    match answered {
        Ok(output) => protocol
            .serialize_output(&output, O::OUTPUT_SCHEMA, O::NAME, O::SUCCESS_STATUS)
            .unwrap_or_else(|error| svc.definition().framework_error_response(error, req)),
        // The modelled error through the shared renderer, so a failure answered here and the
        // same failure answered from the framework's sequence are one response.
        Err(error) => ::service_common::event_stream::error_response(protocol, &error),
    }
}

/// `req` read into `O`'s input shape through the service's own protocol, or `None` when it
/// does not READ as that input at all.
///
/// Deliberately NOT validated: the whole point of this module is to serve a request the
/// constraint walk would have refused for a requirement this operation does not apply.
fn read_input<O: Operation>(protocol: &dyn ServerHttpProtocol, req: &RtRequest) -> Option<O::Input> {
    let mut deserializer = protocol.deserialize_input(req, O::INPUT_SCHEMA).ok()?;
    let read = <O::Input as DeserializableStruct>::deserialize(&mut *deserializer);
    drop(deserializer);
    read.ok()
}

#[cfg(test)]
mod tests {
    use super::{
        decided_by_the_store, missing_in_request_body, CancelFlowExecutionsInput,
        CARRIES_NO_FLOW_NAME,
    };
    use ::aws_smithy_schema_server::{Violation, ViolationKind};

    /// One violation at `path` of class `kind`, as the walk builds one.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some("submitted".to_string()),
            sensitive: false,
        }
    }

    /// Every class of violation the walk can report about a VALUE is one this operation
    /// leaves to the store; a member the body carries no value for is not.
    #[test]
    fn only_a_member_with_no_value_is_still_refused() {
        let cases: Vec<(&str, Violation, bool)> = vec![
            (
                "a flow name outside its pattern",
                violation(
                    "flowName",
                    ViolationKind::Pattern(r"^[a-zA-Z0-9][\w!@#.-]+$".to_string()),
                ),
                true,
            ),
            (
                "a flow name over its maximum length",
                violation("flowName", ViolationKind::MaxLength(256)),
                true,
            ),
            (
                "more run ids than the list admits",
                violation("executionIds", ViolationKind::MaxLength(100)),
                true,
            ),
            (
                "a run id outside its pattern",
                violation(
                    "executionIds.1.member",
                    ViolationKind::Pattern(r"^\S+$".to_string()),
                ),
                true,
            ),
            (
                "a run id over its maximum length",
                violation("executionIds.1.member", ViolationKind::MaxLength(256)),
                true,
            ),
            (
                "no flow name at all",
                violation("flowName", ViolationKind::MissingRequiredMember),
                false,
            ),
        ];

        for (case, violation, expected) in &cases {
            let actual = decided_by_the_store(violation);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected decided_by_the_store == {expected}, got {actual}"
            );
        }
    }

    /// The front door's question is whether the body CARRIES a flow name: an empty one does
    /// not, and every name that is not empty does — whatever it looks like.
    #[test]
    fn an_empty_flow_name_carries_no_value() {
        for (case, flow_name, expected) in [
            ("an empty name", "", Some("flowName")),
            ("a name of one character", "a", None),
            ("a name outside the published pattern", "-leading", None),
            ("a name carrying a space", "two words", None),
            ("an ordinary name", "orders-flow", None),
        ] {
            let input = CancelFlowExecutionsInput {
                flow_name: flow_name.to_string(),
                execution_ids: None,
            };
            let actual = CARRIES_NO_FLOW_NAME(&input);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The front door's sentence names the member and nothing else, for whichever member the
    /// body carried no value for.
    #[test]
    fn the_front_doors_sentence_names_the_member() {
        for member in ["flowName", "connectorProfileName", "executionIds"] {
            let stated = missing_in_request_body(member);
            assert_eq!(
                stated,
                format!("Missing {member} in request body"),
                "case {member:?}: expected the front door's sentence, got {stated:?}"
            );
        }
    }
}
