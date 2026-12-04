// SPDX-License-Identifier: CC0-1.0

//! The modelled `@pattern`s this signaling plane DECLARES and does not APPLY to a request.
//!
//! # The rule
//!
//! Recorded behaviour shows this service's request validator applying SOME of what the model
//! states about a member and not the rest, and both sides are visible on this surface:
//!
//! * A member's modelled `@pattern` is not applied. `SendAlexaOfferToMaster` answers 200 for
//!   a `MessagePayload` outside `^[a-zA-Z0-9+/=]+$`, and `GetIceServerConfig` issues
//!   credentials for a `ClientId` outside `^[a-zA-Z0-9_.-]+$`; while a `ChannelARN` that the
//!   modelled ARN expression does not admit is refused by the SERVICE — 400
//!   `InvalidArgumentException` with this plane's own sentence
//!   ([`crate::service::channel_refusal::INVALID_CHANNEL_ARN`]), which is the service's code
//!   speaking about a value it could not parse, not a validator reporting an expression. A
//!   character class is therefore a client-side hint here, on every member of either route.
//! * The modelled MAXIMUM of the one member this plane RELAYS —
//!   `SendAlexaOfferToMaster$MessagePayload`, the offer handed to the master peer — is not
//!   applied either: a payload longer than the modelled 10000 characters is recorded SERVED,
//!   200 with its answer. What bounds that member on the wire is the body the front door
//!   accepts, not the model's number. Nothing else about it is relaxed: its `@length`
//!   MINIMUM still refuses an empty payload, as it does for every other member.
//!
//! Everything else the model states is applied, and that is the half this module exists to
//! keep: the `@length` bounds of every member the service reads or names, an enumerated
//! type's value set, and a member the request omits. Those are answered as a body rejection
//! ([`crate::service::body_rejection`]) or in this service's own modelled wording.
//!
//! An expression a value has to satisfy for this plane to USE it is not weakened by any of
//! that: what the service's own code cannot parse, it refuses itself, in its own wording, and
//! a member relaxed here that reaches a handler is relayed or compared, never parsed.
//!
//! # WHY a decision in front of the framework's walk
//!
//! The walk that refuses a request is model-driven and runs inside the framework's own
//! deserialize -> validate -> handle -> serialize sequence, before any handler is reached, so
//! a handler cannot admit a value the walk rejects. The only layer that can is one in FRONT
//! of that sequence, which is what [`Relaxed`] is: a request whose violations are all
//! expressions this service does not apply is read, handled and serialized here — by the
//! same three steps, through the same protocol and the same operation — and every other
//! request is left to the framework's sequence untouched, where this service's own wording
//! answers it (`crate::service::EmulatedService::override_refusal`).
//!
//! Dropping the expressions from the generated input schema instead would not do: that
//! (`skip_validation` on a member) drops every constraint of the member named, so it would
//! drop the `@length` bounds this service DOES apply along with the `@pattern` it does not.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::smithy_server_runtime::{
    BoxFuture, DeserializableStruct, ErasedOperation, Operation, OperationContext,
    ServerHttpProtocol, Service, Violation, ViolationKind,
};

/// The member this plane RELAYS rather than reads, as the restJson1 boundary names it in a
/// violation path: the Alexa offer handed to the channel's master peer, whose modelled
/// maximum is not applied (see the module docs).
///
/// Matched case-insensitively, so a path spelled from the member name and one spelled from
/// its `jsonName` name the same member.
const RELAYED_PAYLOAD: &str = "messagePayload";

/// Whether `violation` is one this service does not apply: any member's modelled `@pattern`,
/// or the relayed payload's own modelled MAXIMUM.
///
/// Keyed on the CLASS of violation, and on the one member whose maximum goes unapplied — the
/// rule stated in the module docs. Nothing else is relaxed: that member's minimum, every
/// other member's bounds, an enumerated value set and a member the request omits all keep
/// their refusal.
#[must_use]
pub fn is_unapplied(violation: &Violation) -> bool {
    match violation.kind {
        ViolationKind::Pattern(_) => true,
        ViolationKind::MaxLength(_) => violation.path.eq_ignore_ascii_case(RELAYED_PAYLOAD),
        _ => false,
    }
}

/// The violations of one request this service DOES apply — everything [`is_unapplied`] does
/// not name.
///
/// What a refusal is worded over, so a refusal never states a requirement this service does
/// not apply.
#[must_use]
pub fn applied(violations: &[Violation]) -> Vec<Violation> {
    violations
        .iter()
        .filter(|violation| !is_unapplied(violation))
        .cloned()
        .collect()
}

/// One modelled operation of this service, served in front of the framework's constraint
/// walk.
///
/// Wraps the operation rather than replacing anything: a request the walk would refuse only
/// for a requirement this service does not apply ([`is_unapplied`]) is served by the
/// sequence below, and every other request is handed to the generated
/// [`ErasedOperation::run`], which owns deserialize -> validate -> handle -> serialize,
/// telemetry and every modelled error.
///
/// It DELEGATES [`Operation`] too — the same input, output, error, name, schemas, status and
/// `handle` — so the shared front door (`service_common::front_door`) can wrap it in turn
/// and read the violations off this operation's own input schema: the door answers a body it
/// refuses, and what it leaves alone reaches this layer.
pub struct Relaxed<O> {
    operation: O,
}

impl<O> Relaxed<O> {
    /// Wrap one operation, already constructed from the shared engine.
    pub fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O: Operation> Operation for Relaxed<O> {
    type Input = O::Input;
    type Output = O::Output;
    type Error = O::Error;

    const NAME: &'static str = O::NAME;
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = O::INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = O::OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = O::SUCCESS_STATUS;

    /// The wrapped operation's own handler: this layer decides WHICH requests reach a
    /// handler, never what one answers.
    fn handle(
        &self,
        input: Self::Input,
        ctx: &OperationContext<'_>,
    ) -> impl ::std::future::Future<Output = Result<Self::Output, Self::Error>> + Send {
        self.operation.handle(input, ctx)
    }
}

impl<O> ErasedOperation for Relaxed<O>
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
            // Decided in one call that reads, uses and drops the protocol: `&dyn
            // ErasedServiceDefinition` is not `Sync`, so holding it across an await below
            // would make this future non-`Send`.
            if only_unapplied::<O>(svc, req) {
                return served_past_the_walk(&self.operation, svc, req, ctx).await;
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// Whether every modelled constraint `req` breaks is one this service does not apply, and
/// there is at least one — the request the sequence below serves.
///
/// The violations come from the framework's OWN deserializer and constraint walk, collected
/// by the one shared helper (`service_common::validation::refusing_violations`), so this and
/// the walk that follows it cannot find a different set. A body no codec can read yields
/// none and so goes to the framework's sequence, which answers it in this service's
/// envelope.
fn only_unapplied<O: Operation>(svc: &dyn Service, req: &RtRequest) -> bool {
    let protocol = svc.definition().wire_protocol(req).protocol();
    let violations = ::service_common::validation::refusing_violations::<O>(protocol, req);
    // A walk that filled its collecting bound may have left a violation this service DOES
    // apply out of the set, so a request at the bound is not one this layer can read as
    // carrying nothing enforceable: it goes to the framework's sequence, which refuses it.
    if violations.is_empty() || violations.len() >= ::service_common::validation::MAX_VIOLATIONS {
        return false;
    }
    violations.iter().all(is_unapplied)
}

/// The protocol the modelled sequence of this service runs in: the service's own
/// [`Service::override_protocol`] when it states one, else the model-derived protocol the
/// request is served in.
///
/// The SAME choice the framework's own sequence makes, so a request served here and one
/// served by that sequence are read and answered by one codec — this endpoint states every
/// body member of a success document ([`crate::service::stated_output_members`]), and a
/// response written past the walk would otherwise state fewer.
fn protocol_of<'r>(svc: &'r dyn Service, req: &RtRequest) -> &'r dyn ServerHttpProtocol {
    svc.override_protocol()
        .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol())
}

/// Serve `req` HERE, past the constraint walk that would have refused it for an expression
/// this service does not apply.
///
/// The SAME sequence the framework's own runs — read the input through this service's
/// protocol, call the operation's `handle`, serialize its output or its modelled error — and
/// nothing else, so the behaviour answered is still the operation's own. A body no codec can
/// read names no values to judge and is left to the framework's own sequence.
async fn served_past_the_walk<O: Operation + ErasedOperation>(
    operation: &O,
    svc: &dyn Service,
    req: &RtRequest,
    ctx: &OperationContext<'_>,
) -> RtResponse {
    // The protocol is read, used and dropped inside each statement below, for the reason
    // [`Relaxed::run`] states.
    let read = {
        let protocol = protocol_of(svc, req);
        read_input::<O>(protocol, req)
    };
    let Some(input) = read else {
        return operation.run(svc, req, ctx).await;
    };
    let answered = operation.handle(input, ctx).await;
    let protocol = protocol_of(svc, req);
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
/// constraint walk would have refused for an expression this service does not apply.
fn read_input<O: Operation>(protocol: &dyn ServerHttpProtocol, req: &RtRequest) -> Option<O::Input> {
    let mut deserializer = protocol.deserialize_input(req, O::INPUT_SCHEMA).ok()?;
    let read = <O::Input as DeserializableStruct>::deserialize(&mut *deserializer);
    drop(deserializer);
    read.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation at `path` of class `kind`, as the walk builds one.
    fn violation(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: Some("a value".to_string()),
            sensitive: false,
        }
    }

    /// A character class, whichever member declares it, and the relayed payload's own
    /// maximum are the only unapplied requirements; every other requirement of every member
    /// is applied.
    #[test]
    fn a_character_class_and_the_relayed_payloads_maximum_are_the_unapplied_requirements() {
        let cases: Vec<(&str, Violation, bool)> = vec![
            (
                "the Alexa payload's character class",
                violation(
                    "messagePayload",
                    ViolationKind::Pattern("^[a-zA-Z0-9+/=]+$".to_string()),
                ),
                true,
            ),
            (
                "the offer sender's character class",
                violation(
                    "senderClientId",
                    ViolationKind::Pattern("^[a-zA-Z0-9_.-]+$".to_string()),
                ),
                true,
            ),
            (
                "the viewer's character class",
                violation(
                    "clientId",
                    ViolationKind::Pattern("^[a-zA-Z0-9_.-]+$".to_string()),
                ),
                true,
            ),
            (
                "the optional TURN username's character class",
                violation(
                    "username",
                    ViolationKind::Pattern("^[a-zA-Z0-9_.-]+$".to_string()),
                ),
                true,
            ),
            (
                "the channel ARN's own expression, which the service refuses itself",
                violation(
                    "channelARN",
                    ViolationKind::Pattern("^arn:aws:kinesisvideo:.+$".to_string()),
                ),
                true,
            ),
            (
                "the relayed payload past its modelled maximum",
                violation("messagePayload", ViolationKind::MaxLength(10_000)),
                true,
            ),
            (
                "an empty relayed payload",
                violation("messagePayload", ViolationKind::MinLength(1)),
                false,
            ),
            (
                "a client id past its modelled maximum",
                violation("senderClientId", ViolationKind::MaxLength(256)),
                false,
            ),
            (
                "an empty client id",
                violation("senderClientId", ViolationKind::MinLength(1)),
                false,
            ),
            (
                "a service outside the modelled enumeration",
                violation("service", ViolationKind::EnumValue(vec!["TURN".to_string()])),
                false,
            ),
            (
                "a payload the request omits, which is not a value of it at all",
                violation("messagePayload", ViolationKind::MissingRequiredMember),
                false,
            ),
        ];
        for (case, violation, expected) in &cases {
            let actual = is_unapplied(violation);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected is_unapplied == {expected}, got {actual}"
            );
        }

        // What a refusal is worded over: the violations this service applies, in the order
        // the walk found them.
        let all: Vec<Violation> = cases
            .iter()
            .map(|(_, violation, _)| violation.clone())
            .collect();
        let applied = applied(&all);
        let expected: Vec<&ViolationKind> = cases
            .iter()
            .filter(|(_, _, unapplied)| !unapplied)
            .map(|(_, violation, _)| &violation.kind)
            .collect();
        let actual: Vec<&ViolationKind> = applied.iter().map(|violation| &violation.kind).collect();
        assert_eq!(
            actual, expected,
            "expected the applied violations {expected:?}, got {actual:?}"
        );
    }
}
