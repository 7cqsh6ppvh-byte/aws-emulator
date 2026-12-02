// SPDX-License-Identifier: CC0-1.0

//! How this front door reads the value of every INTEGER request parameter: as the integer the
//! model declares the member to be, refusing a value that is no integer at all in EC2's own
//! words.
//!
//! ## The rule this implements
//!
//! A request whose member carries text outside the type the model declares for it is refused
//! `InvalidParameterValue` — the code an EC2 client branches on for a parameter it has to fix —
//! with the sentence EC2 words for that class, `Invalid integer value <the value sent>`
//! ([`crate::state::invalid_integer_value_message`]). The framework's own reader answers such a
//! body under a code of its own (`MalformedInput`) and reports the PARSER's diagnostic as the
//! message, which is neither the class an EC2 client matches nor a sentence AWS ever sends, so
//! the value is read here first.
//!
//! The rule is about the VALUE and the member's declared TYPE, not about any one operation or
//! member: every member of this model the request writes an integer under AT THE TOP LEVEL of
//! the input is read this way, so an operation added later needs nothing here. A value the
//! request writes at a deeper position keeps the framework's own reading, for the reason
//! [`integer_member`] states: the TYPE of a nested position is not resolvable from the input
//! schema at all.
//!
//! ## How the refusal reaches the caller's words
//!
//! The framework refuses a request before dispatch in two layers, and only one of them is the
//! service's to word: a body it could not READ renders from the reader's own message, while a
//! value it read and then found outside a rule the model declares is described STRUCTURALLY and
//! handed to this service to state ([`super::parameter_refusals`]). A value outside a member's
//! integer type belongs to the second layer as EC2 answers it — a parameter whose value the
//! service will not take — so the screen reports it as the structural violation it is, under the
//! integer literal form it failed ([`crate::state::INTEGER_LITERAL_FORM`]), and the wording side
//! answers EC2's sentence for that form.
//!
//! ## What it costs a request it is not about
//!
//! One pass over the request's parameters, resolving each name against the input shape's own
//! members — the walk the recasing reading beside it already makes
//! ([`super::Ec2QueryEnvelope::deserialize_input`]) — and no allocation for a request whose
//! integers all read.

use ::aws_smithy_schema::{Schema, ShapeType};
use ::aws_smithy_schema_server::{Violation, ViolationKind};
use aws_smithy_runtime_api::http::Request as RtRequest;

/// The violation the first integer parameter of `request` that is no integer the member can
/// hold earns, or `None` when every value the request writes under an integer member reads as
/// one.
///
/// EC2 reports ONE parameter at a time, so the first value at fault is the whole refusal.
///
/// A value of ANY text is read, the EMPTY one included: a member the request wrote nothing
/// under still carried a value for that member, and an empty text is no integer, where a member
/// the request did not write at all carries nothing to read and is left to the absent-member
/// refusal the framework and this service already word for it.
pub fn unreadable_integer(request: &RtRequest, input_schema: &Schema) -> Option<Violation> {
    super::request_parameters::request_parameters(
        request,
        super::request_parameters::MAX_PARAMETERS_READ,
    )
    .find_map(|(name, value)| {
        let (member, bits) = integer_member(input_schema, &name)?;
        if crate::state::is_integer_literal_of_width(&value, bits) {
            return None;
        }
        Some(Violation {
            // The member as the constraint walk paths one — lowerCamel — so the wording side
            // reads this violation exactly as it reads the framework's own.
            path: ::aws_smithy_schema_server::constraints::path::member(member),
            kind: ViolationKind::Pattern(crate::state::INTEGER_LITERAL_FORM.to_string()),
            // Bounded where the sentence is written
            // ([`crate::state::invalid_integer_value_message`]), the way every echoed
            // caller-chosen value of this crate is.
            value: Some(value.into_owned()),
            sensitive: false,
        })
    })
}

/// The MEMBER NAME `key` names and the WIDTH the model declares it in, when it names a member
/// of `input_schema` the model declares as an INTEGER; `None` for every other key.
///
/// Only a key naming a member of the input shape ITSELF resolves: a key naming a position
/// INSIDE a member (`ExportToS3.DiskImageFormat`, `Filter.1.Name`) does not resolve to a TYPE
/// from this schema at all — a member schema carries its own name and kind rather than the shape
/// it targets — so the type of a nested position is not knowable here and such a value is left
/// to the framework's own reading, exactly as the recasing reading beside this one leaves it
/// ([`super::member_at`] states that limit).
///
/// Every integer width the model declares is read, each against its own: what the sentence
/// states is that the value is not an integer the member can hold. The member's own `@range`,
/// where it declares one, is the boundary walk's to enforce on a value that IS one.
fn integer_member<'a>(input_schema: &'a Schema, key: &str) -> Option<(&'a str, u32)> {
    if key.contains('.') {
        return None;
    }
    let member = input_schema
        .members()
        .iter()
        .find(|member| super::member_is_named(member, key))?;
    let bits = match member.shape_type() {
        ShapeType::Byte => 8,
        ShapeType::Short => 16,
        ShapeType::Integer => 32,
        ShapeType::Long => 64,
        _ => return None,
    };
    Some((member.member_name()?, bits))
}
