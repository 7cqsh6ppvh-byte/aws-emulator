// SPDX-License-Identifier: CC0-1.0

//! How this service states the framework's boundary refusal of a request.
//!
//! The words are NOT written here. `service_common::validation_message` is the
//! cross-service home for them — the envelope, the member paths, the requirements, the
//! unanchored `@pattern` expression and the schema layer's property-count finding — and
//! this module only makes the two choices that belong to a service: WHICH of those
//! renderings this service's recordings show, and in which order they are asked.
//!
//! The dialect those recordings show:
//!
//! * a MAP carrying more entries than its modelled maximum is a refusal of the request's
//!   SHAPE against the schema, stated as that layer's property-count finding and asked
//!   FIRST, because the members of a request whose shape that layer already refuses are
//!   never reported;
//! * every clause of the per-member envelope states the member path and the requirement
//!   broken and NO submitted value — whichever member and whichever constraint class — so
//!   the decision is made about the violation rather than about a set of member paths. A
//!   member that was not there at all has no value to withhold and keeps the `null` the
//!   framework states an absent member with.
//!
//! Nothing here is keyed to an operation or to a submitted value, so one rule covers every
//! constrained member of every operation of this service; the `@pattern`s this service has
//! to apply ITSELF (`crate::state::refuse_pattern_violations`) are worded through the
//! same renderings, over the same envelope around EVERY violation of the request, so a
//! constraint the walk applies and one a handler applies read alike.
//!
//! # The SHAPE such a refusal is carried in
//!
//! Reading alike is about the whole answer and not only about its prose: the model marks
//! both `ValidationException$message` and `ValidationException$reason` `@required` and
//! gives the shape a `fieldList` of the members at fault
//! (`smithy_query(query="shape",shape="ValidationException")`), so every instance of that
//! shape this service answers carries the reason, and names each member it blames.
//! [`smithy_server_runtime::Refused`] — the seam [`refused`] returns, which the
//! framework's pre-dispatch renderer writes `{"__type":…,"message":…}` from — is a code
//! and a message: it cannot carry either member.
//!
//! [`ModelledValidation`] closes that gap. Every modelled operation is served through it,
//! and a request it finds refusable is answered in the modelled `ValidationException`
//! instead — the same `message` [`refused`] states, plus the modelled members built from
//! the same violations ([`boundary_exception`]). The violations come from the tree's
//! shared collector ([`service_common::validation::refusing_violations`], which drives the
//! protocol's own deserializer and the framework's `constraints::validate` over the built
//! input), so this front cannot refuse a different set of requests than the walk behind
//! it — only state them in the modelled shape. [`refused`] stays as the second line of
//! defence for a refusal this front declines (one whose request names no modelled
//! operation).

use std::collections::HashMap;
use std::marker::PhantomData;

use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, Refusal, Refused, ServerHttpProtocol,
    Service, Violation, ViolationKind,
};

use crate::ops::types::{ValidationException, ValidationExceptionField};

/// `ValidationException`'s modelled `@httpError`, restated here because
/// [`ModelledValidation`] serializes the error itself rather than returning it through an
/// operation's error channel (`smithy_query(query="shape",shape="ValidationException")`).
const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// How this service states `refusal`, or `None` to keep the framework's own wording.
///
/// `None` covers both what this service does not reword (an authentication refusal is not
/// an input-constraint failure, and its code and status are not this service's to change)
/// and a refusal with nothing to state.
pub(crate) fn refused(refusal: &Refusal) -> Option<Refused> {
    if let Some(refused) = service_common::validation_message::property_count_refusal(refusal) {
        return Some(refused);
    }
    service_common::validation_message::aws_validation_refusal_withholding_violations(
        refusal,
        |violation| violation.value.is_some() || violation.sensitive,
    )
}

/// The modelled `ValidationException` for `violations`, or `None` when there is nothing to
/// state (no violation at all).
///
/// The `message` is the one [`refused`] states, so the prose of a boundary refusal is
/// unchanged by being carried in the modelled shape and still has its single home in the
/// cross-service renderings. What the shape adds is what the model declares and that seam
/// cannot carry: the `@required` `reason`, and one `fieldList` entry per blamed member.
///
/// Both are built from the SAME violations the message is built from, in their own order
/// and under the same ceiling, so a caller reading the list and a caller reading the
/// sentence are told about the same members — and each entry states the member path and
/// the requirement broken, exactly as the hand-applied `@pattern` refusals this service
/// builds itself do (`crate::state::refuse_pattern_violations`).
pub(crate) fn boundary_exception(violations: &[Violation]) -> Option<ValidationException> {
    let stated = refused(&Refusal::Invalid(violations.to_vec()))?;
    Some(ValidationException {
        message: stated.message,
        // Every violation the framework collects is a value of a named input member outside
        // the constraints that member's shape declares, which is the field reason of the
        // two `ValidationExceptionReason` carries — the same value every refusal this
        // crate's handlers build states.
        reason: crate::state::VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(
            violations
                .iter()
                .take(service_common::validation::MAX_VIOLATIONS)
                .map(blamed_field)
                .collect(),
        ),
    })
}

/// The `fieldList` entry one violation contributes: the member path the framework spells
/// it at, and the requirement half of that violation's own clause.
///
/// A `@pattern` requirement advertises the expression the way this service's messages
/// advertise it — without the whole-value anchors
/// ([`service_common::validation::unanchored`]) — so the entry and the clause about one
/// member cannot read differently.
fn blamed_field(violation: &Violation) -> ValidationExceptionField {
    let stated = match &violation.kind {
        ViolationKind::Pattern(expression) => {
            ViolationKind::Pattern(service_common::validation::unanchored(expression))
        }
        other => other.clone(),
    };
    ValidationExceptionField {
        name: violation.path.clone(),
        message: service_common::validation_message::requirement(stated),
    }
}

/// One [`ModelledValidation`] per operation this service's model binds, keyed by the
/// routing key the model names that operation by.
///
/// Generic over the ENGINE alone: each operation type is named here, and the key is read
/// off its own `impl Operation` rather than typed out, so an operation cannot be registered
/// under a key the router will not resolve. Every modelled operation is listed, because a
/// request's input constraints are a shape fact: which operation a refused request happened
/// to name changes nothing about how the refusal is stated.
pub(crate) fn boundary_front<Eng: Send + Sync + 'static>(
) -> HashMap<&'static str, Box<dyn ErasedOperation>> {
    let mut front: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
    register::<crate::ops::activate_email_contact::ActivateEmailContact<Eng>>(&mut front);
    register::<crate::ops::create_email_contact::CreateEmailContact<Eng>>(&mut front);
    register::<crate::ops::delete_email_contact::DeleteEmailContact<Eng>>(&mut front);
    register::<crate::ops::get_email_contact::GetEmailContact<Eng>>(&mut front);
    register::<crate::ops::list_email_contacts::ListEmailContacts<Eng>>(&mut front);
    register::<crate::ops::list_tags_for_resource::ListTagsForResource<Eng>>(&mut front);
    register::<crate::ops::send_activation_code::SendActivationCode<Eng>>(&mut front);
    register::<crate::ops::tag_resource::TagResource<Eng>>(&mut front);
    register::<crate::ops::untag_resource::UntagResource<Eng>>(&mut front);
    front
}

/// Register one operation's modelled-refusal front under the key the model names that
/// operation by.
fn register<Op: Operation>(front: &mut HashMap<&'static str, Box<dyn ErasedOperation>>) {
    front.insert(Op::NAME, Box::new(ModelledValidation::<Op>(PhantomData)));
}

/// One modelled operation, served so that a request refused BEFORE its handler runs is
/// answered in this service's modelled `ValidationException` — the `reason` the model
/// marks `@required` and the `fieldList` of blamed members included — rather than in the
/// framework's refusal body, which carries an error code and a message and nothing else.
///
/// Zero-sized: it holds no engine and no operation instance. It carries the operation TYPE,
/// which is all it needs — the input shape to read the request into and the input `Schema`
/// to read it against — and hands a request the model accepts to the one operation instance
/// the generated routing table built from the shared engine, so there is no second instance
/// of any operation and no second store.
///
/// A request this front does not refuse is READ TWICE, once here and once in the operation's
/// own sequence, because the framework hands no already-built input to an operation. That
/// cost is bounded by the body limits the transport already enforces, and it is what buys
/// the refusal the shape only the handler side could otherwise have.
pub(crate) struct ModelledValidation<Op>(PhantomData<fn() -> Op>);

impl<Op: Operation> ErasedOperation for ModelledValidation<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The protocol is read, used and dropped inside this one block:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let answered = {
                // The protocol the dispatch sequence itself would run: this service's own
                // ([`Service::override_protocol`]) when it serves one, else the
                // model-derived protocol the request arrived in — so the refusal is read
                // and written in the one codec the request is served in.
                let protocol: &dyn ServerHttpProtocol = svc
                    .override_protocol()
                    .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
                // The framework's own two steps, in its order: read the request into the
                // operation's input shape, then walk the constraint traits over what was
                // read. A failure that is not a refusal — a body the codec cannot read at
                // all — yields no violation and keeps the framework's own rendering.
                let violations =
                    service_common::validation::refusing_violations::<Op>(protocol, req);
                match boundary_exception(&violations) {
                    Some(exception) => match protocol.serialize_error(
                        &exception,
                        &crate::ops::types::SCHEMA_VALIDATION_EXCEPTION,
                        ValidationException::shape_name(),
                        VALIDATION_EXCEPTION_STATUS,
                    ) {
                        Ok(response) => Some(response),
                        // A refusal that will not serialize leaves the request to the
                        // generated walk, which refuses it in the framework's own envelope
                        // — the very divergence this front removes, so it is logged rather
                        // than passed over silently.
                        Err(error) => {
                            tracing::warn!(
                                operation = Op::NAME,
                                %error,
                                "this service's modelled refusal would not serialize; it \
                                 falls back to the framework's own envelope"
                            );
                            None
                        }
                    },
                    None => None,
                }
            };
            if let Some(response) = answered {
                // The row the framework sequence would have recorded for this request, so a
                // refused one is not a hole in the telemetry series.
                record_refusal::<Op>(ctx, started.elapsed());
                return response;
            }
            // Nothing to state: the request is served by the generated operation, which runs
            // the whole framework sequence (deserialize, validate, handle, serialize) plus
            // its telemetry over the same bytes. Reached through the routing table rather
            // than through `override_operation`, which would route straight back here.
            match svc.definition().routing_table().get(Op::NAME) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable in practice: this front is only reachable under a key the
                // generated table registered. Answer the framework's own
                // no-such-operation response rather than inventing one.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    /// `None` — the framework reads the schemes off the MODELLED operation the request's
    /// routing key names (the generated table's instance), which is what the model bakes
    /// them on, so fronting an operation cannot change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// Record the refusal answered above as the operation row the framework sequence would have
/// recorded, so a request refused by the front is not a hole in the telemetry series: the
/// same folded handle (this service's signing name and the operation's own name), the
/// classification of the answer actually sent, and the same already-sanitized request
/// metadata. Everything is gated on a client collecting, exactly as the framework gates it.
fn record_refusal<Op: Operation>(ctx: &OperationContext<'_>, latency: std::time::Duration) {
    if !emulator_telemetry::recording_active() {
        return;
    }
    let handle =
        emulator_telemetry::OperationHandle::folded(ctx.identity().signing_name_static(), Op::NAME);
    emulator_telemetry::record_generated_operation_with_handle(
        &handle,
        latency,
        Some(emulator_telemetry::OperationFailure::classify(
            VALIDATION_EXCEPTION_STATUS,
            ValidationException::shape_name(),
        )),
        smithy_server_runtime::RequestTelemetry::from_headers(&ctx.parts().headers).into_metadata(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation of `kind` at `path`, holding `value`.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_owned(),
            kind,
            value: value.map(str::to_owned),
            sensitive: false,
        }
    }

    /// The choice this module makes, stated where the wire cases in
    /// `tests/all/error_message_templates.rs` cannot see it: a value the request carried is
    /// withheld for EVERY constraint class, and a member the request did not carry is still
    /// the `null` it was.
    #[test]
    fn a_submitted_value_is_withheld_and_an_absent_member_is_not() {
        // (case, the violation, the clause the message must carry)
        let rows = [
            (
                "a sensitive member past its length maximum",
                violation("name", ViolationKind::MaxLength(64), Some(&"a".repeat(65))),
                "Value at 'name' failed to satisfy constraint: Member must have length less \
                 than or equal to 64",
            ),
            (
                "a member outside its pattern",
                violation(
                    "emailAddress",
                    ViolationKind::Pattern("^(.+)@(.+)$".to_owned()),
                    Some("not-an-email"),
                ),
                "Value at 'emailAddress' failed to satisfy constraint: Member must satisfy \
                 regular expression pattern: (.+)@(.+)",
            ),
            (
                "an absent required member",
                violation("code", ViolationKind::MissingRequiredMember, None),
                "Value null at 'code' failed to satisfy constraint: Member must not be null",
            ),
        ];
        for (case, offence, clause) in rows {
            let stated = refused(&Refusal::Invalid(vec![offence]))
                .unwrap_or_else(|| panic!("case {case:?}: a constraint refusal is stated"));
            let expected = format!("1 validation error detected: {clause}");
            assert_eq!(
                stated.message, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                stated.message
            );
        }
    }

    /// A map over its entry maximum is stated by the schema layer, so its message is asked
    /// for before the per-member envelope and carries none of it.
    #[test]
    fn a_map_over_its_entry_maximum_is_stated_by_the_schema_layer() {
        let over = violation("tags", ViolationKind::MaxLength(200), Some("201 entries"));
        let stated =
            refused(&Refusal::Invalid(vec![over])).expect("a constraint refusal is stated");
        assert_eq!(
            stated.message,
            "[object has too many properties (found 201 but schema requires at most 200)]",
            "case \"a tag map one entry past the maximum\": got {:?}",
            stated.message
        );
    }

    /// Nothing but a constraint refusal is reworded, and a refusal with nothing to state
    /// keeps the framework's wording.
    #[test]
    fn nothing_but_a_constraint_refusal_is_reworded() {
        for (case, refusal) in [
            ("an unauthenticated caller", Refusal::Unauthenticated),
            ("no violations at all", Refusal::Invalid(Vec::new())),
        ] {
            let stated = refused(&refusal);
            assert!(
                stated.is_none(),
                "case {case:?}: expected the framework's own wording, got {stated:?}"
            );
        }
    }

    /// One row of [`the_modelled_shape_states_the_reason_and_every_blamed_member`]: what it
    /// varies, the violations it is built from, and the members the answer must blame.
    type ShapeRow = (&'static str, Vec<Violation>, Vec<(&'static str, String)>);

    /// The modelled shape carries the same sentence, the field reason, and one entry per
    /// blamed member stating the requirement that member broke — whichever constraint
    /// class, and however many members one request broke.
    #[test]
    fn the_modelled_shape_states_the_reason_and_every_blamed_member() {
        // The rows differ along what the rule generalises over: the constraint class, the
        // number of violations, whether two clauses blame one member or two, the shape of
        // the member path (a member, a map entry, a list element), and whether the
        // refusal is stated by the per-member envelope or by the schema layer.
        let rows: Vec<ShapeRow> = vec![
            (
                "one member outside its pattern",
                vec![violation(
                    "emailAddress",
                    ViolationKind::Pattern("^(.+)@(.+)$".to_owned()),
                    Some("not-an-email"),
                )],
                vec![(
                    "emailAddress",
                    "Member must satisfy regular expression pattern: (.+)@(.+)".to_owned(),
                )],
            ),
            (
                "one member breaking two constraints at once",
                vec![
                    violation("code", ViolationKind::MinLength(7), Some("abc123")),
                    violation(
                        "code",
                        ViolationKind::Pattern("^[a-z0-9]{7}$".to_owned()),
                        Some("abc123"),
                    ),
                ],
                vec![
                    (
                        "code",
                        "Member must have length greater than or equal to 7".to_owned(),
                    ),
                    (
                        "code",
                        "Member must satisfy regular expression pattern: [a-z0-9]{7}".to_owned(),
                    ),
                ],
            ),
            (
                "two members, one of them absent",
                vec![
                    violation("name", ViolationKind::MaxLength(64), Some(&"a".repeat(65))),
                    violation("emailAddress", ViolationKind::MissingRequiredMember, None),
                ],
                vec![
                    (
                        "name",
                        "Member must have length less than or equal to 64".to_owned(),
                    ),
                    ("emailAddress", "Member must not be null".to_owned()),
                ],
            ),
            (
                "a value inside a map entry",
                vec![violation(
                    "tags.team",
                    ViolationKind::MaxLength(256),
                    Some(&"a".repeat(257)),
                )],
                vec![(
                    "tags.team",
                    "Member must have length less than or equal to 256".to_owned(),
                )],
            ),
            (
                "an element of a list",
                vec![violation(
                    "tagKeys.2.member",
                    ViolationKind::MaxLength(128),
                    Some(&"a".repeat(129)),
                )],
                vec![(
                    "tagKeys.2.member",
                    "Member must have length less than or equal to 128".to_owned(),
                )],
            ),
            (
                "a map past its entry maximum, which the schema layer states",
                vec![violation(
                    "tags",
                    ViolationKind::MaxLength(200),
                    Some("201 entries"),
                )],
                vec![(
                    "tags",
                    "Member must have length less than or equal to 200".to_owned(),
                )],
            ),
        ];

        for (case, violations, blamed) in rows {
            let exception = boundary_exception(&violations)
                .unwrap_or_else(|| panic!("case {case:?}: a constraint refusal is stated"));
            let stated = refused(&Refusal::Invalid(violations.clone()))
                .unwrap_or_else(|| panic!("case {case:?}: the sentence is stated"));
            assert_eq!(
                exception.message, stated.message,
                "case {case:?}: expected the sentence {:?}, got {:?}",
                stated.message, exception.message
            );
            assert_eq!(
                exception.reason,
                crate::state::VALIDATION_REASON_FIELD,
                "case {case:?}: expected the field reason, got {:?}",
                exception.reason
            );
            let listed = exception
                .field_list
                .unwrap_or_else(|| panic!("case {case:?}: every blamed member is listed"));
            let actual: Vec<(&str, &str)> = listed
                .iter()
                .map(|field| (field.name.as_str(), field.message.as_str()))
                .collect();
            let expected: Vec<(&str, &str)> = blamed
                .iter()
                .map(|(name, message)| (*name, message.as_str()))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }

        assert!(
            boundary_exception(&[]).is_none(),
            "case \"no violation at all\": there is nothing to state"
        );
    }

    /// The front is keyed by the model's own operation names, one entry per bound
    /// operation, so no modelled request can reach the generated walk without passing it.
    #[test]
    fn every_modelled_operation_is_fronted() {
        let front = boundary_front::<::engine::InMemoryEngine>();
        let mut keys: Vec<&str> = front.keys().copied().collect();
        keys.sort_unstable();
        // The operations this service's model binds
        // (`smithy_query(query="list_operations")`).
        let bound = [
            "ActivateEmailContact",
            "CreateEmailContact",
            "DeleteEmailContact",
            "GetEmailContact",
            "ListEmailContacts",
            "ListTagsForResource",
            "SendActivationCode",
            "TagResource",
            "UntagResource",
        ];
        assert_eq!(
            keys, bound,
            "case \"the fronted operations\": expected {bound:?}, got {keys:?}"
        );
    }
}
