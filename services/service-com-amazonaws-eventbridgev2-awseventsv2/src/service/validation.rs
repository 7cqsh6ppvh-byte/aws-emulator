// SPDX-License-Identifier: CC0-1.0

//! How this service states a request it refuses before a handler runs.
//!
//! One rule lives here, and it is INPUT validation: it is decided from the request
//! alone, ahead of any state this service holds.
//!
//! # The modelled shape a refusal is stated in
//!
//! The framework refuses a request that breaks the model's own rules — a member the
//! input shape requires that the request left out, or a value outside a declared
//! `@length`/`@pattern` — before the handler is called, and renders it in a SYNTHETIC
//! error shape: the wire error code `ValidationException`, which this service's model
//! does not declare at all, with its text in a member named `message`. This service's
//! own answer for such a request is `InvalidInputException` ("A request parameter is
//! missing or not valid.", `@error client`, `@httpError 400`), which the model lists as
//! a common error of every operation and whose single member is `Message`. A client
//! matching the discriminator against the operation's modelled errors therefore reads
//! neither the error nor its text.
//!
//! [`ModelledInputRefusal`] closes that gap: `Service::override_operation` routes every
//! modelled operation through it, it asks the workspace's one shared pre-handler walk
//! (`service_common::validation::refusing_violations`, which drives the protocol's own
//! deserializer and `aws_smithy_schema_server::constraints::validate`) what the request
//! breaks, and serializes those violations as the modelled `InvalidInputException`. The
//! rules enforced are exactly the model's; the words are AWS's own constraint envelope
//! (`service_common::validation_message::aws_validation_refusal_withholding`). A request
//! the model accepts is delegated, untouched, to the generated operation in the routing
//! table, so every handler, its state and its 501 are exactly as before.
//!
//! One half of that envelope is not stated for every member: a clause names the value it
//! refused, EXCEPT where the model marks that value as one this service does not disclose.
//! A `@sensitive` member — on the member itself, or on the structure its value sits inside —
//! carries key material, a transform expression or a target request body, so a clause about
//! it names the member and the requirement and echoes nothing
//! ([`WITHHELD_MEMBERS`] over this service's own model, the one place the trait is
//! readable from: the runtime schemas the validating walk carries hold the CONSTRAINT
//! traits alone). Which members those are is therefore read off the model rather than
//! listed here, so the rule holds for every `@sensitive` member of every operation, at
//! whatever depth a refusal found one.
//!
//! One class of the model's own rules that walk cannot report is collected beside it
//! ([`super::unapplied_patterns`]): a `@pattern` the engine behind that trait cannot
//! compile, which it treats as satisfied. Both sets are counted in the ONE envelope below,
//! so a request breaking an expression the walk applies and one it skips is a single counted
//! refusal.
//!
//! The model's rules are not quite the WHOLE of what this door enforces: one requirement of
//! this service's own is decided here too, because every call that takes the idempotency token
//! reads it the same way. A request that STATES that member with a value of zero length states
//! nothing for the parameter the call is idempotent ON, which is that parameter MISSING rather
//! than a value that is not valid, and that is what this door refuses for it
//! ([`states_the_token_empty`] and [`crate::state::idempotency_token_required`], the ONE
//! wording of that refusal), decided from the REQUEST alone — ahead of any resource the request
//! goes on to name, which is where recorded behaviour puts it: the corpus answers that refusal
//! even for a create whose event bus does not exist. A request that OMITS the member asks for
//! no idempotency and is SERVED, which is what the corpus answers for it and what the member's
//! own documentation says of an omitted value. Every other value the model's constraints
//! exclude keeps the constraint envelope, and an operation whose input declares no such member
//! is held to nothing of the sort.

use aws_smithy_runtime_api::http::{Request as WireRequest, Response as RtResponse};
use aws_smithy_schema_server::constraints::{path, Violation};
use service_common::sensitive_members::WithheldMembers;
use service_common::unstated_members::{stating_every_absence, unstated_members, worth_walking};
use service_common::validation::{refusing_violations, submitted_leaves, MAX_VIOLATIONS};
use service_common::validation_message::aws_validation_refusal_withholding;
use smithy_server_runtime::{
    BoxFuture, DeserializableStruct, ErasedOperation, ErasedServiceDefinition, Operation,
    OperationContext, Refusal, ServerHttpProtocol, Service,
};
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::LazyLock;

use crate::service::types_local::{InvalidInputException, SCHEMA_INVALID_INPUT_EXCEPTION};
use crate::service::unapplied_patterns;
use crate::service::unapplied_patterns::unapplied_violations;

/// The wire error code (`__type`) of this service's input-validation refusal: the
/// shape its model lists as a common error of every operation for "A request
/// parameter is missing or not valid.", and the same name a handler-returned
/// `InvalidInputException` carries.
pub const INVALID_INPUT_EXCEPTION: &str = "InvalidInputException";

/// The status such a refusal is served on: `InvalidInputException`'s own
/// `@httpError(400)`.
pub const INVALID_INPUT_STATUS: u16 = 400;

/// The member each call of this service that is idempotent on a token takes it in.
///
/// Source: `smithy_query(query="operation",
/// operation="CreateEventBus,CreateEventSource,CreateSubscriber")` — every create's input
/// declares `ClientToken`, `@idempotencyToken`, with `@length` 1..64 and `@pattern`
/// `^[\u0021-\u007E]+$`, so a value of zero length is no token the member could carry.
/// Which operations declare it is read off the operation's own input schema
/// ([`states_the_token_empty`]); the name is the one the calls that take the token name it by
/// ([`crate::state::CLIENT_TOKEN_MEMBER`]).
const IDEMPOTENCY_TOKEN_MEMBER: &str = crate::state::CLIENT_TOKEN_MEMBER;

/// This service's Smithy model: the one source for which of its members carry
/// `@sensitive`, and so for which values a refusal states none.
///
/// Embedded from the copy this crate's build script writes out of that file: the model's
/// WIRE FACTS, without the entries nothing here reads.
const MODEL_JSON: &str = include_str!(concat!(
    env!("OUT_DIR"),
    "/com-amazonaws-eventbridgev2-awseventsv2.json"
));

/// The members of this model whose value a refusal WITHHOLDS, read off [`MODEL_JSON`]
/// rather than listed here.
///
/// Built once, on the first refusal that needs it, and asked per clause
/// ([`withholds_value`]).
static WITHHELD_MEMBERS: LazyLock<WithheldMembers> =
    LazyLock::new(|| WithheldMembers::from_model(MODEL_JSON));

/// Whether a clause reported at `member_path` states NO value: the decision this service
/// passes to the shared wording, and the ONE place it is made, so the front door below and
/// [`crate::service::EmulatedService::override_refusal`] cannot disagree about a member.
pub(super) fn withholds_value(member_path: &str) -> bool {
    WITHHELD_MEMBERS.withholds_value(member_path)
}

/// This service's `InvalidInputException` carrying `message`. The shape models
/// `Message` alone.
fn invalid_input(message: String) -> InvalidInputException {
    InvalidInputException {
        message: Some(message),
    }
}

/// How AWS words a refusal the model's own constraints produced: the constraint
/// envelope (`N validation error(s) detected: <clause>`) over the violations, with the
/// `@pattern` requirement quoted as AWS quotes it and the value half dropped from a clause
/// about a member the model does not disclose ([`withholds_value`]). `None` only when there
/// is no violation to state.
fn refusal_message(violations: Vec<Violation>) -> Option<String> {
    aws_validation_refusal_withholding(&Refusal::Invalid(violations), withholds_value)
        .map(|refused| refused.message)
}

/// The violations of one request as ONE refusal states them: the ones the shared collecting
/// walk reported and the ones whose expression that walk could not compile
/// ([`super::unapplied_patterns`]) together, in the order the operation's input shape declares
/// the members they are about — which is the order the walk itself reports its own in, so a
/// clause from either collection is stated where its member sits — under the ceiling that
/// walk collects under (`MAX_VIOLATIONS`), so the clause count of one message stays a
/// constant of this tree rather than something a request chooses by breaking both classes at
/// once.
fn stated<Op: Operation>(walked: Vec<Violation>, unapplied: Vec<Violation>) -> Vec<Violation> {
    if unapplied.is_empty() {
        return walked;
    }
    let mut violations = walked;
    violations.extend(unapplied);
    let mut violations = unapplied_patterns::in_member_order(Op::INPUT_SCHEMA, violations);
    violations.truncate(MAX_VIOLATIONS);
    violations
}

/// The idempotency-token member `Op`'s input declares, when this request STATES it with a
/// value of ZERO LENGTH.
///
/// A call that takes the member is idempotent ON it, and recorded behaviour refuses the call
/// that states the member with nothing in it — no value the member could carry, its `@length`
/// starting at one ([`crate::state::states_the_idempotency_token_empty`]): a parameter with
/// nothing in it, which is the parameter being MISSING rather than carrying a value that is
/// not valid. That is the refusal this service words for it
/// ([`crate::state::idempotency_token_required`]), in one place for every call that takes the
/// member. Its two neighbours are deliberately left alone: a value that DOES carry
/// characters, outside the member's grammar or past the bound it allows, is a value that is
/// not valid, stated in the constraint envelope every other bad value is stated in; and the
/// member OMITTED states no parameter at all, which the corpus serves as a call that is
/// idempotent on nothing.
///
/// Read off `Op`'s own input schema, so an operation whose input declares no such member
/// pays for nothing: the request is not read again for a clause that cannot arise in it.
fn states_the_token_empty<Op: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &WireRequest,
) -> Option<&'static str> {
    let declared = Op::INPUT_SCHEMA.members().iter().find_map(|member| {
        member
            .member_name()
            .filter(|name| *name == IDEMPOTENCY_TOKEN_MEMBER)
    })?;
    // The dotted path the validating walk reports a violation on that member at, spelled by
    // the same speller, so the leaf read here and the leaf a clause names are one text. A
    // member the request omitted reaches no leaf at all, and states nothing for this reading
    // to find.
    let at = path::member(declared);
    let mut deserializer = protocol.deserialize_input(req, Op::INPUT_SCHEMA).ok()?;
    let input = <Op::Input as DeserializableStruct>::deserialize(&mut *deserializer).ok()?;
    // The value the request states in that member, or `None` where it states the member not
    // at all: a member the request omitted reaches no leaf, and asks for no idempotency
    // rather than stating the parameter with nothing in it.
    let stated = submitted_leaves(&input, Op::INPUT_SCHEMA)
        .into_iter()
        .find_map(|(leaf, value)| (leaf == at).then_some(value));
    crate::state::states_the_idempotency_token_empty(stated.as_deref())
        .then_some(IDEMPOTENCY_TOKEN_MEMBER)
}

/// The whole `Message` of a refusal of a union-typed member the request did not set exactly
/// one variant of: the arity rule that member's shape documents, naming the member as the
/// model spells it.
///
/// FIXED text of that error class, with the member name the one variable part: the model is
/// where it comes from, not the request, and the message is the only thing telling the
/// caller the union arity was the problem rather than one of the values inside it.
fn one_variant_required(member: &str) -> String {
    format!("Exactly one {member} sub-field must be provided")
}

/// One modelled operation, wrapped so a request refused before its handler runs is
/// stated in this service's own `InvalidInputException` rather than in the framework's
/// synthetic envelope.
///
/// Holds no operation and no engine: it carries the operation TYPE, which is all the
/// check needs (the input shape to read the request into and the input `Schema` to
/// validate it against), beside the auth schemes the generated operation reports for
/// itself. A request that passes is delegated to the one operation instance
/// the generated routing table built from the shared engine, so there is no second
/// instance of any operation and no second store.
struct ModelledInputRefusal<Op: Operation> {
    /// The operation this wrapper stands in front of, carried as a type alone.
    operation: PhantomData<fn() -> Op>,
    /// The auth schemes the GENERATED operation of this key reports, read off the
    /// service's own routing table when this table was built and answered verbatim
    /// ([`ErasedOperation::auth_schemes`]), so standing in front of an operation
    /// cannot change what authentication its requests are held to.
    auth_schemes: Option<&'static [&'static str]>,
}

impl<Op: Operation> ModelledInputRefusal<Op> {
    /// The wrapper for one modelled operation, carrying the auth schemes the generated
    /// operation registered under this key reports.
    fn new(served: &dyn ErasedServiceDefinition) -> Self {
        Self {
            operation: PhantomData,
            auth_schemes: served
                .routing_table()
                .get(Op::NAME)
                .and_then(ErasedOperation::auth_schemes),
        }
    }

    /// This service's refusal of the request `Op` cannot be served from, or `None` when
    /// it has nothing to say — in which case the request goes on to the generated
    /// operation and the framework answers as it always did.
    ///
    /// The violations are the workspace's ONE collecting walk over a request no handler
    /// has seen yet ([`refusing_violations`]): it reads the request into the operation's
    /// input shape, folds a member the shape requires but the request omits into the same
    /// violation the framework's own walk reports for it, runs the model's constraint
    /// traits over what was read, and restores each clause's value echo to the bytes the
    /// caller sent. So this front door can find no violation set the framework's own walk
    /// would not, and a long value is quoted as submitted rather than as the elision a
    /// renderer would otherwise carry — and it refuses nothing the model accepts.
    ///
    /// Two things that refuse a request are found while it is READ rather than while the
    /// built value is walked, so the read stops at the first and they reach no violation
    /// list ([`unstated_members`]): the SECOND and later `@required` members the request
    /// omits, which AWS states one clause each, and a union member set other than exactly
    /// once, whose shape documents "Exactly one variant must be set" and which the generated
    /// read otherwise answers by keeping the last variant or by failing with no violation at
    /// all.
    async fn refusal(
        &self,
        protocol: &dyn ServerHttpProtocol,
        req: &WireRequest,
    ) -> Option<InvalidInputException> {
        // The idempotency token the request states with nothing in it: a parameter that is
        // missing rather than one whose value is not valid, so it is worded as the missing
        // parameter it is ([`states_the_token_empty`]) and decided here — from the request
        // alone, before any state this service holds is looked at, so a create refused for it
        // mints nothing and never resolves the resource the request names. The member OMITTED
        // reaches no clause here at all: that call asks for no idempotency and is served.
        if states_the_token_empty::<Op>(protocol, req).is_some() {
            return Some(crate::state::idempotency_token_required());
        }
        // The model's own constraints next, since they answer most refusals on their own.
        let violations = refusing_violations::<Op>(protocol, req);
        // Beside them, the violations of the SAME model rules that walk cannot report,
        // because the engine behind `@pattern` could not compile the expression and so left
        // the value admitted ([`super::unapplied_patterns`]). Collected for an operation
        // whose input declares such an expression and for no other.
        let unapplied = unapplied_violations::<Op>(protocol, req);
        // What the request left UNSTATED about the input shapes is found by a walk of its
        // own, and only TWO violation sets leave anything for it to find
        // ([`worth_walking`]): exactly ONE absence, where the framework's own read stopped
        // — so a batch whose entries each break a different requirement would otherwise be
        // refused with one clause for all of them — and NO violation at all, where a union
        // member set other than exactly once is what is left, since the union's arity is no
        // constraint and so appears in no violation. The second of those is also the
        // request this service SERVES, which therefore pays for one pass of the walk: the
        // arity cannot be settled from the input schema instead, because a member schema
        // carries its member's name and not its target shape, so "does this input reach a
        // union" is not a question the schema can answer. A request with two violations, or
        // with one that is not an absence, is answered without the walk.
        if !worth_walking(&violations) {
            return refusal_message(stated::<Op>(violations, unapplied)).map(invalid_input);
        }
        let unstated = unstated_members::<Op>(protocol, req).await;
        let violations = stated::<Op>(
            stating_every_absence(violations, &unstated.omitted),
            unapplied,
        );
        if !violations.is_empty() {
            return refusal_message(violations).map(invalid_input);
        }
        if let Some(member) = unstated.unions.first() {
            return Some(invalid_input(one_variant_required(member)));
        }
        // The model accepted the request, so there is nothing for this door to state:
        // it enforces the model's rules and no requirement of its own.
        None
    }
}

impl<Op: Operation> ErasedOperation for ModelledInputRefusal<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r WireRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let protocol = svc.definition().wire_protocol(req).protocol();
            if let Some(exception) = self.refusal(protocol, req).await {
                // Serialized through the service's own protocol, exactly as a
                // handler-returned `InvalidInputException` is: the same body member
                // name (`Message`), the same `__type`, and the status the model
                // declares for it.
                match protocol.serialize_error(
                    &exception,
                    &SCHEMA_INVALID_INPUT_EXCEPTION,
                    INVALID_INPUT_EXCEPTION,
                    INVALID_INPUT_STATUS,
                ) {
                    Ok(response) => return response,
                    // A modelled error that will not serialize leaves the request to
                    // the framework, which refuses it in the synthetic envelope — the
                    // very divergence this wrapper removes, so it is logged rather than
                    // passed over silently.
                    Err(error) => tracing::warn!(
                        operation = Op::NAME,
                        %error,
                        "the modelled InvalidInputException would not serialize; this \
                         refusal falls back to the framework's envelope"
                    ),
                }
            }
            // Nothing to state: the request is served by the generated operation, which
            // runs the whole framework sequence (deserialize, validate, handle,
            // serialize) over the same bytes.
            match svc.definition().routing_table().get(Op::NAME) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable in practice: this wrapper is only reachable under the key
                // the generated table registered. Answer the framework's own
                // no-such-operation response rather than inventing one.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapper is not an operation of its own: a request is signed (or not) as
        // the MODEL says for the operation it names, so what is answered here is what
        // the GENERATED operation of this key reports — read off the service's routing
        // table when this table was built and carried on the wrapper, since this method
        // is handed no service to look it up through. Standing in front of an operation
        // therefore reports that operation's own requirement, and can neither drop a
        // scheme the model declares nor add one it does not.
        self.auth_schemes
    }
}

/// The input-validation front door of every operation this service declares, keyed by
/// the routing key the model names each operation by ([`Operation::NAME`], the same key
/// the generated routing table uses).
///
/// A constraint is a property of the INPUT SHAPE and `InvalidInputException` is a common
/// error of every operation of this service, so the check goes in front of all of them —
/// implemented or still scaffolded. A stub answers 501 for a request it could serve and
/// the modelled 400 for one no operation could, which is the order the real service
/// evaluates them in.
///
/// An operation left out of this table keeps the framework's synthetic envelope — the
/// defect this check removes — so the list is not left to review:
/// `every_modelled_operation_states_its_refusal_in_the_modelled_shape` in
/// `tests/all/modelled_input_refusal.rs` drives every operation the model declares and
/// fails when one of them is not served through the wrapper, and
/// `every_wrapped_operation_reports_the_auth_schemes_of_the_operation_it_fronts` in the
/// same suite holds each wrapper's reported schemes to the generated operation's.
///
/// `served` is this service's own generated definition, whose routing table holds the
/// one instance of each operation: every wrapper is built from it, so each reports the
/// auth schemes of the operation it fronts.
pub(super) fn refusal_table<Eng: Send + Sync + 'static>(
    served: &dyn ErasedServiceDefinition,
) -> HashMap<&'static str, Box<dyn ErasedOperation>> {
    let mut refusals: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
    macro_rules! register {
        ($($module:ident :: $operation:ident),+ $(,)?) => {
            $({
                refusals.insert(
                    <crate::ops::$module::$operation<Eng> as Operation>::NAME,
                    Box::new(ModelledInputRefusal::<crate::ops::$module::$operation<Eng>>::new(
                        served,
                    )) as Box<dyn ErasedOperation>,
                );
            })+
        };
    }
    // Every operation the model declares, each served through the same front door.
    register!(
        create_event_bus::CreateEventBus,
        create_event_source::CreateEventSource,
        create_subscriber::CreateSubscriber,
        delete_event_bus::DeleteEventBus,
        delete_event_source::DeleteEventSource,
        delete_resource_policy::DeleteResourcePolicy,
        delete_subscriber::DeleteSubscriber,
        describe_event_bus::DescribeEventBus,
        describe_event_source::DescribeEventSource,
        describe_subscriber::DescribeSubscriber,
        get_resource_policy::GetResourcePolicy,
        list_event_buses::ListEventBuses,
        list_event_sources::ListEventSources,
        list_resource_policies::ListResourcePolicies,
        list_subscribers::ListSubscribers,
        list_tags_for_resource::ListTagsForResource,
        put_events::PutEvents,
        put_raw_events::PutRawEvents,
        put_resource_policy::PutResourcePolicy,
        revoke_resource::RevokeResource,
        rotate_webhook_credentials::RotateWebhookCredentials,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_event_bus::UpdateEventBus,
        update_event_source::UpdateEventSource,
        update_subscriber::UpdateSubscriber,
    );
    refusals
}
