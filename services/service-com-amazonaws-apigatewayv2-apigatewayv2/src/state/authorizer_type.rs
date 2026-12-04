// SPDX-License-Identifier: CC0-1.0

//! Which `AuthorizerType` an api of each `ProtocolType` admits, how the value a request
//! states is read, and the sentence each refusal carries.
//!
//! A module of its own under [`crate::state`], because both writers of an authorizer —
//! `CreateAuthorizer` and `UpdateAuthorizer` — hold the type to this one rule, so the two
//! cannot disagree about which types an api admits or about the words the refusal carries.
//! [`crate::state`] re-exports every public item here.
//!
//! # Which types an api admits
//!
//! The authorizer types are `AUTHORIZER_TYPE_VALUES` (`JWT | REQUEST`), and the member's own
//! documentation is what says which api may carry which: "Specify REQUEST for a Lambda
//! function using incoming request parameters. Specify JWT to use JSON Web Tokens (supported
//! only for HTTP APIs)" (`CreateAuthorizer$AuthorizerType`). So an HTTP api admits both types
//! and a WebSocket api admits `REQUEST` alone.
//!
//! API Gateway refuses a type the api does not admit by naming the type the api's own
//! protocol is the home of rather than the value the request sent: `JWT` for an HTTP api, the
//! type documented as supported only there, and `REQUEST` for a WebSocket api, the one type
//! such an api runs. The sentence is otherwise fixed text, and the protocol it names is the
//! api's own.
//!
//! # How the value a request states is read
//!
//! The service reads the member in two steps, and each step has its own refusal:
//!
//! * a value is RECOGNISED as naming an authorizer type without regard to letter case, so a
//!   string that is no type's name in any case asks for an authorizer no api runs, and is
//!   refused as a type the api does not admit;
//! * a recognised name is then RESOLVED as the model spells it, so a name that matches only
//!   up to case resolves to no type at all — the request carries none, exactly as one that
//!   left the member out does, and is refused in the words that say so
//!   ([`AUTHORIZER_TYPE_MISSING_MESSAGE`]).
//!
//! A value with no non-whitespace character in it states nothing either, so it is the same
//! refusal as the member left out.
//!
//! The reading matters only for the WORDS of the refusal: a value the enum does not list
//! never reaches the store under any of these readings, and an api whose protocol admits the
//! type the request spelled is served exactly as before.

use super::*;

/// The sentence `CreateAuthorizer` refuses a request that states no `AuthorizerType` with.
///
/// `AuthorizerType` is `@required` on `CreateAuthorizerRequest` and optional on the patch, so
/// a request stating no type is only ever a create — and the service names the operation and
/// the thing it is missing rather than reporting the member as a failed constraint. Carried
/// by every refusal of that one class: the member left out, worded at the refusal seam this
/// service words its framework-level refusals at (`crate::service`) because absence is found
/// before any handler runs, and a member whose value resolves to no type, worded by
/// [`validate_authorizer_type_for_protocol`].
pub const AUTHORIZER_TYPE_MISSING_MESSAGE: &str =
    "Invalid request input. CreateAuthorizer input is missing authorizer type.";

/// The `AuthorizerType` the refusal of an api of `protocol_type` names: the type that
/// protocol is the home of (see the module header).
fn authorizer_type_named_for(protocol_type: &str) -> &'static str {
    if protocol_type == WEBSOCKET_PROTOCOL_TYPE {
        AUTHORIZER_TYPE_REQUEST
    } else {
        AUTHORIZER_TYPE_JWT
    }
}

/// Every `AuthorizerType` an api of `protocol_type` admits, in the modelled enum's own
/// order.
///
/// Read off the generated catalog rather than listed here, so a type added to the model
/// cannot be missed: a WebSocket api admits `REQUEST` alone, and every other api admits every
/// modelled type.
pub fn authorizer_types_admitted_by(protocol_type: &str) -> Vec<&'static str> {
    wire::AUTHORIZER_TYPE_VALUES
        .iter()
        .copied()
        .filter(|value| {
            protocol_type != WEBSOCKET_PROTOCOL_TYPE || *value == AUTHORIZER_TYPE_REQUEST
        })
        .collect()
}

/// Whether `authorizer_type` NAMES one of the modelled types, compared without regard to
/// letter case (see the module header).
fn names_an_authorizer_type(authorizer_type: &str) -> bool {
    wire::AUTHORIZER_TYPE_VALUES
        .iter()
        .any(|value| value.eq_ignore_ascii_case(authorizer_type))
}

/// `Ok(())`, or the sentence a request whose `AuthorizerType` an api of `protocol_type` cannot
/// take is refused with — the message for the operation's `BadRequestException`.
///
/// `authorizer_type` is the value the request stated, which is not necessarily one the
/// modelled enum lists: `CreateAuthorizerRequest$AuthorizerType` is judged here rather than
/// by the boundary validator, because every sentence below is worded from the parent api's
/// protocol or from the member itself, and only a handler reads the api.
///
/// The three refusals are the module header's two readings and the protocol gate, in the
/// order the service applies them.
pub fn validate_authorizer_type_for_protocol(
    protocol_type: &str,
    authorizer_type: &str,
) -> Result<(), String> {
    // A value with nothing but whitespace in it states no type, which is the request that
    // left the member out.
    if authorizer_type.trim().is_empty() {
        return Err(AUTHORIZER_TYPE_MISSING_MESSAGE.to_string());
    }
    // A string that is no type's name in any case asks for an authorizer type that does not
    // exist, so the refusal is the one that names the type this api's protocol has.
    if !names_an_authorizer_type(authorizer_type) {
        return Err(unsupported_authorizer_type_message(protocol_type));
    }
    // A name recognised only up to case resolves to no type: the request carries none.
    if !wire::AUTHORIZER_TYPE_VALUES.contains(&authorizer_type) {
        return Err(AUTHORIZER_TYPE_MISSING_MESSAGE.to_string());
    }
    // A type the model declares, on an api whose protocol does not run it.
    if !authorizer_types_admitted_by(protocol_type).contains(&authorizer_type) {
        return Err(unsupported_authorizer_type_message(protocol_type));
    }
    Ok(())
}

/// The sentence a type the api does not admit is refused with, for an api of
/// `protocol_type`.
pub fn unsupported_authorizer_type_message(protocol_type: &str) -> String {
    format!(
        "Invalid authorizer type. Only {} authorizer type is supported on {protocol_type} \
         protocol Apis.",
        authorizer_type_named_for(protocol_type)
    )
}
