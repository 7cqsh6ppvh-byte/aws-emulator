// SPDX-License-Identifier: CC0-1.0

//! Which apis may carry the PARAMETER MAPPINGS a `RouteResponse` declares, and the sentence
//! API Gateway refuses one on any other api with.
//!
//! A module of its own under [`crate::state`], because more than one operation writes
//! `RouteResponse$ResponseParameters` — `CreateRouteResponse` and `UpdateRouteResponse` — so
//! both hold it to one requirement and word the refusal in one sentence. [`crate::state`]
//! re-exports every public item here, so a handler reaches them the way it reaches the rest
//! of this service's state helpers.
//!
//! A route response's response parameters are a PARAMETER MAPPING of the message the gateway
//! answers with: the map's values are "validation constraints imposed on parameters of a
//! request (path, query string, headers)" (`ParameterConstraints`), the same transformation
//! vocabulary an api's integrations map a request and a response with
//! (`crate::state::parameter_mapping`). API Gateway implements that transformation for APIs
//! of ONE protocol type — the one whose data plane carries a request and a response at all
//! ([`crate::state::HTTP_PROTOCOL_TYPE`]) — so a route response declaring any on an api of
//! another protocol asks for a mapping nothing would ever perform, and the write is refused
//! `BadRequestException` rather than storing it.
//!
//! The gate is written on the api's PROTOCOL, which is the fact the service decides by, not
//! on the resource: a route response is itself a WebSocket-only resource
//! (`crate::state::validate_protocol_restricted_resource` is what refuses one elsewhere), so
//! in practice no route response carries parameter mappings — but the reason is the protocol,
//! and that is what this module states.
//!
//! What a route's own `RequestParameters` may declare is a DIFFERENT language and a different
//! rule: those are the parameters of the WebSocket connection request, which the recorded
//! service accepts on the route that serves it ([`super::route_request_parameters`]).

/// How API Gateway words the refusal of a parameter mapping declared on an api whose
/// protocol does not perform one.
///
/// Fixed text in full: the sentence names the protocol that HAS the feature and interpolates
/// nothing of the request.
pub const PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE: &str =
    "Parameter mappings are only applicable to HTTP-protocol APIs";

/// `Ok(())`, or why this route response's parameter mappings cannot be stored — the message
/// for the writing operation's `BadRequestException`.
///
/// `declares_parameters` is whether the route response ends up carrying ANY: a map the
/// request sent empty declares no mapping, so it configures nothing and is accepted whatever
/// the protocol — the record holds no parameter either way, and refusing it would refuse a
/// request that asked for nothing. This is the same reading of an empty map every other
/// writer of a collection member in this service applies
/// ([`crate::state::ProtocolRestrictedMember::configured`]).
///
/// Shared by every writer of a route response, so the create and a later patch cannot
/// differ; a patch weighs the MERGED record, since it is the route response as it ends up
/// that has to hold together.
pub fn validate_route_response_parameters(
    protocol_type: &str,
    declares_parameters: bool,
) -> Result<(), &'static str> {
    if !declares_parameters || protocol_type == crate::state::HTTP_PROTOCOL_TYPE {
        return Ok(());
    }
    Err(PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::{validate_route_response_parameters, PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE};

    #[test]
    fn parameter_mappings_are_accepted_only_on_the_protocol_that_performs_them() {
        // The rows span what the rule generalises over: the owning api's protocol (each
        // value of the generated `PROTOCOL_TYPE_VALUES` catalog, plus a spelling the
        // catalog does not hold) and whether the request declares any mapping at all.
        let cases: &[(&str, bool, bool)] = &[
            ("WEBSOCKET", true, false),
            ("HTTP", true, true),
            // A declaration of nothing configures nothing, on an api of any protocol.
            ("WEBSOCKET", false, true),
            ("HTTP", false, true),
            // A protocol this service does not serve performs no mapping either.
            ("http", true, false),
            ("", true, false),
        ];
        for (protocol_type, declares, expected) in cases {
            let validated = validate_route_response_parameters(protocol_type, *declares);
            assert_eq!(
                validated.is_ok(),
                *expected,
                "case ({protocol_type:?}, declares {declares}): expected accepted {expected}, \
                 got {validated:?}"
            );
            if !*expected {
                assert_eq!(
                    validated,
                    Err(PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE),
                    "case ({protocol_type:?}, declares {declares}): expected the one refusal \
                     sentence, got {validated:?}"
                );
            }
        }
    }

    #[test]
    fn the_refusal_names_the_protocol_that_performs_parameter_mappings() {
        assert!(
            PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE
                .contains(crate::state::HTTP_PROTOCOL_TYPE),
            "expected the refusal to name {:?}, got {PARAMETER_MAPPINGS_HTTP_ONLY_MESSAGE:?}",
            crate::state::HTTP_PROTOCOL_TYPE
        );
    }
}
