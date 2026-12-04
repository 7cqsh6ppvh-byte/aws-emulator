// SPDX-License-Identifier: CC0-1.0

//! How this control plane READS a value an ENUMERATED member's own value set does not list:
//! as no value for that member at all.
//!
//! # The rule
//!
//! A member of a request body whose target is an enumerated type carries one of the values
//! that type declares; a string that is none of them names nothing this API has a reading
//! for, and the recorded service does not refuse the call over it — it SERVES the call as
//! one that left the member unstated. So the member's own documented reading of carrying
//! nothing applies: a create takes the value the service supplies for an unstated member
//! (`Integration$PassthroughBehavior` WHEN_NO_MATCH, `Integration$ConnectionType` INTERNET,
//! `Api$IpAddressType` ipv4, `Route$AuthorizationType` NONE, `RouteSettings$LoggingLevel`
//! OFF), a patch leaves the stored value exactly as it was, and a member the model makes
//! `@required` is refused the way an ABSENT one is — the same refusal, because to this API
//! the two requests state the same thing.
//!
//! It is the MEMBER'S TYPE's reading, not one operation's or one enum's: every enumerated
//! member of every operation of this service is read this way, at every nesting level the
//! body carries one — a member at the top of a create, one inside a settings structure, one
//! inside an entry of a map of them — which is what keeps a create, its patch and the nested
//! blocks from reading the same spelling three ways. `ContentHandlingStrategy` is one such
//! member: "If this property is not defined, the response payload will be passed through
//! from the integration response to the route response or method response without
//! modification" (`smithy_query(query="doc", shape="UpdateIntegrationResponseRequest",
//! member="ContentHandlingStrategy")`) states in as many words what carrying nothing means
//! there, and every other enumerated member has such a reading too.
//!
//! # Why the reading lives at the protocol seam
//!
//! A member is judged against its enum's value set by the framework's validating walk
//! (`aws_smithy_schema_server::constraints`), which runs after the body is deserialized and
//! BEFORE any handler — so a handler cannot decide this: the request was already refused
//! `400 BadRequestException` with nothing stored. The walk judges the value the
//! DESERIALIZER produced, so the one place to state what such a value names is the protocol
//! seam [`crate::service`] already owns, the same seam
//! `services/service-com-amazonaws-eks-awswesleyfrontend/src/service/lenient_json.rs` reads
//! its own enum-backed members at, for the same reason.
//!
//! The value set is the one the MEMBER'S OWN SCHEMA declares, so the reading cannot drift
//! from the model: a value the model lists is handed on untouched and judged exactly as
//! before, and nothing else about either walk changes — every other constrained member of
//! this model (the numeric windows, the length bounds) is judged by its own declared
//! constraint. A member whose constraint this service judges ITSELF carries no value set on
//! its schema and so is not read here at all: `CreateAuthorizerRequest$AuthorizerType` is the
//! one such member, because every sentence API Gateway refuses an authorizer type with is
//! worded from the parent api's protocol, which only a handler reads
//! (`crate::state::authorizer_type`). A value that is no string at all is no enumerated value
//! and no reading of one either: it is left to the codec, which refuses it in the words it
//! already uses, and so is a member the body states with `null`, which the codec already
//! reads as a member stating nothing.
//!
//! A member whose value comes from the request itself — a URI label, the query string, a
//! header, the raw payload — is left out: such a value is TEXT read by the binding
//! deserializer, where the operation that takes one words the refusal of a value outside its
//! set itself (`crate::ops::export_api`).
//!
//! ## What the reading does to a route's authorization, and what it leaves alone
//!
//! One member read this way decides how a route is guarded: `Route$AuthorizationType`, whose
//! unstated value is "NONE for open access" (`Route$AuthorizationType`). So a `CreateRoute`
//! naming a type this enum does not list — a misspelling of `AWS_IAM`, a later model's value —
//! stores an OPEN route instead of being refused. That is the recorded service's own answer to
//! that request, not a relaxation chosen here: the recordings this reading comes from show AWS
//! answering such a create `201` with `authorizationType` `NONE`, on an api of either
//! protocol, so a route this emulator leaves open is one the real service leaves open too, and
//! a caller testing against the emulator sees the guard it would get on AWS rather than a
//! refusal AWS does not give. The reading is also the one that TIGHTENS the other direction of
//! the same member: a route asking for JWT authorization on a WebSocket api is refused by the
//! protocol gate (`crate::state::jwt_authorization_restriction`) rather than stored.
//!
//! What the reading does NOT touch is who may reach a route once it is stored: the invoke
//! plane's own credential handling ([`crate::service::invoke`]) reads the STORED authorization
//! type exactly as before — an `AWS_IAM` route still requires a credential this emulator can
//! verify and a `JWT`/`CUSTOM` route still performs its authorizer — and this module adds no
//! claim, no operation, no routing-error answer, no auth scheme and no listener. It also
//! cannot widen what is STORED: a value outside the set reaches the store as nothing at all,
//! never as the string the caller sent.
//!
//! The wrapper costs one stack frame per nesting level and nothing else — no buffer, no copy
//! of the body and no caller-sized allocation. The one value it holds is the single string an
//! enumerated member states, read through the codec itself, which is also what refuses a
//! value of any other type there before this reading sees it.

use aws_smithy_schema::serde::{SerdeError, ShapeDeserializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::constraints::EnumTrait;
use aws_smithy_types::{BigDecimal, BigInteger, Blob, DateTime, Document};

/// The input deserializer `request` is read through, reading an enumerated member the way
/// this service reads one (see the module header). Called from the protocol seam, which
/// hands the framework's own deserializer in.
pub(super) fn reading<'a>(
    inner: Box<dyn ShapeDeserializer + 'a>,
) -> Box<dyn ShapeDeserializer + 'a> {
    Box::new(Reading(inner))
}

/// The values `member` declares, when it is an enumerated member of the BODY — `None` for
/// every other member.
///
/// Read off the member's own schema, which the generated schema carries for the enumerated
/// shape it targets, so this reading and the framework's validating walk cannot disagree
/// about what the model declares: both read the same trait.
///
/// A member whose value comes from the request itself — a URI label, the query string, a
/// header, the raw payload — is left out: such a value is TEXT read by the binding
/// deserializer rather than by the body codec.
fn declared_values(member: &Schema) -> Option<&'static [&'static str]> {
    if member.http_label().is_some()
        || member.http_query().is_some()
        || member.http_query_params().is_some()
        || member.http_header().is_some()
        || member.http_prefix_headers().is_some()
        || member.http_payload().is_some()
    {
        return None;
    }
    Some(
        member
            .traits()?
            .get(&EnumTrait::TRAIT_ID)?
            .as_any()
            .downcast_ref::<EnumTrait>()?
            .values,
    )
}

/// The value an enumerated member states, or `None` when it states none — a value `declared`
/// does not list.
///
/// The value is read AS A STRING through the codec itself, which is both where an enumerated
/// value comes from and what refuses a value that is no string at all: such a value is no
/// enumerated value and no reading of one either, and it is refused in the codec's own words
/// rather than in any written here. Reading it here is what keeps the body's own reading in
/// step whichever branch is taken — the value is consumed either way, so the one this answers
/// `None` for leaves the reader exactly where the one it hands back does.
fn stated_value(
    member: &Schema,
    inner: &mut dyn ShapeDeserializer,
    declared: &[&str],
) -> Result<Option<String>, SerdeError> {
    let stated = inner.read_string(member)?;
    Ok(declared.contains(&stated.as_str()).then_some(stated))
}

/// The inner deserializer one [`Reading`] forwards to, however it is held.
///
/// The protocol seam hands back an owned `Box<dyn ShapeDeserializer>` while a nested walk
/// hands each level a `&mut dyn ShapeDeserializer`, and both wear the same wrapper — so the
/// wrapper is generic over this and the forwarding body below is written once. Shared with
/// the other reading this seam installs ([`super::lenient_boolean`]), which wraps a
/// deserializer the same two ways.
pub(super) trait InnerDeserializer {
    fn get(&mut self) -> &mut dyn ShapeDeserializer;
    fn peek(&self) -> &dyn ShapeDeserializer;
}

impl InnerDeserializer for Box<dyn ShapeDeserializer + '_> {
    fn get(&mut self) -> &mut dyn ShapeDeserializer {
        &mut **self
    }

    fn peek(&self) -> &dyn ShapeDeserializer {
        &**self
    }
}

impl InnerDeserializer for &mut (dyn ShapeDeserializer + '_) {
    fn get(&mut self) -> &mut dyn ShapeDeserializer {
        &mut **self
    }

    fn peek(&self) -> &dyn ShapeDeserializer {
        &**self
    }
}

/// The deserializer an input is read with: every call is the codec's own, except a structure
/// member carrying an enumerated value, which is read as the module header states.
///
/// A nested structure, list or map re-enters the wrapper, because the codec walks each level
/// with its own deserializer.
struct Reading<D>(D);

impl<D: InnerDeserializer> ShapeDeserializer for Reading<D> {
    /// The one place the reading is applied: a member stating a value none of its enum's own
    /// values lists is not handed to the consumer at all, so the input carries no value for
    /// it and the request is served as if it had been omitted.
    fn read_struct(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(&Schema, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0.get().read_struct(schema, &mut |member, inner| {
            let Some(declared) = declared_values(member) else {
                return consumer(member, &mut Reading(inner));
            };
            // A member stated with `null` states no value and no enumerated value either:
            // the codec's own reading of it is what the consumer sees, exactly as before.
            if inner.is_null() {
                return consumer(member, &mut Reading(inner));
            }
            match stated_value(member, inner, declared)? {
                Some(value) => consumer(member, &mut Stated(value)),
                None => Ok(()),
            }
        })
    }

    fn read_list(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(&mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0
            .get()
            .read_list(schema, &mut |inner| consumer(&mut Reading(inner)))
    }

    fn read_map(
        &mut self,
        schema: &Schema,
        consumer: &mut dyn FnMut(String, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.0
            .get()
            .read_map(schema, &mut |key, inner| consumer(key, &mut Reading(inner)))
    }

    fn read_boolean(&mut self, schema: &Schema) -> Result<bool, SerdeError> {
        self.0.get().read_boolean(schema)
    }

    fn read_byte(&mut self, schema: &Schema) -> Result<i8, SerdeError> {
        self.0.get().read_byte(schema)
    }

    fn read_short(&mut self, schema: &Schema) -> Result<i16, SerdeError> {
        self.0.get().read_short(schema)
    }

    fn read_integer(&mut self, schema: &Schema) -> Result<i32, SerdeError> {
        self.0.get().read_integer(schema)
    }

    fn read_long(&mut self, schema: &Schema) -> Result<i64, SerdeError> {
        self.0.get().read_long(schema)
    }

    fn read_float(&mut self, schema: &Schema) -> Result<f32, SerdeError> {
        self.0.get().read_float(schema)
    }

    fn read_double(&mut self, schema: &Schema) -> Result<f64, SerdeError> {
        self.0.get().read_double(schema)
    }

    fn read_big_integer(&mut self, schema: &Schema) -> Result<BigInteger, SerdeError> {
        self.0.get().read_big_integer(schema)
    }

    fn read_big_decimal(&mut self, schema: &Schema) -> Result<BigDecimal, SerdeError> {
        self.0.get().read_big_decimal(schema)
    }

    fn read_string(&mut self, schema: &Schema) -> Result<String, SerdeError> {
        self.0.get().read_string(schema)
    }

    fn read_blob(&mut self, schema: &Schema) -> Result<Blob, SerdeError> {
        self.0.get().read_blob(schema)
    }

    fn read_timestamp(&mut self, schema: &Schema) -> Result<DateTime, SerdeError> {
        self.0.get().read_timestamp(schema)
    }

    fn read_document(&mut self, schema: &Schema) -> Result<Document, SerdeError> {
        self.0.get().read_document(schema)
    }

    fn is_null(&self) -> bool {
        self.0.peek().is_null()
    }

    fn read_null(&mut self) -> Result<(), SerdeError> {
        self.0.get().read_null()
    }

    fn container_size(&self) -> Option<usize> {
        self.0.peek().container_size()
    }
}

/// The deserializer the value an enumerated member stated is handed to the consumer through:
/// it reads nothing further of the request and answers with that one value.
///
/// The member targets an enumerated type, which is encoded as a STRING, so the string is the
/// only thing asked of it and every other read states that this is not a value of another
/// type — a sentence no request reaches, because the codec itself has already refused a value
/// that is no string ([`stated_value`]).
struct Stated(String);

impl Stated {
    /// What a read of another type is answered with: an enumerated value is the string it is.
    fn not_an_enum_value(&self, asked: &str) -> SerdeError {
        SerdeError::custom(format!(
            "an enumerated member is read as a string, not as {asked}"
        ))
    }
}

impl ShapeDeserializer for Stated {
    fn read_struct(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(&Schema, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_an_enum_value("a structure"))
    }

    fn read_list(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(&mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_an_enum_value("a list"))
    }

    fn read_map(
        &mut self,
        _schema: &Schema,
        _consumer: &mut dyn FnMut(String, &mut dyn ShapeDeserializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        Err(self.not_an_enum_value("a map"))
    }

    fn read_boolean(&mut self, _schema: &Schema) -> Result<bool, SerdeError> {
        Err(self.not_an_enum_value("a boolean"))
    }

    fn read_byte(&mut self, _schema: &Schema) -> Result<i8, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_short(&mut self, _schema: &Schema) -> Result<i16, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_integer(&mut self, _schema: &Schema) -> Result<i32, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_long(&mut self, _schema: &Schema) -> Result<i64, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_float(&mut self, _schema: &Schema) -> Result<f32, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_double(&mut self, _schema: &Schema) -> Result<f64, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_big_integer(&mut self, _schema: &Schema) -> Result<BigInteger, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    fn read_big_decimal(&mut self, _schema: &Schema) -> Result<BigDecimal, SerdeError> {
        Err(self.not_an_enum_value("a number"))
    }

    /// The one read an enumerated member makes: the value the body stated.
    fn read_string(&mut self, _schema: &Schema) -> Result<String, SerdeError> {
        Ok(self.0.clone())
    }

    fn read_blob(&mut self, _schema: &Schema) -> Result<Blob, SerdeError> {
        Err(self.not_an_enum_value("a blob"))
    }

    fn read_timestamp(&mut self, _schema: &Schema) -> Result<DateTime, SerdeError> {
        Err(self.not_an_enum_value("a timestamp"))
    }

    fn read_document(&mut self, _schema: &Schema) -> Result<Document, SerdeError> {
        Ok(Document::String(self.0.clone()))
    }

    /// The member stated a value, so it is not absent: a reader that called itself null would
    /// have the generated read skip the value the body does carry.
    fn is_null(&self) -> bool {
        false
    }

    fn read_null(&mut self) -> Result<(), SerdeError> {
        Err(self.not_an_enum_value("null"))
    }

    fn container_size(&self) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::declared_values;

    /// RULE: an enumerated member of the body is recognised by the value set its own schema
    /// declares, whichever enum it targets; every other member of the same input shape — a
    /// URI label, a plain string, a map, a numeric member — is not one, and is read by the
    /// codec alone.
    ///
    /// Asked of the REAL member schemas of this model's writes, so the predicate is pinned
    /// against the model rather than against a schema written here: sources
    /// `smithy_query(query="operation", operation="CreateApi,UpdateApi,CreateIntegration,
    /// UpdateIntegration,CreateRoute,CreateAuthorizer")`, whose `type: enum` members are the
    /// ones expected here — except the one member this service judges in its handler, which
    /// carries no value set on its schema and is listed with `None`.
    #[test]
    fn an_enumerated_member_of_the_body_is_read_by_its_own_declared_value_set() {
        let rows: [(&'static aws_smithy_schema::Schema, &str, Option<&[&str]>); 15] = [
            (
                crate::ops::types::CREATE_API_INPUT_SCHEMA,
                "IpAddressType",
                Some(crate::ops::types::IP_ADDRESS_TYPE_VALUES),
            ),
            (
                crate::ops::types::CREATE_API_INPUT_SCHEMA,
                "ProtocolType",
                Some(crate::ops::types::PROTOCOL_TYPE_VALUES),
            ),
            (crate::ops::types::CREATE_API_INPUT_SCHEMA, "Name", None),
            (crate::ops::types::CREATE_API_INPUT_SCHEMA, "Tags", None),
            (
                crate::ops::types::UPDATE_API_INPUT_SCHEMA,
                "IpAddressType",
                Some(crate::ops::types::IP_ADDRESS_TYPE_VALUES),
            ),
            // A URI label: its value is text read by the binding deserializer.
            (crate::ops::types::UPDATE_API_INPUT_SCHEMA, "ApiId", None),
            (
                crate::ops::types::CREATE_INTEGRATION_INPUT_SCHEMA,
                "IntegrationType",
                Some(crate::ops::types::INTEGRATION_TYPE_VALUES),
            ),
            (
                crate::ops::types::CREATE_INTEGRATION_INPUT_SCHEMA,
                "ConnectionType",
                Some(crate::ops::types::CONNECTION_TYPE_VALUES),
            ),
            (
                crate::ops::types::CREATE_INTEGRATION_INPUT_SCHEMA,
                "PassthroughBehavior",
                Some(crate::ops::types::PASSTHROUGH_BEHAVIOR_VALUES),
            ),
            (
                crate::ops::types::CREATE_INTEGRATION_INPUT_SCHEMA,
                "ContentHandlingStrategy",
                Some(crate::ops::types::CONTENT_HANDLING_STRATEGY_VALUES),
            ),
            // A numeric member of the same input, judged by its own range and not by a set.
            (
                crate::ops::types::CREATE_INTEGRATION_INPUT_SCHEMA,
                "TimeoutInMillis",
                None,
            ),
            (
                crate::ops::types::UPDATE_INTEGRATION_INPUT_SCHEMA,
                "IntegrationType",
                Some(crate::ops::types::INTEGRATION_TYPE_VALUES),
            ),
            (
                crate::ops::types::CREATE_ROUTE_INPUT_SCHEMA,
                "AuthorizationType",
                Some(crate::ops::types::AUTHORIZATION_TYPE_VALUES),
            ),
            (
                crate::ops::types::UPDATE_AUTHORIZER_INPUT_SCHEMA,
                "AuthorizerType",
                Some(crate::ops::types::AUTHORIZER_TYPE_VALUES),
            ),
            // The CREATE's `AuthorizerType` is the one enumerated member of this model whose
            // value the HANDLER judges instead (`crate::state::authorizer_type`, and the
            // `skip_validation` note on `CreateAuthorizerInput`), because each sentence it is
            // refused with is worded from the parent api's protocol — so this reading does
            // not claim it, and the value the request stated reaches that handler.
            (
                crate::ops::types::CREATE_AUTHORIZER_INPUT_SCHEMA,
                "AuthorizerType",
                None,
            ),
        ];

        for (schema, member_name, expected) in rows {
            let member = schema
                .members()
                .iter()
                .find(|member| member.member_name() == Some(member_name))
                .unwrap_or_else(|| panic!("case {member_name:?}: the shape declares this member"));
            let read = declared_values(member);
            // The set is compared as a SET: the catalog lists the values in one order and the
            // member's schema carries them in the model's declaration order, and the reading
            // asks only whether a value is listed.
            let sorted = |values: Option<&[&str]>| {
                values.map(|values: &[&str]| {
                    let mut values: Vec<String> =
                        values.iter().map(|value| value.to_string()).collect();
                    values.sort_unstable();
                    values
                })
            };
            assert_eq!(
                sorted(read),
                sorted(expected),
                "case {member_name:?}: expected the member's own declared value set \
                 {expected:?}, got {read:?}"
            );
        }
    }
}
