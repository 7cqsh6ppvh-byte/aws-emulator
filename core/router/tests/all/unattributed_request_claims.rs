// SPDX-License-Identifier: CC0-1.0

//! Which service answers a request that names NO service at all, on an emulator where several
//! of them claim such a request.
//!
//! The framework resolves a request's routing key from a SigV4 credential scope, an
//! `X-Amz-Target` or a service-naming endpoint host. An UNSIGNED request to the emulator's own
//! loopback address carries none of the three, so every service's "the key is my signing name"
//! claim is false and the decision falls to each service's own reading of the ADDRESS. Three of
//! them take one:
//!
//! * Amazon S3, because it is reached anonymously by design ("if you grant READ access to the
//!   anonymous user, the GetObject operation returns the object without using an authorization
//!   header", `GetObject`'s own documentation) — and because "the specified bucket does not
//!   exist" is an answer of S3's, in S3's own XML error document, rather than a routing
//!   failure;
//! * Amazon Route 53, whose front door answers a credential-less request to one of its own
//!   routes in its own envelope;
//! * Amazon API Gateway, whose published stage invoke path is dialled by whatever client holds
//!   the URL.
//!
//! Exactly ONE of them may claim any given request. Two claimants is the router's
//! `500 AmbiguousService`, which replaces the answer a client was owed with a routing failure;
//! none is its `404 UnknownService` in an awsJson envelope no REST client can decode. So what
//! this suite pins is the SEPARATION: each unattributed address is answered by the service
//! whose API could have named it, and by that one only.
//!
//! Every assertion drives a real HTTP request through a router carrying all three services, so
//! what is pinned is the wire answer a client reads rather than any one service's predicate.

use std::sync::Arc;

use bytes::Bytes;
use smithy_server_runtime::{http, MultiServiceRouter};

/// The two routing failures of the router itself: a request that reached nobody, and one that
/// reached more than one claimant. Neither is any service's answer, and no row below may earn
/// either.
const ROUTER_REFUSALS: [&str; 2] = ["UnknownService", "AmbiguousService"];

/// The emulator with the three services that claim an unattributed request, mounted on ONE
/// engine exactly as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_route53_awsdnsv20130401::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_apigateway_backplanecontrolservice::EmulatedService::new(engine),
    );
    router
}

/// One request carrying NO credential at all — no `Authorization` header and no presigned query
/// parameter — addressed to the emulator's own loopback host, which names no service either.
async fn send_unattributed(router: &MultiServiceRouter, method: &str, uri: &str) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://localhost{uri}"))
        .header("host", "localhost")
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// What a row's answer must be.
enum Owed<'a> {
    /// The answering service's own envelope, carrying this text — and neither of the router's
    /// own refusals.
    Envelope(&'a str),
    /// The answering service's own envelope, whichever class its front door names for a
    /// credential-less caller — pinned here only by the absence of a routing refusal, because
    /// the class is that service's own contract and not this suite's.
    OwnEnvelope,
    /// Nobody's: the router's `404 UnknownService`, which is the honest answer for an address
    /// no mounted service's API names. What this row pins is that it is not the
    /// `AmbiguousService` a second claimant would make it, and not S3's.
    Unclaimed,
}

/// One row: the case, the request, and what its answer must be.
struct Row<'a> {
    case: &'a str,
    method: &'a str,
    uri: &'a str,
    owed: Owed<'a>,
}

#[tokio::test]
async fn each_unattributed_address_is_answered_by_the_one_service_whose_api_names_it() {
    let router = build_router();

    // The rows differ along WHOSE API the address belongs to and along the shape that says so:
    // an S3 bucket name with one of S3's own sub-resource selectors in the query (a listing, a
    // version listing, an upload listing, a bucket sub-resource, an object sub-resource), a
    // dated path space Route 53 publishes, and an invoke path an API Gateway stage publishes.
    // Every S3 row names a bucket the emulator does NOT hold, which is the case the claim must
    // not turn on.
    let rows: &[Row<'_>] = &[
        Row {
            case: "S3's second object listing of a bucket nothing holds",
            method: "GET",
            uri: "/unattributed-claim-bucket?list-type=2",
            owed: Owed::Envelope("NoSuchBucket"),
        },
        Row {
            case: "S3's version listing of a bucket nothing holds",
            method: "GET",
            uri: "/unattributed-claim-bucket?versions",
            owed: Owed::Envelope("NoSuchBucket"),
        },
        Row {
            case: "S3's upload listing of a bucket nothing holds",
            method: "GET",
            uri: "/unattributed-claim-bucket?uploads",
            owed: Owed::Envelope("NoSuchBucket"),
        },
        Row {
            case: "a bucket sub-resource of a bucket nothing holds",
            method: "GET",
            uri: "/unattributed-claim-bucket?tagging",
            owed: Owed::Envelope("NoSuchBucket"),
        },
        Row {
            case: "an object sub-resource of a bucket nothing holds",
            method: "GET",
            uri: "/unattributed-claim-bucket/reports/absent.json?tagging",
            owed: Owed::Envelope("NoSuchBucket"),
        },
        Row {
            // Route 53's own collection route. Its first path segment is bucket-SHAPED — three
            // or more of the characters a bucket name admits, starting with a digit — so a
            // claim resting on bucket-name syntax alone would collide here.
            case: "Route 53's hosted-zone collection",
            method: "GET",
            uri: "/2013-04-01/hostedzone",
            owed: Owed::OwnEnvelope,
        },
        Row {
            case: "Route 53's hosted-zone read",
            method: "GET",
            uri: "/2013-04-01/hostedzone/Z0123456789ABCDEFGHIJ",
            owed: Owed::OwnEnvelope,
        },
        Row {
            case: "Route 53's health-check collection",
            method: "GET",
            uri: "/2013-04-01/healthcheck",
            owed: Owed::OwnEnvelope,
        },
        Row {
            // An API Gateway stage's published invoke path: the stage name is caller-chosen, so
            // it is bucket-shaped whenever the caller picked a name a bucket could carry. No
            // stage is deployed here, so nobody's API names this address — which is the point:
            // S3 must not name it either.
            case: "an invoke path no deployed stage publishes",
            method: "GET",
            uri: "/prod/items",
            owed: Owed::Unclaimed,
        },
        Row {
            case: "the same invoke path carrying a query of its own",
            method: "GET",
            uri: "/prod/items?page=2",
            owed: Owed::Unclaimed,
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, body) = send_unattributed(&router, row.method, row.uri).await;
        // No row may be answered by a SECOND claimant, whatever else it earns: that is the
        // failure this separation exists to exclude.
        assert!(
            !body.contains("AmbiguousService"),
            "case {case:?}: more than one service claimed the request: HTTP {status} with \
             {body:?}"
        );
        match row.owed {
            Owed::Envelope(carries) => {
                assert!(
                    !body.contains("UnknownService"),
                    "case {case:?}: expected the answering service's own envelope, got the \
                     router's \"UnknownService\": HTTP {status} with {body:?}"
                );
                assert!(
                    body.contains(carries),
                    "case {case:?}: expected an envelope carrying {carries:?}, got HTTP \
                     {status} with {body:?}"
                );
                assert_eq!(
                    status, 404,
                    "case {case:?}: expected HTTP 404 from S3, got {status} with {body:?}"
                );
            }
            Owed::OwnEnvelope => {
                assert!(
                    !body.contains("UnknownService"),
                    "case {case:?}: expected the answering service's own envelope, got the \
                     router's \"UnknownService\": HTTP {status} with {body:?}"
                );
                assert!(
                    !body.contains("NoSuchBucket"),
                    "case {case:?}: this address is not S3's, so S3 must not answer it: HTTP \
                     {status} with {body:?}"
                );
            }
            Owed::Unclaimed => {
                assert!(
                    body.contains("UnknownService"),
                    "case {case:?}: no mounted service's API names this address, so it is \
                     claimed by nobody, got HTTP {status} with {body:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn an_unattributed_s3_address_is_answered_by_s3_once_the_bucket_is_there_too() {
    let router = build_router();
    let bucket = "unattributed-claim-held";

    // Created over the signed path, which routes by its credential scope: what is under test is
    // the UNATTRIBUTED claim, and the fixture is not part of it.
    let created = http::Request::builder()
        .method("PUT")
        .uri(format!("https://s3.us-east-1.amazonaws.com/{bucket}"))
        .header("host", "s3.us-east-1.amazonaws.com")
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/us-east-1/s3/aws4_request, \
             SignedHeaders=host, Signature=0000",
        )
        .body(Bytes::new())
        .expect("a well-formed request");
    let answered = router.dispatch(created).await;
    assert_eq!(
        answered.status().as_u16(),
        200,
        "the bucket must be created first, got {} with {:?}",
        answered.status(),
        String::from_utf8_lossy(answered.body())
    );

    // The same two addresses, now that the bucket is there: the one carrying a sub-resource
    // selector and the bare path-style one, both answered by S3 and neither by the router.
    for (case, uri) in [
        ("the second object listing", format!("/{bucket}?list-type=2")),
        ("a bare path-style object read", format!("/{bucket}/absent.json")),
    ] {
        let (status, body) = send_unattributed(&router, "GET", &uri).await;
        for refusal in ROUTER_REFUSALS {
            assert!(
                !body.contains(refusal),
                "case {case:?}: expected S3's own envelope, got the router's {refusal:?}: \
                 HTTP {status} with {body:?}"
            );
        }
    }
}
