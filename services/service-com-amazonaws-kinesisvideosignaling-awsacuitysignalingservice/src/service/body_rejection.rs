// SPDX-License-Identifier: CC0-1.0

//! How this signaling plane answers a request whose BODY the layer AHEAD of it refuses, and
//! which of the model's requirements that layer applies here.
//!
//! Both routes of this service are `POST`s whose every input member travels in the JSON body
//! (`smithy_query(query="operation",operation="GetIceServerConfig,SendAlexaOfferToMaster")`
//! binds no member to a label, a query parameter or a header), and recorded behaviour shows a
//! body member outside its modelled `@length`, or outside the value set of an enumerated
//! type, refused by that layer rather than by the service: HTTP 400 under the error shape that
//! layer names ([`super::error_type_locator::BODY_REJECTION_SHAPE`], which this service's
//! model does not declare) with the whole body being the fixed sentence
//! `service_common::front_door::INVALID_REQUEST_BODY`, which names neither the member, nor
//! the limit or the value set, nor the value the caller sent.
//!
//! That rule is NOT restated here: it is `service_common::front_door`'s, the door each
//! operation is served behind ([`super::EmulatedService::new`]), and the two classes it
//! answers for are that module's own `length_or_enum_body` wording. What this module owns is
//! the ONE thing that is this endpoint's: WHICH violations the door is asked about, because
//! this endpoint does not apply every requirement the model states
//! ([`super::unenforced_member_patterns`]) and a door asked about a requirement the service
//! does not apply would refuse a request AWS serves.
//!
//! What the service's OWN code cannot use it refuses itself, in its own modelled wording: a
//! `ChannelARN` it cannot parse is [`super::channel_refusal::INVALID_CHANNEL_ARN`] under the
//! modelled `InvalidArgumentException`, because that refusal is the service's, not the body
//! validator's — which is the whole of [`super::error_type_locator`].

use ::service_common::front_door::{length_or_enum_body, RefusedWithEchoes};
use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::{Refused, Violation};

/// How this endpoint's front door words a body it refused: the shared
/// `length_or_enum_body` wording, asked about the violations this endpoint APPLIES alone.
///
/// A request whose only violations are requirements this endpoint does not apply is not a
/// body rejection at all — the door answers `None` for it and the layers behind it serve the
/// request ([`super::unenforced_member_patterns::Relaxed`]).
#[must_use]
pub fn applied_body_wording(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    let applied: RefusedWithEchoes = refused
        .iter()
        .filter(|(violation, _)| !super::unenforced_member_patterns::is_unapplied(violation))
        .cloned()
        .collect();
    length_or_enum_body(&applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::service_common::front_door::INVALID_REQUEST_BODY;
    use ::smithy_server_runtime::ViolationKind;

    use super::super::error_type_locator::BODY_REJECTION_SHAPE;

    /// One violation at `path` of class `kind`, with the value the caller submitted, as the
    /// walk hands a pair to a wording.
    fn refused(path: &str, kind: ViolationKind) -> (Violation, SubmittedEcho) {
        (
            Violation {
                path: path.to_string(),
                kind,
                value: Some("a value".to_string()),
                sensitive: false,
            },
            SubmittedEcho::Rendered("a value".to_string()),
        )
    }

    /// The rows span what one request can break: a length bound alone (on each member that
    /// carries one), a value outside an enumerated type, a requirement broken beside one
    /// this endpoint does not apply, and every other class — which the door leaves to the
    /// layers behind it.
    #[test]
    fn the_door_answers_for_the_requirements_this_endpoint_applies() {
        let cases: Vec<(&str, RefusedWithEchoes, bool)> = vec![
            (
                "the offer sender past its maximum",
                vec![refused("senderClientId", ViolationKind::MaxLength(256))],
                true,
            ),
            (
                "the optional TURN username past its maximum",
                vec![refused("username", ViolationKind::MaxLength(256))],
                true,
            ),
            (
                "an empty Alexa payload",
                vec![refused("messagePayload", ViolationKind::MinLength(1))],
                true,
            ),
            (
                "a service outside the modelled enumeration",
                vec![refused(
                    "service",
                    ViolationKind::EnumValue(vec!["TURN".to_string()]),
                )],
                true,
            ),
            (
                "an empty viewer client id",
                vec![refused("clientId", ViolationKind::MinLength(1))],
                true,
            ),
            (
                "two members past their maxima at once",
                vec![
                    refused("senderClientId", ViolationKind::MaxLength(256)),
                    refused("channelARN", ViolationKind::MaxLength(1024)),
                ],
                true,
            ),
            (
                "a length bound broken beside a requirement this endpoint does not apply",
                vec![
                    refused(
                        "messagePayload",
                        ViolationKind::Pattern("^[a-zA-Z0-9+/=]+$".to_string()),
                    ),
                    refused("senderClientId", ViolationKind::MaxLength(256)),
                ],
                true,
            ),
            (
                "a character class this endpoint does not apply, alone",
                vec![refused(
                    "messagePayload",
                    ViolationKind::Pattern("^[a-zA-Z0-9+/=]+$".to_string()),
                )],
                false,
            ),
            (
                "the relayed payload past the maximum this endpoint does not apply",
                vec![refused("messagePayload", ViolationKind::MaxLength(10_000))],
                false,
            ),
            (
                "a channel ARN that is not one",
                vec![refused(
                    "channelARN",
                    ViolationKind::Pattern("^arn:aws:kinesisvideo:.+$".to_string()),
                )],
                false,
            ),
            (
                "a member the request omits",
                vec![refused(
                    "senderClientId",
                    ViolationKind::MissingRequiredMember,
                )],
                false,
            ),
            (
                "a length bound broken beside a member the request omits",
                vec![
                    refused("clientId", ViolationKind::MaxLength(256)),
                    refused("senderClientId", ViolationKind::MissingRequiredMember),
                ],
                false,
            ),
            ("no violations at all", Vec::new(), false),
        ];
        for (case, violations, expected) in &cases {
            let answered = applied_body_wording(violations);
            assert_eq!(
                answered.is_some(),
                *expected,
                "case {case:?}: expected the door to answer == {expected}, got {answered:?}"
            );
            if let Some(answered) = answered {
                assert_eq!(
                    (answered.code.as_str(), answered.message.as_str()),
                    (BODY_REJECTION_SHAPE, INVALID_REQUEST_BODY),
                    "case {case:?}: expected the door's own shape and its one fixed sentence"
                );
            }
        }
    }
}
