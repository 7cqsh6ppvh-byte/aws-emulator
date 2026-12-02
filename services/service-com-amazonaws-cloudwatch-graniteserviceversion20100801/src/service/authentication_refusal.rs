// SPDX-License-Identifier: CC0-1.0

//! The VOCABULARY this service states a refusal of the emulator's authentication layer in,
//! which on this service is a property of the ROUTE the refused request travelled on.
//!
//! The emulator verifies every request's signature itself, so a request whose credential it
//! will not accept is refused BEFORE any operation of this service is named, let alone served.
//! Such a refusal belongs to no shape of this service's API model — nothing in the model
//! declares it — so it is one of the request-handling classes of the framework in FRONT of the
//! service, exactly as the other refusals that layer makes on this service's routes already
//! are: an operation the service does not have and a body a route cannot read are both named
//! in that framework's own package ([`super::cbor_error_envelope`]'s protocol-level classes).
//!
//! WHICH class that is, and the sentence it carries, is the shared rule every front door the
//! emulator signs for follows (`service_common::authentication_refusal`, which this service's
//! definition is wrapped in): an access key id that resolved to no credential, and a security
//! token that is not the one issued for the credential presenting it, failed AUTHENTICATION
//! and are the unknown-credential class, where a key id that DID resolve under a signature
//! that does not verify failed the SIGNATURE and is the signature class. Nothing of that rule
//! is restated here, and neither is a sentence.
//!
//! What IS this service's own is the vocabulary those classes are named in, because this
//! service's model declares three wire protocols side by side — `awsJson1_0`, `awsQuery` and
//! `rpcv2Cbor`
//! (`smithy_query(query="service_info",model_path="services/service-com-amazonaws-cloudwatch-graniteserviceversion20100801/smithy-model/com-amazonaws-cloudwatch-graniteserviceversion20100801.json")`)
//! — and a class is named in the FORM the route the request travels on states one in:
//!
//! * the two BINARY routes carry the class in the `__type` member of their error body, as the
//!   fully qualified shape id of the package that declares it, so a class of the framework in
//!   front of the service is named in THAT framework's package
//!   ([`ON_THE_BINARY_ROUTES`]) — the one this service already names every other class of
//!   that framework in (`super::query_compatible_errors`'s `CORAL_SERVICE_PACKAGE`). A bare
//!   local name on such a wire resolves to no exception class at all, so a client that
//!   discriminates on `__type` cannot classify the refusal;
//! * the `awsQuery` envelope names a class by the legacy `<Code>` a query-era client branches
//!   on, which carries no package at all ([`ON_THE_QUERY_WIRE`]).
//!
//! A request that presented NO credential names no class here
//! ([`StatedAuthenticationRefusal::missing_credential`]): nothing was presented, so nothing
//! could be unknown, and that answer is the emulator's own generic signal rather than a class
//! of any AWS vocabulary — answered as the layer that built it wrote it, like the
//! authorization layer's denial beside it (`super::query_compatible_errors`'s
//! `NOT_A_SERVICE_CLASS`).
//!
//! The STATUS and the envelope are not this layer's either: the status of an authentication
//! refusal is the front door's own, and the body is rendered by the protocol the request is
//! served in ([`super::request_protocol`]).

use aws_smithy_runtime_api::http::Request as RtRequest;
use service_common::authentication_refusal::StatedAuthenticationRefusal;

/// The classes this service answers the authentication failures with on the two routes whose
/// error body names a class by its SHAPE ID — the `awsJson1_0` one and the `rpcv2Cbor` one.
///
/// The names are AWS's common-error vocabulary for the binary protocols, which
/// `service_common::authentication_refusal` states for an `awsJson` endpoint, in the package
/// of the framework that answers them: the value a client reads off the wire, written whole
/// rather than composed, and pinned to this service's one statement of that package by the
/// test below.
const ON_THE_BINARY_ROUTES: StatedAuthenticationRefusal = StatedAuthenticationRefusal {
    unresolved_credential: "com.amazon.coral.service#UnrecognizedClientException",
    signature_mismatch: "com.amazon.coral.service#InvalidSignatureException",
    missing_credential: None,
};

/// The same two failures on the `awsQuery` wire, whose envelope names a class by the legacy
/// code a query-era client branches on: the vocabulary that shared module states for an
/// `awsQuery` front door, carrying no package because that envelope states no shape id.
const ON_THE_QUERY_WIRE: StatedAuthenticationRefusal = StatedAuthenticationRefusal {
    unresolved_credential: "InvalidClientTokenId",
    signature_mismatch: "SignatureDoesNotMatch",
    missing_credential: None,
};

/// The vocabulary a refusal of THIS request is stated in: the shape-id form where the route it
/// travels on names a class that way ([`super::request_protocol::names_a_class_by_shape_id`]),
/// and the legacy form otherwise — which is also what a request naming no protocol of this
/// service gets, whose answer is in no envelope of this service.
///
/// This is the whole of what this service supplies to the shared rule
/// (`service_common::authentication_refusal::AuthenticationRefusalDefinition::per_route`): one
/// reading of the request's route, and the codes each route names.
pub fn the_vocabulary_of_the_route(req: &RtRequest) -> StatedAuthenticationRefusal {
    if super::request_protocol::names_a_class_by_shape_id(req) {
        ON_THE_BINARY_ROUTES
    } else {
        ON_THE_QUERY_WIRE
    }
}

#[cfg(test)]
mod tests {
    use super::{the_vocabulary_of_the_route, ON_THE_BINARY_ROUTES, ON_THE_QUERY_WIRE};
    use aws_smithy_runtime_api::http::Request as RtRequest;
    use aws_smithy_types::body::SdkBody;

    /// A request on the route `headers` name.
    fn asked(headers: &[(&str, &str)]) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        for (name, value) in headers {
            req.headers_mut().insert(name.to_string(), value.to_string());
        }
        req
    }

    /// The markers that name each of the three routes this service declares.
    const CBOR_ROUTE: &[(&str, &str)] = &[
        ("smithy-protocol", "rpc-v2-cbor"),
        ("content-type", "application/cbor"),
    ];
    const JSON_MEDIA_TYPE: &[(&str, &str)] = &[("content-type", "application/x-amz-json-1.0")];
    const JSON_TARGET: &[(&str, &str)] =
        &[("x-amz-target", "GraniteServiceVersion20100801.PutMetricData")];
    const QUERY_WIRE: &[(&str, &str)] = &[("content-type", "application/x-www-form-urlencoded")];

    /// A refusal is stated in the vocabulary of the route the refused request travelled on:
    /// the shape-id form on the routes whose body names a class that way, the legacy code on
    /// the wire whose envelope does not.
    ///
    /// The rows differ along what that rule generalises over: which of the three routes the
    /// request names, which marker names it, and a request naming no protocol of this service
    /// at all.
    #[test]
    fn the_vocabulary_is_the_one_the_requests_route_names_a_class_in() {
        /// One row: the case, the markers naming the route, and the class it is stated in.
        /// Named so the row type stays simple enough to read.
        type RouteCase = (
            &'static str,
            &'static [(&'static str, &'static str)],
            &'static str,
        );
        let rows: &[RouteCase] = &[
            (
                "a call on the CBOR route",
                CBOR_ROUTE,
                ON_THE_BINARY_ROUTES.signature_mismatch,
            ),
            (
                "a JSON call named by its media type",
                JSON_MEDIA_TYPE,
                ON_THE_BINARY_ROUTES.signature_mismatch,
            ),
            (
                "a JSON call named by its target header",
                JSON_TARGET,
                ON_THE_BINARY_ROUTES.signature_mismatch,
            ),
            (
                "a form-encoded call on the query wire",
                QUERY_WIRE,
                ON_THE_QUERY_WIRE.signature_mismatch,
            ),
            (
                "a request naming no protocol of this service",
                &[],
                ON_THE_QUERY_WIRE.signature_mismatch,
            ),
        ];
        for (case, route, expected) in rows {
            let stated = the_vocabulary_of_the_route(&asked(route)).signature_mismatch;
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected the class {expected:?}, got {stated:?}"
            );
        }
    }

    /// Every class the binary routes name is stated in the package of the framework that
    /// answers it — this service's one statement of that package
    /// (`super::super::query_compatible_errors::CORAL_SERVICE_PACKAGE`), so the names written
    /// out above cannot drift from it — and no class of the query wire carries a package.
    #[test]
    fn the_binary_routes_name_their_classes_in_the_frameworks_own_package() {
        let package = format!(
            "{}#",
            crate::service::query_compatible_errors::CORAL_SERVICE_PACKAGE
        );
        for class in [
            ON_THE_BINARY_ROUTES.unresolved_credential,
            ON_THE_BINARY_ROUTES.signature_mismatch,
        ] {
            assert!(
                class.starts_with(&package),
                "expected {class:?} to be named in {package:?}"
            );
        }
        for class in [
            ON_THE_QUERY_WIRE.unresolved_credential,
            ON_THE_QUERY_WIRE.signature_mismatch,
        ] {
            assert!(
                !class.contains('#'),
                "expected the legacy code {class:?} to name no package"
            );
        }
    }
}
