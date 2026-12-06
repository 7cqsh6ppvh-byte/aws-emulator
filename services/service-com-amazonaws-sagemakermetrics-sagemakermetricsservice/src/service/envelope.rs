// SPDX-License-Identifier: CC0-1.0

//! This service's ENVELOPE: the four refusals it answers a request with before any query
//! is evaluated or any data point is read, and the only ones it answers at all.
//!
//! # The rule
//!
//! SageMaker Metrics does not judge a request against the constraints its model declares at
//! this BOUNDARY. A batch operation's contract is that each item's fate is reported FOR THAT
//! ITEM inside a 200 response — `MetricQueryResult.Status`/`Message` for a query,
//! `BatchPutMetricsError.Code`/`MetricIndex` for a data point — so the modelled bounds of an
//! item never refuse the whole call (`skip_validation` in `crate::ops::types`): each is
//! judged by the handler that owns the item, which reports a point outside one of them at
//! that point's own index. The two values a request is held to for the WHOLE call are the
//! resources it names, and each is judged by its own handler as well — the trial component a
//! batch of metrics is associated with (`crate::ops::batch_put_metrics`) and the reference a
//! query reads through (`crate::ops::batch_get_metrics`).
//!
//! What this service does refuse is a request whose envelope it cannot serve at all, and
//! each such refusal has its OWN status, body member and constant sentence:
//!
//! * a value the member it is bound to cannot be read from never became a value, which is a
//!   DESERIALIZATION failure: HTTP 400 [`SERIALIZATION_EXCEPTION`], with the sentence in the
//!   body member spelled `Message`, naming the CLASS of JSON that arrived
//!   ([`UNEXPECTED_JSON_TYPE`]). Which values those are is the codec's own reading, so for
//!   the two kinds of member whose wire form decides it — a float, which reads a quoted
//!   non-finite number, and a timestamp, which reads only text its own `@timestampFormat`
//!   parses — this layer asks what the codec asks ([`reads_into`]). A body carrying SEVERAL
//!   such values is refused for the one the request carries FIRST, as the codec stops at the
//!   first value it cannot read: the body is walked in the order its own text declares its
//!   members ([`submitted_body`] reads it as the document it arrived as), so one request
//!   earns one sentence rather than one decided by how its keys sort;
//! * a `BatchPutMetrics` that names no trial component to associate the metrics with:
//!   HTTP 400 with the constant [`INVALID_RESOURCE`] in the body member spelled `message`;
//! * a `BatchPutMetrics` that carries no metric data to ingest: HTTP 500 with the constant
//!   [`UNHANDLED_INTERNAL_FAILURE`];
//! * a `BatchGetMetrics` that carries no queries to answer: HTTP 500 with NO detail member
//!   at all.
//!
//! Each is recorded behaviour: neither operation models any error, so the status, the
//! member a sentence travels in and the sentence itself come from this service's recorded
//! wire rather than from the model. Which MEMBER earns which of them is the fact this
//! module states, so the rule holds for whichever operation declares that member.
//!
//! # The one bound that is this emulator's own
//!
//! Taking the modelled `@length` of a batch off the request boundary takes with it the only
//! thing bounding the WORK one call asks for, so this layer carries that bound itself: a
//! request carrying more than [`crate::state::MAX_ITEMS_PER_REQUEST`] items is answered
//! with the internal-failure refusal above, before any item is read. It is a resource bound
//! and nothing else — it is stated with this service's other store caps, well above the
//! maximum either model declares, so it changes no answer the recorded wire shows.
//!
//! # Why it lives here
//!
//! The framework refuses an absent `@required` member and every constraint violation
//! before a handler runs, and renders all of them as one envelope — HTTP 400
//! `ValidationException` with a lowercase `message` carrying the constraint-walk sentence
//! (`vendor/smithy-server-runtime/src/pre_dispatch.rs`, which is agent-immutable). Its
//! wording seam (`Service::override_refusal`) chooses the error code and the sentence and
//! NOTHING else: not the status, not the body member's name. So the three statuses and the
//! two member spellings above cannot be stated there.
//!
//! `Service::override_operation` is the seam that can: a request this layer refuses is
//! answered here, in front of the modelled operation, through the protocol's own error
//! serializer — so the status, the error code and the body shape are all this service's.
//! Everything this layer does not refuse is served by the generated operation exactly as
//! the routing table would serve it, telemetry and modelled answers included. The same
//! seam, for the same reason, is where
//! `services/service-com-amazonaws-codebuild-codebuild-20161006/src/service/unreadable_body.rs`
//! separates a deserialization refusal from a constraint one.
//!
//! The body is walked ONCE for an unreadable value, in the order its own text declares it at
//! every depth ([`unreadable_value`]): a batch member's items are read where the batch itself
//! is declared, so the value a refusal names is the one the request stated first whichever
//! depth it sits at. This layer's own item bound above decides only whether a batch's items
//! are read at all — a batch past it is never walked — so a call asking for more work than is
//! served is still refused for its size rather than for anything its items carry. The members
//! of an item are as deep as this service's inputs nest: a member `Schema` carries its
//! target's KIND but not its target's schema, so the one pairing of a list member to its item
//! shape is stated here ([`item_schema`]) rather than walked generically, and anything nested
//! deeper is left to the codec.
//!
//! # IAM decides before any of it
//!
//! None of the above is a decision about the CALLER, and AWS takes that one first: a request
//! whose action the principal's identity-based policies do not allow is refused
//! `AccessDeniedException` at the IAM layer, ahead of the service looking at what the request
//! named, so it is told nothing about the resource it addressed and the call performs nothing
//! (`crate::service::authorization`). Answering an envelope refusal in front of the modelled
//! operation moves this service's own judgement of the request in front of that gate, which
//! is the wrong order — so [`RefusedEnvelope`] takes the SAME decision each handler takes,
//! on the resources the submitted body addresses
//! (`crate::service::authorization::resources_submitted`), before any refusal above is
//! worded. A caller the decision permits is answered exactly the refusal this layer derived.
//!
//! That gate is owed to every request this service answers, including one no INPUT is ever
//! built from — a body that is not the JSON object an input is read from, whether it is a JSON
//! value of another class or text no reader reads ([`refuses`]): no handler runs for it, so
//! this layer answers it too, for the decision alone. Such a body declares no member, so the
//! request addresses no resource of its own and is decided against the wildcard IAM writes for
//! one, exactly as a request that states nothing is; a caller the decision permits is served
//! exactly as the routing table would serve it, which is the framework's own rendering of the
//! body it cannot read.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::traits::TimestampFormat;
use aws_smithy_schema::{Schema, ShapeId, ShapeType};
use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use service_common::ordered_json::Document;
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, OperationContext, Service,
};

/// The error code a request body this service cannot READ is refused with.
///
/// Not one of this service's modelled shapes: the request never became an input, so no
/// operation ran to answer with an error of its own. It is the code the framework itself
/// names for a JSON body it cannot process (`pre_dispatch.rs`'s catch-all arm), which is
/// the same refusal one unreadable member earns.
pub const SERIALIZATION_EXCEPTION: &str = "SerializationException";

/// The error code every CONSTRAINT-style 4xx refusal of this service carries: a request
/// this service read and then judged wrong about what it named or asked for — a call
/// naming no resource to associate its metrics with here, a resource reference outside the
/// expression its member is constrained by in a handler
/// ([`crate::ops::batch_get_metrics::INVALID_RESOURCE_ARN_CODE`], which is this constant
/// rather than a second spelling of it).
///
/// It is NOT the code every 4xx answer of this service carries, and the two other classes
/// are the reason a client reads the code at all: a value the codec never read never
/// became a judgement about what the request asked for and carries
/// [`SERIALIZATION_EXCEPTION`] at the same status ([`Refusal::code`]), and a caller IAM
/// refuses carries [`crate::scaffolded::ACCESS_DENIED_CODE`] at
/// [`crate::scaffolded::ACCESS_DENIED_STATUS`] (`crate::service::authorization`). So the
/// three classes stay tellable apart from the code alone, and this constant is the one of
/// them that says the REQUEST was wrong.
pub const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The error code this service's 5xx envelope refusals carry — the AWS front door's name
/// for a request its application code never answered.
pub const INTERNAL_FAILURE: &str = "InternalFailure";

/// The WHOLE sentence refusing a `BatchPutMetrics` that states no trial component to
/// associate its metrics with — a call carrying no value for the member, and a call whose
/// value is outside the grammar its member models, which names no trial component either
/// (`crate::ops::batch_put_metrics`, where that second half is judged). A constant, with no
/// member path, submitted value or modelled expression quoted back — the same shape of
/// constant this service states for a malformed resource reference
/// ([`crate::ops::batch_get_metrics::INVALID_RESOURCE_ARN_MESSAGE`]).
pub const INVALID_RESOURCE: &str = "Invalid resource.";

/// The WHOLE sentence refusing a call that carries no data for the operation to work on.
/// A constant: nothing of the request is interpolated.
pub const UNHANDLED_INTERNAL_FAILURE: &str = "Unhandled internal failure";

/// The fixed half of the sentence refusing a member whose JSON type its modelled shape
/// cannot be read from. The variable half is the CLASS of JSON value that arrived
/// ([`unexpected_json_type`]).
pub const UNEXPECTED_JSON_TYPE: &str = " is not an expected Json type";

/// The sentence refusing a value whose JSON type the member it was bound to cannot be read
/// from: the class of value that arrived, then [`UNEXPECTED_JSON_TYPE`].
///
/// The class, never the value: a refusal states which KIND of JSON arrived
/// (`service_common::json_wire_values::json_value_class`, the workspace's one naming of
/// those classes), so the sentence is the same whatever the caller sent and a long value
/// cannot be echoed back into the response.
fn unexpected_json_type(value: &Document) -> String {
    let class = ::service_common::json_wire_values::json_value_class(&value.class_value());
    format!("{class}{UNEXPECTED_JSON_TYPE}")
}

/// What this service answers for a request its envelope cannot serve.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Refusal {
    /// A value whose JSON type the member it was bound to cannot be read from, with the
    /// sentence naming the class of value that arrived.
    Unreadable(String),
    /// The call names no trial component.
    InvalidResource,
    /// The call carries no data for the operation to work on.
    UnhandledInternalFailure,
    /// The call carries nothing to answer, and the refusal states no detail at all.
    NoDetail,
}

/// The ITEM shape each list member of this service's inputs carries.
///
/// A member `Schema` carries its target's KIND but not its target's schema, so the pairing
/// is stated here — which is what lets a value nested in a batch item be read against the
/// shape it is bound to, as the recorded refusal of a data point's `Value` requires.
fn item_schema(member_name: &str) -> Option<&'static Schema> {
    match member_name {
        "MetricQueries" => Some(crate::ops::types::METRIC_QUERY_SCHEMA),
        "MetricData" => Some(crate::ops::types::RAW_METRIC_DATA_SCHEMA),
        _ => None,
    }
}

/// Which refusal a member of this service's inputs earns when the request carries NO value
/// for it — absent, JSON `null`, an empty list or blank text.
///
/// Keyed by the MEMBER rather than by the operation, so the rule holds for whichever
/// operation declares it; the member names are the ones
/// `smithy_query(query="shape",shape="BatchGetMetricsRequest,BatchPutMetricsRequest")`
/// reports as `required`. A member not named here earns no envelope refusal: the
/// operation is served and reports what it could do with the request.
fn unset_member_refusal_for(member_name: &str) -> Option<Refusal> {
    match member_name {
        // The queries a get has nothing to answer without.
        "MetricQueries" => Some(Refusal::NoDetail),
        // The trial component a put associates its metrics with.
        "TrialComponentName" => Some(Refusal::InvalidResource),
        // The data points a put has nothing to ingest without.
        "MetricData" => Some(Refusal::UnhandledInternalFailure),
        _ => None,
    }
}

impl Refusal {
    /// The status this refusal is answered at.
    fn status(&self) -> u16 {
        match self {
            Self::Unreadable(_) | Self::InvalidResource => 400,
            Self::UnhandledInternalFailure | Self::NoDetail => 500,
        }
    }

    /// The error code this refusal names.
    fn code(&self) -> &'static str {
        match self {
            Self::Unreadable(_) => SERIALIZATION_EXCEPTION,
            Self::InvalidResource => VALIDATION_EXCEPTION,
            Self::UnhandledInternalFailure | Self::NoDetail => INTERNAL_FAILURE,
        }
    }

    /// This refusal rendered in the protocol's own error envelope: its status, its code and
    /// its body shape — the member a sentence travels in differs between the three.
    fn response(&self, definition: &dyn ErasedServiceDefinition) -> Option<RtResponse> {
        let protocol = definition.protocol();
        match self {
            Self::Unreadable(message) => protocol.serialize_error(
                &Unreadable {
                    message: message.clone(),
                },
                &UNREADABLE_SCHEMA,
                self.code(),
                self.status(),
            ),
            Self::InvalidResource => protocol.serialize_error(
                &Detail {
                    message: INVALID_RESOURCE.to_string(),
                },
                &DETAIL_SCHEMA,
                self.code(),
                self.status(),
            ),
            Self::UnhandledInternalFailure => protocol.serialize_error(
                &Detail {
                    message: UNHANDLED_INTERNAL_FAILURE.to_string(),
                },
                &DETAIL_SCHEMA,
                self.code(),
                self.status(),
            ),
            Self::NoDetail => {
                protocol.serialize_error(&NoDetail, &NO_DETAIL_SCHEMA, self.code(), self.status())
            }
        }
        .ok()
    }
}

/// The `Message` member a deserialization refusal states its sentence in.
///
/// Spelled with a capital `M`, which is NOT how the framework's own refusals and this
/// service's modelled answers spell it: a client reading a deserialization refusal finds
/// the sentence under no other name.
static UNREADABLE_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#SerializationException$Message",
        "smithy.framework",
        "Message",
    ),
    ShapeType::String,
    "Message",
    0,
)
.with_json_name("Message");

/// Schema for the deserialization refusal's shape.
///
/// In the `smithy.framework` namespace for the same reason as the scaffold's synthetic
/// shapes (`crate::scaffolded`): the shape is in no service's model, so it must not collide
/// with a modelled one. The wire `__type` is the code handed to the protocol's error
/// serializer, not this id.
static UNREADABLE_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#SerializationException",
        "smithy.framework",
        "SerializationException",
    ),
    ShapeType::Structure,
    &[&UNREADABLE_MESSAGE],
);

/// The `message` member this service's other envelope refusals state their sentence in —
/// the lowercase spelling, as the framework's own refusals use.
static DETAIL_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#EnvelopeRefusal$message",
        "smithy.framework",
        "message",
    ),
    ShapeType::String,
    "message",
    0,
)
.with_json_name("message");

/// Schema for an envelope refusal that states one sentence.
static DETAIL_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#EnvelopeRefusal",
        "smithy.framework",
        "EnvelopeRefusal",
    ),
    ShapeType::Structure,
    &[&DETAIL_MESSAGE],
);

/// Schema for an envelope refusal that states NO detail: a shape with no members, so the
/// body carries only the discriminator the protocol writes.
static NO_DETAIL_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#EnvelopeRefusalWithoutDetail",
        "smithy.framework",
        "EnvelopeRefusalWithoutDetail",
    ),
    ShapeType::Structure,
    &[],
);

/// The body of a deserialization refusal: the one sentence it states, under `Message`.
#[derive(Debug, Clone)]
struct Unreadable {
    message: String,
}

impl SerializableStruct for Unreadable {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&UNREADABLE_MESSAGE, self.message.as_str())?;
        Ok(())
    }
}

/// The body of an envelope refusal that states one sentence, under `message`.
#[derive(Debug, Clone)]
struct Detail {
    message: String,
}

impl SerializableStruct for Detail {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&DETAIL_MESSAGE, self.message.as_str())?;
        Ok(())
    }
}

/// The body of an envelope refusal that states no detail: it writes no member.
#[derive(Debug, Clone)]
struct NoDetail;

impl SerializableStruct for NoDetail {
    fn serialize_members(&self, _s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        Ok(())
    }
}

/// Whether this layer answers `req` in front of the modelled operation.
///
/// Two kinds of request are answered here, and the second is why this asks the service rather
/// than only its definition:
///
/// * one whose envelope this layer refuses ([`refusal_of`]) — the refusals this module states;
/// * one NO INPUT is ever built from, which is a body that is not the JSON object an input is
///   read from: a JSON value of another class ([`SubmittedBody::NoObject`]), or text no reader
///   reads at all ([`builds_no_input`]). Such a body names no member, so this layer words no
///   refusal of its own about it — but no handler runs for such a request either, so this is
///   the only place the IAM decision every path of this crate takes first can be taken for it.
///   A caller that decision permits is served exactly as the routing table would serve it,
///   which is the framework's own rendering of the body it cannot read.
///
/// `false` for a request that names no operation this service serves: that is the router's
/// routing failure to answer.
pub(super) fn refuses(svc: &dyn Service, req: &RtRequest) -> bool {
    let Some((_, input, body)) = addressed(svc.definition(), req) else {
        return false;
    };
    match body {
        SubmittedBody::Members(members) => refusal_of(input, &members).is_some(),
        SubmittedBody::NoObject => true,
        SubmittedBody::Unread => builds_no_input(svc, req, input),
    }
}

/// What `req` addresses and what it carried, read ONCE: the operation its routing key names,
/// that operation's input shape, and what its body states ([`submitted_body`]). `None` when
/// the request names no operation this service serves.
///
/// One reading, because every layer that answers in front of the modelled operation needs the
/// same three — the authorization decision taken on the resources the body addresses as much
/// as the refusals below — and a body read twice is a body a request is charged for twice.
fn addressed<'d>(
    definition: &'d dyn ErasedServiceDefinition,
    req: &'d RtRequest,
) -> Option<(&'d str, &'static Schema, SubmittedBody)> {
    let key = definition.protocol().routing_key(req).ok()?;
    let input = super::input_schema(key)?;
    Some((key, input, submitted_body(req)))
}

/// Whether the codec builds NO input for `input` from `req` — the question that separates a
/// request a handler answers, and so decides at the IAM layer for itself, from one no handler
/// ever runs for.
///
/// Asked of the codec itself, through the protocol the request is READ with (the service's own
/// reading of a batch item, [`super::unset_members`], when it states one, else the model's):
/// the walk below is the one the generated operation takes — the input's struct read, each
/// member the body declares read as the value it is — so a body this answers `false` for is
/// one the operation goes on to read, and this layer leaves it to the operation and the
/// handler it reaches. Nothing of the walk is kept: the question is whether the read SUCCEEDS,
/// and the operation reads the body again into its own input.
///
/// Asked only of a body no reader of this layer read ([`SubmittedBody::Unread`]), because that
/// is the only body whose fate this layer cannot tell from what it already read — so a request
/// this service serves pays for one reading of its body and no more.
fn builds_no_input(svc: &dyn Service, req: &RtRequest, input: &Schema) -> bool {
    let protocol = svc
        .override_protocol()
        .unwrap_or_else(|| svc.definition().wire_protocol(req).protocol());
    let Ok(mut read) = protocol.deserialize_input(req, input) else {
        return true;
    };
    read.read_struct(input, &mut |_member, value| {
        value.read_document(&ANY_VALUE_SCHEMA).map(|_| ())
    })
    .is_err()
}

/// The shape one member's value is read under while asking whether the codec reads the body at
/// all ([`builds_no_input`]): a DOCUMENT, the shape every JSON value reads into, so the walk
/// asks only whether each value IS a value and nothing about what the member means.
///
/// In the `smithy.framework` namespace for the reason the refusal shapes above are: the shape
/// is in no service's model, so it must not collide with a modelled one.
static ANY_VALUE_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#SubmittedValue",
        "smithy.framework",
        "SubmittedValue",
    ),
    ShapeType::Document,
    &[],
);

/// This layer's refusal of a request already read, in the order the refusals are stated.
fn refusal_of(input: &Schema, members: &Document) -> Option<Refusal> {
    // The work one call may ask for is decided from the COUNT of a batch member, which is
    // read off the member and not out of its items — so it is known before any item is
    // read, and a batch past it is walked by nothing below.
    let within_the_bound = !asks_for_more_items_than_served(input, members);
    // A value that never became a value comes first: a member of the wrong JSON type is
    // not a member carrying nothing. One walk of the body in its own order, so the value
    // named is the one the request carried first at whichever depth it sits
    // ([`unreadable_value`]).
    if let Some(unreadable) = unreadable_value(input, members, within_the_bound) {
        return Some(unreadable);
    }
    if !within_the_bound {
        return Some(Refusal::UnhandledInternalFailure);
    }
    unset_member_refusal(input, members)
}

/// Whether the request carries more items in a batch member than one call of this service
/// serves ([`crate::state::MAX_ITEMS_PER_REQUEST`]).
///
/// Read off the ALREADY PARSED body, so counting costs nothing a request did not already
/// spend, and read for every list member the input declares an item shape for — so the bound
/// holds for whichever batch an operation takes.
///
/// A member the body declares twice is counted for EACH declaration, because the codec reads
/// the items of each one: what this bound is about is the work one call asks this service for,
/// which is what the body states and not only what the member ends up holding
/// ([`submitted_value`]).
fn asks_for_more_items_than_served(input: &Schema, members: &Document) -> bool {
    declared_members(input, members).any(|(member, held)| {
        member
            .member_name()
            .and_then(item_schema)
            .is_some_and(|_| {
                held.entries()
                    .is_some_and(|items| items.len() > crate::state::MAX_ITEMS_PER_REQUEST)
            })
    })
}

/// What a request's BODY states for the layers that answer in front of the modelled operation.
enum SubmittedBody {
    /// The members the body carries: the object it is, or no member at all for the request
    /// that states nothing.
    Members(Document),
    /// A JSON value of another class. It declares no member, so it names no member of an input
    /// and no member of it can be named either — and no input is read from it, because an
    /// input is read from an object.
    NoObject,
    /// Text this layer read no JSON document from. Whether an input is built from it is the
    /// codec's own reading ([`builds_no_input`]), which is more lenient than this one.
    Unread,
}

/// What `req`'s body states ([`SubmittedBody`]).
///
/// Read as the DOCUMENT it arrived as (`service_common::ordered_json`, the workspace's one
/// reading of a JSON document that keeps its members where the text put them), because this
/// layer words a refusal from the FIRST value of the body that earns one and so has to walk
/// the body in the order the request carries it. A general-purpose JSON value is a SORTED map
/// unless the whole build resolves its reader's ordering feature, so a body walked through one
/// is walked in lexicographic order and the member a refusal names would be decided by how the
/// keys spell rather than by what the request sent — and differently in two builds.
///
/// A request with no body at all carries no member rather than being unreadable: it is the
/// request that states nothing, which is what the unset-member rules below answer. A body that
/// is not UTF-8 text is no JSON document either, so it is as unread here as text that does not
/// parse.
fn submitted_body(req: &RtRequest) -> SubmittedBody {
    let bytes = req.body().bytes().unwrap_or_default();
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return SubmittedBody::Members(Document::Object(Vec::new()));
    }
    match ::std::str::from_utf8(bytes).map(Document::read) {
        Ok(Ok(members @ Document::Object(_))) => SubmittedBody::Members(members),
        Ok(Ok(_)) => SubmittedBody::NoObject,
        Ok(Err(_)) | Err(_) => SubmittedBody::Unread,
    }
}

/// The quoted values this protocol's JSON codec reads a float from, as it names them
/// (`vendor/smithy-schema-server/src/json.rs`: "only `Infinity`, `-Infinity`, `NaN` can
/// represent a float as a string").
const NON_FINITE_TEXTS: &[&str] = &["NaN", "Infinity", "-Infinity"];

/// Whether a JSON value can be READ into the member it is bound to — the question that
/// separates a value the codec never turned into a value at all from one that was read and
/// then resolved per item.
///
/// It is the workspace's one statement of that question
/// (`service_common::json_wire_values::reads_as`), which answers it from the JSON CLASS and
/// the member's shape type alone, corrected for the two KINDS of member whose WIRE FORM
/// decides it and which that rule therefore leaves to the protocol:
///
/// * a float member reads from a quoted non-finite number ([`NON_FINITE_TEXTS`]) and from no
///   other text. Such a point IS read — and then reported at its own index, because no
///   finite measurement came of it — while a float member holding any other text never
///   became a value at all.
/// * a timestamp member reads from a string only when that string parses in the format bound
///   to that member ([`reads_as_instant`]); the general rule admits every string, because
///   `@timestampFormat` decides which, and this is where that format is read.
///
/// Both corrections ask what this protocol's codec asks, so a value this layer calls
/// readable is one the codec goes on to read.
fn reads_into(member: &Schema, held: &Document) -> bool {
    if matches!(member.shape_type(), ShapeType::Timestamp) {
        return reads_as_instant(member, held);
    }
    if ::service_common::json_wire_values::reads_as(member.shape_type(), &held.class_value()) {
        return true;
    }
    matches!(
        member.shape_type(),
        ShapeType::Float | ShapeType::Double | ShapeType::BigDecimal
    ) && held
        .text()
        .is_some_and(|text| NON_FINITE_TEXTS.contains(&text))
}

/// Whether a JSON value became an INSTANT in the timestamp member it is bound to.
///
/// JSON `null` is absence rather than a class, and a number is the epoch a timestamp reads
/// from whatever format is bound to it. A string became an instant exactly when it PARSES in
/// that format — the same call the codec makes to read it
/// (`vendor/smithy-schema-server/src/json.rs`'s `read_timestamp`), so the two cannot
/// disagree about which text is an instant and a string the codec never turned into one is
/// refused here as the deserialization failure it is rather than inside the operation.
fn reads_as_instant(member: &Schema, held: &Document) -> bool {
    match held {
        Document::Null | Document::Number(_) => true,
        Document::Text(text) => DateTime::from_str(text, instant_format(member)).is_ok(),
        _ => false,
    }
}

/// The form a timestamp member's text is read in: the `@timestampFormat` the model binds to
/// the member, and for a member the model binds none to, this protocol's default for a
/// timestamp in a JSON body — the epoch second it falls in.
///
/// Resolved off the member SCHEMA, the one thing the codec itself reads the format out of,
/// so a member the model later gives a format to is judged in that format without a change
/// here.
fn instant_format(member: &Schema) -> Format {
    match member.timestamp_format().map(|carried| carried.format()) {
        Some(TimestampFormat::DateTime) => Format::DateTime,
        Some(TimestampFormat::HttpDate) => Format::HttpDate,
        Some(TimestampFormat::EpochSeconds) | None => Format::EpochSeconds,
    }
}

/// The first value the request carries that the member it is bound to cannot be read from, as
/// the refusal it earns — at the body's own top level and inside a batch item alike.
///
/// FIRST is the order the request CARRIES its values in ([`declared_members`]), which is the
/// order the codec itself reads them in: ONE walk of the body, so a value nested in a batch
/// item is judged where that batch is declared rather than after every member of the body's
/// top level. A body whose first unreadable value sits in an item is therefore refused for
/// that value even when a member declared after the batch is unreadable too — the codec,
/// reading the body in its own order, would have stopped at the item first. A key naming no
/// member of the shape it is read against is ignored, exactly as the codec ignores it.
///
/// `into_items` is whether the items of a batch are read at all: walking them is per-item
/// work, so it is asked only for a call within the bound on how much work one call may ask for
/// ([`asks_for_more_items_than_served`]), and a batch past that bound is refused for its size
/// without any of its items being looked at.
fn unreadable_value(input: &Schema, members: &Document, into_items: bool) -> Option<Refusal> {
    declared_members(input, members).find_map(|(member, held)| {
        if !reads_into(member, held) {
            return Some(Refusal::Unreadable(unexpected_json_type(held)));
        }
        if into_items {
            return unreadable_in_items(member, held);
        }
        None
    })
}

/// The first value carried by an ITEM of one batch member that the member it is bound to
/// cannot be read from, as the refusal it earns, or `None` for a member that is no batch of
/// this service's.
///
/// FIRST again in the order the request carries them: the items in the order the batch lists
/// them, and within an item the order that item declares its own members in. The members of
/// an item are as deep as this service's inputs nest. A key naming no member of the item
/// shape is ignored, exactly as the codec ignores it.
fn unreadable_in_items(member: &Schema, held: &Document) -> Option<Refusal> {
    let item = item_schema(member.member_name()?)?;
    held.entries()?.iter().find_map(|element| match element {
        // An item that is not an object cannot be read as the shape it is bound to.
        Document::Object(_) => declared_members(item, element).find_map(|(field, held)| {
            (!reads_into(field, held)).then(|| Refusal::Unreadable(unexpected_json_type(held)))
        }),
        Document::Null => None,
        other => Some(Refusal::Unreadable(unexpected_json_type(other))),
    })
}

/// The values of `submitted` that `shape` declares a member for, each with that member's
/// own schema, in the order the request carries them.
///
/// The ORDER is the submitted document's own, at every depth, because that is what
/// `submitted` is ([`submitted_body`] reads the body as the document it arrived as): a
/// pass that words a refusal from the first value earning one names the value the request
/// stated first, in this build and in every other. A key the body declares twice is walked
/// twice, as the text carries it.
///
/// This module's ONE pairing of a body key to a member: the rule itself — a member's wire
/// name is its `@jsonName` when the model gives one, else its Smithy member name — is the
/// workspace's single statement of it (`service_common::json_wire_values`), so every pass
/// of this layer reads a key the way the codec reads it.
fn declared_members<'s, 'a>(
    shape: &'s Schema,
    submitted: &'a Document,
) -> impl DoubleEndedIterator<Item = (&'s Schema, &'a Document)> {
    submitted
        .members()
        .unwrap_or_default()
        .iter()
        .filter_map(move |(key, held)| {
            Some((
                ::service_common::json_wire_values::member_by_wire_name(shape, key)?,
                held,
            ))
        })
}

/// The value the request carries for the member of `shape` the model names `member_name` —
/// the one value the CODEC assigns that member — or `None` when the body states none.
///
/// A body may declare a member's wire name MORE THAN ONCE, and the codec assigns the member
/// once per declaration it reads a value from, so what the operation is handed is the LAST
/// declaration carrying a value: a declaration whose value is JSON `null` carries nothing and
/// leaves whatever an earlier one assigned in place, which is how this service reads a `null`
/// member at every depth ([`super::unset_members`]). Reading a repeated key that way is what
/// keeps this layer judging the value the operation receives — a layer that judged another
/// declaration would refuse a call the operation would serve, or admit one it would not.
///
/// Paired through [`declared_members`], so WHICH key names a member is read one way in this
/// module: a member found here is the same member the unreadable passes above judge, and a
/// member the model later gives another wire name is followed by both or by neither.
pub(super) fn submitted_value<'a>(
    shape: &Schema,
    submitted: &'a Document,
    member_name: &str,
) -> Option<&'a Document> {
    declared_members(shape, submitted)
        .filter_map(|(member, held)| {
            (member.member_name() == Some(member_name) && !matches!(held, Document::Null))
                .then_some(held)
        })
        .next_back()
}

/// The refusal earned by the first member of `input` that
/// [`unset_member_refusal_for`] names and the request carries no value for, in the order
/// the shape declares its members.
fn unset_member_refusal(input: &Schema, members: &Document) -> Option<Refusal> {
    input.members().iter().find_map(|member| {
        let name = member.member_name()?;
        let refusal = unset_member_refusal_for(name)?;
        carries_no_value(submitted_value(input, members, name)).then_some(refusal)
    })
}

/// Whether the request carries NO value for a member: the body declares no key carrying one
/// ([`submitted_value`]), its value is JSON `null`, or it is an empty collection or blank
/// text — a list with no element and a name with no non-blank character state no more than an
/// absent member does.
///
/// Blank text is read by [`super::member_text::states_no_value`], this service's one
/// reading of that question, so every layer that judges a string reads one of these the
/// same way.
///
/// A value of another JSON class is a value (one the member may not be readable from, which
/// [`unreadable_value`] answers first).
fn carries_no_value(held: Option<&Document>) -> bool {
    match held {
        None | Some(Document::Null) => true,
        Some(Document::List(entries)) => entries.is_empty(),
        Some(Document::Text(text)) => super::member_text::states_no_value(text),
        Some(_) => false,
    }
}

/// The refusal a caller IAM does not allow is owed, in place of anything this layer judged
/// about the request, or `None` when IAM allows the call.
///
/// The decision is the one every handler of this crate takes first — the action is the
/// operation the request reached, the resources are the ones the submitted body addresses —
/// and it is taken through `crate::service::authorization`, the one place this crate states
/// it, in ONE call that resolves the caller and reads its policies once for every resource.
/// The refusal is rendered through the protocol's own error serializer, so an unauthorized
/// caller reads the same status, code and sentence here as from either handler.
///
/// It reads the members [`addressed`] already parsed, so taking this decision reads the body
/// no second time.
fn authorization_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    definition: &dyn ErasedServiceDefinition,
    operation: &str,
    members: &Document,
    ctx: &OperationContext<'_>,
) -> Option<RtResponse> {
    let resources = crate::service::authorization::resources_submitted(ctx, operation, members);
    let denial = crate::service::authorization::refusal(engine, ctx, operation, &resources)?;
    definition
        .protocol()
        .serialize_error(
            &crate::scaffolded::AccessDeniedException::new(denial),
            &crate::scaffolded::ACCESS_DENIED_SCHEMA,
            crate::scaffolded::ACCESS_DENIED_CODE,
            crate::scaffolded::ACCESS_DENIED_STATUS,
        )
        .ok()
}

/// The operation this service serves for a request its envelope refuses.
///
/// An [`ErasedOperation`] rather than a response built in `Service::override_operation`,
/// because that seam hands the router a BORROWED operation. The refusal itself is re-derived
/// from the same request the router passes back into [`ErasedOperation::run`], so one value
/// serves every such request; what it does hold is the shared engine, because the
/// authorization decision it takes in front of that refusal reads the caller's own identity
/// and policies out of it — the same engine, reached the same way, as each handler's.
pub(super) struct RefusedEnvelope<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> RefusedEnvelope<Eng> {
    /// Build it from the shared engine, as `EmulatedService::new` builds every other part of
    /// this service.
    pub(super) fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: Send + Sync + 'static> ErasedOperation for RefusedEnvelope<Eng> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        let definition = svc.definition();
        // What the request addresses and what it carried, read ONCE for both the decision
        // below and the refusal after it.
        let read = addressed(definition, req);
        // IAM first, as AWS decides it in front of the service: a request this gate refuses
        // never reached the service, so it is told nothing about what it named and nothing of
        // this layer's own judgement of it is worded. A request whose body carried no member
        // to read a reference from addresses no resource this service can name, so it is
        // decided against the wildcard IAM writes for one, exactly as a request that states
        // nothing is (`crate::service::authorization::refusal`). A request that named no
        // operation of this service names no action to decide: the paths below answer it.
        let no_members = Document::Object(Vec::new());
        if let Some((operation, _, body)) = read.as_ref() {
            let members = match body {
                SubmittedBody::Members(members) => members,
                SubmittedBody::NoObject | SubmittedBody::Unread => &no_members,
            };
            if let Some(denied) =
                authorization_refusal(&*self.engine, definition, operation, members, ctx)
            {
                return Box::pin(std::future::ready(denied));
            }
        }
        // The same decision `Service::override_operation` made, re-derived from the same
        // request: this operation is reached only when it answered `Some`, so a refusal this
        // layer words is found again. A request claimed for the decision alone — one no
        // member could be read from, which this layer refuses nothing for — falls through
        // here, and so is served exactly as the generated routing table would serve it: the
        // framework's own rendering of a body it cannot read stands.
        let refused = read
            .and_then(|(_, input, body)| match body {
                SubmittedBody::Members(members) => refusal_of(input, &members),
                SubmittedBody::NoObject | SubmittedBody::Unread => None,
            })
            .and_then(|refusal| refusal.response(definition));
        match refused {
            Some(response) => Box::pin(std::future::ready(response)),
            None => match definition
                .protocol()
                .routing_key(req)
                .ok()
                .and_then(|key| definition.routing_table().get(key))
            {
                Some(op) => op.run(svc, req, ctx),
                None => Box::pin(std::future::ready(
                    definition.routing_error_response(req),
                )),
            },
        }
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // `None` is "defer to the modelled operation the routing key names", so a request
        // this layer refuses is authenticated exactly as the operation it addressed is: an
        // unserviceable envelope is no reason to answer an unsigned caller.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    /// One submitted value as this layer reads it: the document that value's own JSON text
    /// is. For a value whose member ORDER a case is about, [`as_body`] reads the body's TEXT
    /// instead — a value built through a general-purpose JSON value has already lost it.
    fn as_submitted(value: &Value) -> Document {
        Document::read(&value.to_string())
            .unwrap_or_else(|error| panic!("the case states a JSON value, got {error}"))
    }

    /// One submitted BODY as this layer reads it: from its own TEXT, so the order a case
    /// writes its members in is the order the request carries them.
    fn as_body(text: &str) -> Document {
        Document::read(text)
            .unwrap_or_else(|error| panic!("the case states a JSON body, got {error}"))
    }

    /// The one walk of the body [`refusal_of`] takes for a call within the item bound: the
    /// body in its own order at both depths. The bound itself, which decides whether a
    /// batch's items are read at all, is pinned on the wire by the precedence suite in this
    /// crate's integration tests.
    fn unreadable_member(input: &Schema, members: &Document) -> Option<Refusal> {
        unreadable_value(input, members, true)
    }

    /// RULE: a member earns its refusal when the request carries no value for it, and a
    /// value of any other class is a value.
    #[test]
    fn a_member_carries_no_value_when_it_is_absent_empty_or_blank() {
        // (case, the value held, carries no value)
        let rows: [(&str, Option<Value>, bool); 9] = [
            ("absent", None, true),
            ("null", Some(json!(null)), true),
            ("an empty list", Some(json!([])), true),
            ("a list with an element", Some(json!([{}])), false),
            ("the empty string", Some(json!("")), true),
            ("blank text", Some(json!("   ")), true),
            ("a name", Some(json!("tc-1")), false),
            ("a number", Some(json!(0)), false),
            ("an object", Some(json!({})), false),
        ];
        for (case, held, expected) in rows {
            let submitted = held.as_ref().map(as_submitted);
            let actual = carries_no_value(submitted.as_ref());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected carries_no_value == {expected}, got {actual}"
            );
        }
    }

    /// RULE: the sentence refusing an unreadable value names the CLASS of JSON that
    /// arrived and then the fixed text, so it never carries the value or grows with it.
    #[test]
    fn the_unreadable_sentence_names_the_json_class() {
        // (case, the submitted value, the sentence)
        let rows: [(&str, Value, String); 6] = [
            (
                "a string",
                json!("STRING_VALUE"),
                format!("STRING_VALUE{UNEXPECTED_JSON_TYPE}"),
            ),
            (
                "another string",
                json!("not-a-number"),
                format!("STRING_VALUE{UNEXPECTED_JSON_TYPE}"),
            ),
            ("a number", json!(7), format!("NUMBER_VALUE{UNEXPECTED_JSON_TYPE}")),
            (
                "a flag",
                json!(true),
                format!("BOOLEAN_VALUE{UNEXPECTED_JSON_TYPE}"),
            ),
            (
                "a list",
                json!([1, 2]),
                format!("ARRAY_VALUE{UNEXPECTED_JSON_TYPE}"),
            ),
            (
                "an object",
                json!({"MetricName": "loss"}),
                format!("OBJECT_VALUE{UNEXPECTED_JSON_TYPE}"),
            ),
        ];
        for (case, value, expected) in rows {
            let actual = unexpected_json_type(&as_submitted(&value));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: which refusal a member earns is a fact about the MEMBER, and each carries its
    /// own status and error code.
    #[test]
    fn every_envelope_refusal_has_its_own_status_and_code() {
        // (case, the refusal, its status, its code)
        let rows: [(&str, Refusal, u16, &str); 4] = [
            (
                "an unreadable member",
                Refusal::Unreadable("x".to_string()),
                400,
                SERIALIZATION_EXCEPTION,
            ),
            (
                "no trial component",
                Refusal::InvalidResource,
                400,
                VALIDATION_EXCEPTION,
            ),
            (
                "no metric data",
                Refusal::UnhandledInternalFailure,
                500,
                INTERNAL_FAILURE,
            ),
            ("no queries", Refusal::NoDetail, 500, INTERNAL_FAILURE),
        ];
        for (case, refusal, status, code) in rows {
            assert_eq!(
                refusal.status(),
                status,
                "case {case:?}: expected status {status}, got {}",
                refusal.status()
            );
            assert_eq!(
                refusal.code(),
                code,
                "case {case:?}: expected code {code}, got {}",
                refusal.code()
            );
        }
    }

    /// RULE: the refusal is about a member the addressed input declares, and the body's own
    /// top level is all that is read.
    #[test]
    fn the_refusal_is_about_a_member_the_input_declares() {
        let get = crate::ops::types::BATCH_GET_METRICS_INPUT_SCHEMA;
        let put = crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA;
        let object = |body: Value| {
            let submitted = as_submitted(&body);
            assert!(
                submitted.is_object(),
                "the test bodies are objects, got {submitted}"
            );
            submitted
        };

        assert_eq!(
            unreadable_member(put, &object(json!({"MetricData": "STRING_VALUE"}))),
            Some(Refusal::Unreadable(format!(
                "STRING_VALUE{UNEXPECTED_JSON_TYPE}"
            ))),
            "a string bound to the list member is unreadable"
        );
        assert_eq!(
            unreadable_member(
                put,
                &object(json!({"MetricData": [{"MetricName": "loss", "Value": "not-a-number"}]}))
            ),
            Some(Refusal::Unreadable(format!(
                "STRING_VALUE{UNEXPECTED_JSON_TYPE}"
            ))),
            "a value nested in a batch item is read against the shape it is bound to"
        );
        assert_eq!(
            unreadable_member(put, &object(json!({"MetricData": ["STRING_VALUE"]}))),
            Some(Refusal::Unreadable(format!(
                "STRING_VALUE{UNEXPECTED_JSON_TYPE}"
            ))),
            "an item that is not an object cannot be read as the shape it is bound to"
        );
        assert_eq!(
            unreadable_member(
                put,
                &object(json!({"MetricData": [{"MetricName": "loss", "Timestamp": "1700000000", "Value": 1.0, "Unmodelled": []}]}))
            ),
            None,
            "an instant reads from text its bound format parses, a value from a number, and \
             an unmodelled key is ignored"
        );
        assert_eq!(
            unreadable_member(
                put,
                &object(json!({"MetricData": [{"MetricName": "loss", "Timestamp": "2026-01-01T00:00:00Z", "Value": 1.0}]}))
            ),
            Some(Refusal::Unreadable(format!(
                "STRING_VALUE{UNEXPECTED_JSON_TYPE}"
            ))),
            "text the format bound to the member does not parse never became an instant"
        );
        assert_eq!(
            unreadable_member(put, &object(json!({"MetricData": [], "Unmodelled": 7}))),
            None,
            "a list bound to the list member reads, and an unmodelled key is ignored"
        );
        assert_eq!(
            unset_member_refusal(get, &object(json!({}))),
            Some(Refusal::NoDetail),
            "a get that carries no queries states no detail"
        );
        assert_eq!(
            unset_member_refusal(
                get,
                &object(json!({"MetricQueries": [{"MetricName": "loss"}]}))
            ),
            None,
            "a get carrying a query is served, however little the query says"
        );
        assert_eq!(
            unset_member_refusal(put, &object(json!({"MetricData": [{"Value": 1.0}]}))),
            Some(Refusal::InvalidResource),
            "a put that names no trial component is refused as an invalid resource"
        );
        assert_eq!(
            unset_member_refusal(put, &object(json!({"TrialComponentName": "tc-1"}))),
            Some(Refusal::UnhandledInternalFailure),
            "a put that carries no data is an unhandled internal failure"
        );
        assert_eq!(
            unset_member_refusal(
                put,
                &object(json!({"TrialComponentName": "tc-1", "MetricData": [{"Value": 1.0}]}))
            ),
            None,
            "a put carrying both is served, however little the point says"
        );
    }

    /// RULE: a member a body declares more than once states ONE value — the value the codec
    /// assigns it, which is the LAST declaration carrying a value, a declaration of JSON
    /// `null` carrying none — so every pass of this layer judges the value the operation
    /// receives.
    ///
    /// The rows span what the rule generalises over: which member repeats and what it holds
    /// (a name, either batch), which declaration states a value (each order of the pair, so
    /// a pass reading the first declaration answers the other way round on at least one
    /// row), how many declarations there are, and a key that names no member at all.
    #[test]
    fn a_member_declared_more_than_once_states_the_value_the_codec_assigns() {
        let get = crate::ops::types::BATCH_GET_METRICS_INPUT_SCHEMA;
        let put = crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA;
        // (case, the addressed input, the body as its text, the member, the value it states)
        let rows: &[(&str, &Schema, &str, &str, Option<&str>)] = &[
            (
                "one declaration",
                put,
                r#"{"TrialComponentName": "tc-1"}"#,
                "TrialComponentName",
                Some(r#""tc-1""#),
            ),
            (
                "no declaration at all",
                put,
                r#"{"MetricData": []}"#,
                "TrialComponentName",
                None,
            ),
            (
                "a key naming no member of the shape",
                put,
                r#"{"trialComponentName": "tc-1"}"#,
                "TrialComponentName",
                None,
            ),
            (
                "a name stating nothing declared last",
                put,
                r#"{"TrialComponentName": "tc-1", "TrialComponentName": ""}"#,
                "TrialComponentName",
                Some(r#""""#),
            ),
            (
                "a name declared after one stating nothing",
                put,
                r#"{"TrialComponentName": "", "TrialComponentName": "tc-1"}"#,
                "TrialComponentName",
                Some(r#""tc-1""#),
            ),
            (
                "three declarations",
                put,
                r#"{"TrialComponentName": "tc-1", "TrialComponentName": "   ",
                    "TrialComponentName": "tc-2"}"#,
                "TrialComponentName",
                Some(r#""tc-2""#),
            ),
            (
                "a null declared last carries nothing",
                put,
                r#"{"TrialComponentName": "tc-1", "TrialComponentName": null}"#,
                "TrialComponentName",
                Some(r#""tc-1""#),
            ),
            (
                "a name declared after a null one",
                put,
                r#"{"TrialComponentName": null, "TrialComponentName": "tc-1"}"#,
                "TrialComponentName",
                Some(r#""tc-1""#),
            ),
            (
                "every declaration is null",
                put,
                r#"{"TrialComponentName": null, "TrialComponentName": null}"#,
                "TrialComponentName",
                None,
            ),
            (
                "an empty batch declared last",
                put,
                r#"{"MetricData": [{"Value": 1.0}], "MetricData": []}"#,
                "MetricData",
                Some("[]"),
            ),
            (
                "a batch declared after an empty one",
                put,
                r#"{"MetricData": [], "MetricData": [{"Value": 1.0}]}"#,
                "MetricData",
                Some(r#"[{"Value":1.0}]"#),
            ),
            (
                "a null batch declared last carries nothing",
                get,
                r#"{"MetricQueries": [{"MetricName": "loss"}], "MetricQueries": null}"#,
                "MetricQueries",
                Some(r#"[{"MetricName":"loss"}]"#),
            ),
            (
                "an empty batch of queries declared last",
                get,
                r#"{"MetricQueries": [{"MetricName": "loss"}], "MetricQueries": []}"#,
                "MetricQueries",
                Some("[]"),
            ),
        ];
        for (case, input, body, member, expected) in rows {
            let submitted = as_body(body);
            let actual = submitted_value(input, &submitted, member).map(Document::compact);
            assert_eq!(
                actual.as_deref(),
                *expected,
                "case {case:?}: expected the member to state {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a body carrying SEVERAL values their members cannot be read from is refused for
    /// the value the request carries FIRST — the order the body's own text declares its
    /// members in, at the body's top level and inside a batch item alike — and never an order
    /// the keys happen to sort in.
    ///
    /// One walk of the body decides it, so a row may state its unreadable values at ONE depth
    /// or across two: a value inside a batch item is judged where the batch is declared.
    ///
    /// The rows span what the rule generalises over: which of the members comes first (each
    /// order of the same two values, so a sorted walk or a walk by depth names the other one
    /// in at least one direction), the class of the value named, the depth it sits at (the
    /// body's own members, an item of either operation's batch, and the two depths against
    /// each other), how many unreadable values the body carries, and which ITEM of a batch
    /// carries the first one.
    #[test]
    fn the_refusal_names_the_first_unreadable_value_the_request_carries() {
        let get = crate::ops::types::BATCH_GET_METRICS_INPUT_SCHEMA;
        let put = crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA;
        // (case, the addressed input, the body as its text, the class the sentence names)
        let rows: &[(&str, &Schema, &str, &str)] = &[
            (
                "two members of the body, the one carried first naming no list",
                put,
                r#"{"TrialComponentName": 7, "MetricData": true}"#,
                "NUMBER_VALUE",
            ),
            (
                "the same two values the other way round",
                put,
                r#"{"MetricData": true, "TrialComponentName": 7}"#,
                "BOOLEAN_VALUE",
            ),
            (
                "an unmodelled key carried before both of them states nothing",
                put,
                r#"{"Unmodelled": 7, "TrialComponentName": [], "MetricData": true}"#,
                "ARRAY_VALUE",
            ),
            (
                "a point's two values, the one carried first being no measurement",
                put,
                r#"{"TrialComponentName": "tc-1",
                    "MetricData": [{"Value": "x", "Timestamp": true}]}"#,
                "STRING_VALUE",
            ),
            (
                "the same point's values the other way round",
                put,
                r#"{"TrialComponentName": "tc-1",
                    "MetricData": [{"Timestamp": true, "Value": "x"}]}"#,
                "BOOLEAN_VALUE",
            ),
            (
                "a readable value carried before two unreadable ones",
                put,
                r#"{"TrialComponentName": "tc-1",
                    "MetricData": [{"MetricName": "loss", "Step": 1.5, "Value": []}]}"#,
                "NUMBER_VALUE",
            ),
            (
                "the first unreadable value sits in the second item of the batch",
                put,
                r#"{"TrialComponentName": "tc-1",
                    "MetricData": [{"MetricName": "loss", "Timestamp": 1700000000, "Value": 1.0},
                                   {"Value": [], "Timestamp": "no"}]}"#,
                "ARRAY_VALUE",
            ),
            (
                "a point's value carried before an unreadable member of the body itself",
                put,
                r#"{"MetricData": [{"MetricName": "loss", "Value": "x"}],
                    "TrialComponentName": 7}"#,
                "STRING_VALUE",
            ),
            (
                "the same two faults with the body's own member carried first",
                put,
                r#"{"TrialComponentName": 7,
                    "MetricData": [{"MetricName": "loss", "Value": "x"}]}"#,
                "NUMBER_VALUE",
            ),
            (
                "a query's two values, the one carried first being no instant",
                get,
                r#"{"MetricQueries": [{"Start": "not-a-number", "MetricName": 7}]}"#,
                "STRING_VALUE",
            ),
            (
                "three unreadable values of one query",
                get,
                r#"{"MetricQueries": [{"XAxisType": [], "Period": 7, "MetricName": false}]}"#,
                "ARRAY_VALUE",
            ),
        ];
        for (case, input, body, class) in rows {
            let actual = unreadable_member(input, &as_body(body));
            let expected = Some(Refusal::Unreadable(format!(
                "{class}{UNEXPECTED_JSON_TYPE}"
            )));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A timestamp member carrying `format`, built as a model-driven member schema is, so
    /// the question under test is read off the SCHEMA rather than off this service's one
    /// model.
    const fn timestamp_member(format: Option<TimestampFormat>) -> Schema {
        let member = Schema::new_member(
            ShapeId::from_static("smithy.framework#Probe$Instant", "smithy.framework", "Instant"),
            ShapeType::Timestamp,
            "Instant",
            0,
        );
        match format {
            Some(format) => member.with_timestamp_format(format),
            None => member,
        }
    }

    /// RULE: a value became an instant in a timestamp member when the codec can read it
    /// there — a number or `null` whatever format is bound to the member, and text only in
    /// the format that IS bound to it (the protocol's epoch second when the model binds
    /// none).
    ///
    /// The rows span every format a member can carry against each class of value and each
    /// published spelling of an instant, so the rule is keyed to the member's format rather
    /// than to the one timestamp this service's model declares.
    #[test]
    fn a_timestamp_reads_the_text_the_format_bound_to_it_parses() {
        // The three spellings, one per `@timestampFormat` the trait admits
        // (`aws_smithy_schema::traits::TimestampFormat`), of one instant.
        let epoch_seconds = "1700000000";
        let date_time = "2023-11-14T22:13:20Z";
        let http_date = "Tue, 14 Nov 2023 22:13:20 GMT";
        // (case, the format bound to the member, the value held, reads into it)
        let rows: [(&str, Option<TimestampFormat>, Value, bool); 21] = [
            ("no format: a number is the epoch", None, json!(7), true),
            ("no format: a fraction of a second", None, json!(7.5), true),
            ("no format: null is absence", None, json!(null), true),
            ("no format: epoch text", None, json!(epoch_seconds), true),
            ("no format: date-time text", None, json!(date_time), false),
            ("no format: http-date text", None, json!(http_date), false),
            ("no format: text that is no instant", None, json!("not-a-time"), false),
            ("no format: a flag", None, json!(true), false),
            ("no format: a list", None, json!([7]), false),
            ("no format: an object", None, json!({"secs": 7}), false),
            (
                "epoch-seconds: epoch text",
                Some(TimestampFormat::EpochSeconds),
                json!(epoch_seconds),
                true,
            ),
            (
                "epoch-seconds: date-time text",
                Some(TimestampFormat::EpochSeconds),
                json!(date_time),
                false,
            ),
            (
                "date-time: date-time text",
                Some(TimestampFormat::DateTime),
                json!(date_time),
                true,
            ),
            (
                "date-time: epoch text",
                Some(TimestampFormat::DateTime),
                json!(epoch_seconds),
                false,
            ),
            (
                "date-time: http-date text",
                Some(TimestampFormat::DateTime),
                json!(http_date),
                false,
            ),
            (
                "date-time: a number is still the epoch",
                Some(TimestampFormat::DateTime),
                json!(7),
                true,
            ),
            (
                "http-date: http-date text",
                Some(TimestampFormat::HttpDate),
                json!(http_date),
                true,
            ),
            (
                "http-date: date-time text",
                Some(TimestampFormat::HttpDate),
                json!(date_time),
                false,
            ),
            (
                "http-date: epoch text",
                Some(TimestampFormat::HttpDate),
                json!(epoch_seconds),
                false,
            ),
            (
                "http-date: a number is still the epoch",
                Some(TimestampFormat::HttpDate),
                json!(7),
                true,
            ),
            (
                "http-date: null is absence",
                Some(TimestampFormat::HttpDate),
                json!(null),
                true,
            ),
        ];
        for (case, format, held, expected) in rows {
            let member = timestamp_member(format);
            let actual = reads_into(&member, &as_submitted(&held));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected reads_into == {expected}, got {actual}"
            );
        }
    }

    /// RULE: one call serves at most [`crate::state::MAX_ITEMS_PER_REQUEST`] items of a
    /// batch, whichever member carries them; a request past that bound is refused before any
    /// item of it is read.
    #[test]
    fn a_request_past_the_item_bound_is_refused_before_anything_is_read() {
        let served = crate::state::MAX_ITEMS_PER_REQUEST;
        // (case, the addressed input, the member, how many items, refused)
        let rows: [(&str, &Schema, &str, usize, bool); 6] = [
            (
                "queries at the bound",
                crate::ops::types::BATCH_GET_METRICS_INPUT_SCHEMA,
                "MetricQueries",
                served,
                false,
            ),
            (
                "one query past it",
                crate::ops::types::BATCH_GET_METRICS_INPUT_SCHEMA,
                "MetricQueries",
                served + 1,
                true,
            ),
            (
                "points at the bound",
                crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA,
                "MetricData",
                served,
                false,
            ),
            (
                "one point past it",
                crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA,
                "MetricData",
                served + 1,
                true,
            ),
            (
                "far past it",
                crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA,
                "MetricData",
                served * 10,
                true,
            ),
            (
                "the batch the model's own maximum admits",
                crate::ops::types::BATCH_PUT_METRICS_INPUT_SCHEMA,
                "MetricData",
                10,
                false,
            ),
        ];
        for (case, input, member, items, expected) in rows {
            let body = Document::Object(vec![(
                member.to_string(),
                Document::List(vec![Document::Object(Vec::new()); items]),
            )]);
            let actual = asks_for_more_items_than_served(input, &body);
            assert_eq!(
                actual, expected,
                "case {case:?} ({items} item(s)): expected refused == {expected}, got {actual}"
            );
        }
    }
}
