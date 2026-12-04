// SPDX-License-Identifier: CC0-1.0

//! The `ProtocolType` gate: which request members and child resources an api of each
//! protocol supports, and the sentence the service answers a request that asks for one
//! of the other protocol's features with.
//!
//! A module of its own under [`crate::state`], because this is one concern several
//! operations share: every writer of a protocol-restricted member (`CreateRoute` /
//! `UpdateRoute`, `CreateIntegration` / `UpdateIntegration`, `CreateStage` /
//! `UpdateStage`, `ReimportApi`) refuses through the one gate here, so two operations
//! that share a member cannot disagree about whether it is refused, or about the words
//! the refusal carries.
//!
//! API Gateway words the refusal per restricted thing rather than from one template:
//!
//! * a whole child resource is named in the plural and "not permitted"
//!   ("Currently, Models are not permitted for APIs with a protocol type of HTTP");
//! * a member that configures behaviour the other protocol does not have is named as the
//!   request spells it and is likewise "not permitted";
//! * a member that only SELECTS something — a selection expression — is named as the
//!   service's prose names it ("the route response selection expression for the route",
//!   `CreateRoute$RouteResponseSelectionExpression`) and is "not necessary", because such
//!   an expression would simply never be evaluated under the other protocol;
//! * a member that switches a FACILITY the other protocol's APIs do not run is refused by
//!   naming that facility ("Execution logs are not supported on protocolType HTTP"), because
//!   what the request asked for is the facility and several members may switch one;
//! * a member that selects WORK the other protocol's APIs have no implementation of — a
//!   conversion to perform, rather than a setting to hold — is likewise "not supported",
//!   named as the request spells it and with the article the sentence takes ("Currently, a
//!   ContentHandlingStrategy is not supported for APIs with a protocol type of HTTP"): the
//!   refusal states that the protocol does not do the thing, not that the api may not be
//!   configured with it;
//! * a VALUE only one protocol's APIs implement — not the member carrying it, which an api of
//!   either protocol carries — is named with the protocol that HAS it ("Currently, JWT
//!   authorization type is restricted to APIs with a protocol type of HTTP").
//!
//! Which sentence a member takes is therefore a property of the MEMBER, carried on
//! [`ProtocolRestrictedMember`], not of the operation that happened to receive it.

use super::*;

/// How API Gateway words the refusal of one [`ProtocolRestrictedMember`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtocolRefusal {
    /// The member configures behaviour the other protocol has no implementation of, so
    /// the api MAY NOT carry it: the sentence names the member as the request spells it
    /// and reads "<Member> is not permitted".
    NotPermitted,
    /// The member is a selection expression: it only selects, so under the other protocol
    /// there is nothing for it to select and no behaviour to forbid. The sentence names
    /// the feature in prose, as the member's own documentation words it, and reads
    /// "a <feature> is not necessary".
    NotNecessary,
    /// The member switches a FACILITY whose implementation one protocol's APIs alone have,
    /// so the refusal names that facility rather than the member, and names the protocol the
    /// way the member does: "<Facility> are not supported on protocolType <protocol>". More
    /// than one member may switch one facility — a stage's logging level and its data tracing
    /// are both the execution logs it pushes — and a request carrying either asked for the
    /// facility, so both are refused in the facility's own words.
    FacilityUnsupported(&'static str),
    /// The member selects WORK — a conversion the integration performs on a payload, not a
    /// setting the api holds — that one protocol's APIs alone implement. The sentence names
    /// the member as the request spells it, with the article it takes, and reads "a <Member>
    /// is not supported".
    ///
    /// Which members take this form is read off the sentence the service was RECORDED
    /// answering each one with, exactly as for every other form here — not inferred from the
    /// member's documentation, which reads "Supported only for … APIs" for the members of
    /// every form. So a member added to the gate takes the form its own recording shows, and
    /// never one chosen by analogy with the member above it.
    NotSupported,
    /// A VALUE the member may carry whose behaviour one protocol's APIs alone implement. The
    /// MEMBER is carried by an api of either protocol, so the sentence names the thing asked
    /// for and the protocol that HAS it rather than the api's own: "Currently, <thing> is
    /// restricted to APIs with a protocol type of <supporting protocol>".
    RestrictedTo,
}

/// The facility a stage's `RouteSettings$LoggingLevel` and `RouteSettings$DataTraceEnabled`
/// switch, as the refusal of a stage that asks for it names it: the entries the stage pushes
/// to CloudWatch Logs about the calls it served. Both members are documented "Supported only
/// for WebSocket APIs" and both "affect the log entries pushed to Amazon CloudWatch Logs"
/// (`RouteSettings$DataTraceEnabled`), so they switch the one facility and share its sentence.
pub const EXECUTION_LOGS_FACILITY: &str = "Execution logs";

/// One request member the model restricts to APIs of a single `ProtocolType`.
///
/// API Gateway v2 serves two protocols from one control plane, and a member's own
/// documentation is what says which of them supports it ("Supported only for WebSocket
/// APIs", "Supported only for HTTP APIs"). A request that configures such a member on an
/// api of the OTHER protocol asks for a resource that protocol has no behaviour for, so
/// the service refuses it rather than storing a setting nothing could ever apply.
#[derive(Debug, Clone, Copy)]
pub struct ProtocolRestrictedMember<'a> {
    /// The member's name as a request spells it, for the refusal message.
    pub member: &'a str,
    /// The one `ProtocolType` whose APIs support the member, from
    /// `PROTOCOL_TYPE_VALUES`.
    pub supported_by: &'a str,
    /// Does THIS request configure the member? A member the request left out asks for
    /// nothing, and neither does one set to the value it would carry anyway — an empty
    /// map or list, or a `false` flag whose documented default is `false` — so a caller
    /// may send those to an api of either protocol.
    pub configured: bool,
    /// Which of the service's sentences this member's refusal carries.
    pub refusal: ProtocolRefusal,
}

impl<'a> ProtocolRestrictedMember<'a> {
    /// A member whose documentation reads "Supported only for WebSocket APIs".
    pub fn websocket_only(member: &'a str, configured: bool) -> Self {
        Self {
            member,
            supported_by: WEBSOCKET_PROTOCOL_TYPE,
            configured,
            refusal: ProtocolRefusal::NotPermitted,
        }
    }

    /// A member whose documentation reads "Supported only for HTTP APIs".
    pub fn http_only(member: &'a str, configured: bool) -> Self {
        Self {
            member,
            supported_by: HTTP_PROTOCOL_TYPE,
            configured,
            refusal: ProtocolRefusal::NotPermitted,
        }
    }

    /// A SELECTION EXPRESSION whose documentation reads "Supported only for WebSocket
    /// APIs" — a member whose value selects a WebSocket resource (a model, a response, a
    /// request template), so an api of the other protocol has nothing for it to select
    /// and the refusal reads "is not necessary" (see [`ProtocolRefusal`]).
    pub fn websocket_only_selection_expression(member: &'a str, configured: bool) -> Self {
        Self {
            refusal: ProtocolRefusal::NotNecessary,
            ..Self::websocket_only(member, configured)
        }
    }

    /// A member whose documentation reads "Supported only for WebSocket APIs" and which
    /// switches `facility` — the thing the refusal names instead of the member (see
    /// [`ProtocolRefusal::FacilityUnsupported`]).
    pub fn websocket_only_facility(
        member: &'a str,
        facility: &'static str,
        configured: bool,
    ) -> Self {
        Self {
            refusal: ProtocolRefusal::FacilityUnsupported(facility),
            ..Self::websocket_only(member, configured)
        }
    }

    /// A member whose documentation reads "Supported only for WebSocket APIs" and which
    /// selects WORK the other protocol does not perform (see
    /// [`ProtocolRefusal::NotSupported`]).
    pub fn websocket_only_unsupported_work(member: &'a str, configured: bool) -> Self {
        Self {
            refusal: ProtocolRefusal::NotSupported,
            ..Self::websocket_only(member, configured)
        }
    }

    /// A VALUE whose behaviour only HTTP APIs implement, carried by a member an api of either
    /// protocol carries: the refusal names the thing asked for and the protocol that has it
    /// (see [`ProtocolRefusal::RestrictedTo`]).
    pub fn http_only_value(member: &'a str, configured: bool) -> Self {
        Self {
            refusal: ProtocolRefusal::RestrictedTo,
            ..Self::http_only(member, configured)
        }
    }

    /// The sentence this member's refusal carries, for an api of `protocol_type`.
    fn refusal_message(&self, protocol_type: &str) -> String {
        match self.refusal {
            ProtocolRefusal::NotPermitted => format!(
                "Currently, {} is not permitted for APIs with a protocol type of \
                 {protocol_type}",
                self.member
            ),
            // The clause this form carries ("for APIs with  a protocol type of") is the
            // service's own, doubled space and all; it is fixed text, so it is
            // reproduced rather than normalised.
            ProtocolRefusal::NotNecessary => format!(
                "Currently, {} is not necessary for APIs with  a protocol type of \
                 {protocol_type}",
                feature_phrase(self.member)
            ),
            ProtocolRefusal::NotSupported => format!(
                "Currently, {} {} is not supported for APIs with a protocol type of \
                 {protocol_type}",
                article_for(self.member),
                self.member
            ),
            ProtocolRefusal::FacilityUnsupported(facility) => {
                format!("{facility} are not supported on protocolType {protocol_type}")
            }
            // The protocol this form names is the SUPPORTING one, not the api's: what the
            // sentence states is where the thing asked for is served.
            ProtocolRefusal::RestrictedTo => format!(
                "Currently, {} is restricted to APIs with a protocol type of {}",
                self.member, self.supported_by
            ),
        }
    }
}

/// A member named as the service's prose names it, with the article the sentence carries:
/// `RouteResponseSelectionExpression` reads "a route response selection expression", the
/// phrase the member's own documentation uses ("The route response selection expression
/// for the route").
///
/// Derived from the member name rather than listed per member, so the phrase cannot drift
/// from the member it names, and so a member added to the gate later needs no second
/// table.
fn feature_phrase(member: &str) -> String {
    let words = member_words(member);
    format!("{} {words}", article_for(&words))
}

/// The indefinite article a sentence naming `thing` takes.
///
/// English takes "an" before a vowel sound; every member of this gate so far begins with a
/// consonant, and spelling the choice out keeps the sentence grammatical for one that does
/// not. Shared by the two forms that carry an article, so the two cannot word one member two
/// ways.
fn article_for(thing: &str) -> &'static str {
    if thing.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
        "an"
    } else {
        "a"
    }
}

/// The camel-case `member` as lower-case words: `ModelSelectionExpression` becomes
/// "model selection expression".
fn member_words(member: &str) -> String {
    let mut words = String::with_capacity(member.len() + 4);
    for (index, character) in member.char_indices() {
        if index != 0 && character.is_ascii_uppercase() {
            words.push(' ');
        }
        words.push(character.to_ascii_lowercase());
    }
    words
}

/// Refuse a request that configures a [`ProtocolRestrictedMember`] on an api of another
/// protocol.
///
/// Every writer of a protocol-restricted member routes through here, so the gate cannot
/// differ between the operations that share a member, and an api of the supporting
/// protocol is never refused. The FIRST offending member is the one reported — a request
/// fixing it is checked again.
///
/// `Ok(())` or the message for the operation's `BadRequestException`: the member's own
/// sentence (see [`ProtocolRefusal`]), carrying the protocol type of the api the request
/// was aimed at.
pub fn validate_protocol_restricted_members(
    protocol_type: &str,
    members: &[ProtocolRestrictedMember<'_>],
) -> Result<(), String> {
    for restricted in members {
        if restricted.configured && protocol_type != restricted.supported_by {
            return Err(restricted.refusal_message(protocol_type));
        }
    }
    Ok(())
}

/// Refuse a child resource one protocol's APIs have no behaviour for, on an api of
/// another protocol — the whole-resource form of
/// [`validate_protocol_restricted_members`], for a create whose every member is moot
/// once the parent's protocol is wrong.
///
/// `resource_plural` names the resource as the service's own messages do (`Models`,
/// `Route responses`), and the message is the sentence API Gateway answers such a
/// request with, built from the parent api's protocol type: "Currently, Models are not
/// permitted for APIs with a protocol type of HTTP". `Ok(())` or the message for the
/// operation's `BadRequestException`.
pub fn validate_protocol_restricted_resource(
    protocol_type: &str,
    resource_plural: &str,
    supported_by: &str,
) -> Result<(), String> {
    if protocol_type == supported_by {
        return Ok(());
    }
    Err(format!(
        "Currently, {resource_plural} are not permitted for APIs with a protocol type \
         of {protocol_type}"
    ))
}
