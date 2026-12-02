// SPDX-License-Identifier: CC0-1.0

//! The CLASS and the WORDS this service answers a request the emulator's AUTHENTICATION layer
//! refused with, driven end to end over each of the three protocols its model declares, with
//! request authentication ON — the configuration the emulator serves traffic in.
//!
//! The rule under test: **a request whose credential the emulator will not accept is refused by
//! the framework in FRONT of the service, before any operation of this service is named, so the
//! class a client resolves that refusal to is one of that framework's request-handling classes
//! — named by its FULLY QUALIFIED, coral-namespaced shape id on the two routes whose error body
//! names a class in `__type`, and by the legacy code on the `awsQuery` wire, whose envelope
//! names a class by its `<Code>` — carrying AWS's fixed sentence for the failure the layer
//! reported.** `__type` is the whole discriminator of a binary wire: a bare local name resolves
//! to no exception class, so a client that branches on it cannot classify the refusal at all.
//!
//! These classes are the ones the adjacent protocol-level refusals of the same route are
//! already named in (`tests/all/cbor_protocol_level_refusals.rs`: an operation the service does
//! not have, and a body the route cannot read) — the authentication refusal is made by that
//! same layer, so it is named in that same package.
//!
//! The rows differ along what the rule generalises over: WHICH route the refused request
//! travels on (all three this service declares), WHICH credential failure the layer reported (a
//! key id that resolves to no credential, and a key id that DOES resolve under a signature that
//! does not verify), and WHICH operation the refused request named (a write and a read), so
//! what is answered follows from the credential and the route rather than from the call.
//!
//! The sentences belong to the whole tree rather than to this suite, so they are read from the
//! module that owns them (`service_common::authentication_refusal`); only the CLASSES, which
//! are this service's own, are stated here.

use std::sync::Arc;

use serde_json::Value;
use service_common::authentication_refusal::{
    SIGNATURE_MISMATCH_MESSAGE, UNRESOLVED_CREDENTIAL_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

// The entries a client decodes out of an answer on the CBOR route: the service's own reader, so
// this suite holds no second definition of it.
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::service::cbor_error_envelope::error_entries;

/// The Region every row signs for, and the signing name the credential scope names — which is
/// what routes a request to this service on every one of its protocols.
const REGION: &str = "us-east-1";
const SIGNING_NAME: &str = "monitoring";

/// The Smithy service shape the CBOR route addresses in its path, and the operation prefix the
/// `awsJson` route names in `x-amz-target`.
const SERVICE_SHAPE: &str = "GraniteServiceVersion20100801";

/// The API version an `awsQuery` client of this service sends in its form body.
const QUERY_API_VERSION: &str = "2010-08-01";

/// The host a client reaches this service's regional endpoint at.
fn endpoint_host() -> String {
    format!("{SIGNING_NAME}.{REGION}.amazonaws.com")
}

/// A signature value that is not the one the emulator computes for any of these requests: 64
/// hex digits, the shape a SigV4 signature has, so what fails is the COMPARISON rather than the
/// parse — the tampered signature of a request that is otherwise well formed.
const WRONG_SIGNATURE: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// An access key id this emulator never issued, of the long-term form.
const NEVER_ISSUED_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The classes this service answers the two credential failures with on the routes whose error
/// body names a class by its shape id, written out whole here — the value a client reads off
/// the wire, rather than composed the way the code composes it.
const UNRESOLVED_CREDENTIAL_CLASS: &str = "com.amazon.coral.service#UnrecognizedClientException";
const SIGNATURE_MISMATCH_CLASS: &str = "com.amazon.coral.service#InvalidSignatureException";

/// The same two failures as the `awsQuery` envelope names them: the legacy codes a query-era
/// client branches on, which that envelope carries in its `<Code>` and which name no package.
const UNRESOLVED_CREDENTIAL_CODE: &str = "InvalidClientTokenId";
const SIGNATURE_MISMATCH_CODE: &str = "SignatureDoesNotMatch";

/// The authorization denial, which no row below may be answered: that is what a principal this
/// emulator DID resolve gets for an action its policies do not permit, and an SDK branches on
/// exactly that difference.
const AUTHORIZATION_DENIAL: &str = "AccessDenied";

/// The status the emulator's front door answers a caller it cannot authenticate.
const REFUSED_STATUS: u16 = 403;

/// The package every class the framework in front of the service names is stated in: what the
/// issue's own check asserts of such a refusal, over and above the exact class.
const FRAMEWORK_PACKAGE: &str = "com.amazon.coral.service#";

/// One emulator with this service mounted and request authentication ON, together with the
/// access key id it published for this run — the one credential a request of these rows can
/// have RESOLVE.
fn verifying_emulator() -> (MultiServiceRouter, String) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    let access_key_id = match router.vended_credentials().into_iter().next() {
        Some(emulator_server::VendedCredentials::AwsAccessKey { access_key_id, .. }) => {
            access_key_id
        }
        other => panic!("with verification on the emulator must vend a key pair, got {other:?}"),
    };
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(engine),
    );
    (router, access_key_id)
}

/// The instant a row signs at, in SigV4's own `YYYYMMDDTHHMMSSZ` form, and the scope date it
/// falls on.
///
/// Read from the CLOCK rather than written down: a request signed at a fixed instant is refused
/// for the difference between that instant and the current time once the clock has moved past
/// the window SigV4 admits, and what these rows are about is the CREDENTIAL. Both halves come
/// from one reading, so the scope date and the signing instant can never name different days.
fn signed_at() -> (String, String) {
    let rendered = ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now())
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("the current instant renders in RFC 3339");
    let (date, time) = rendered
        .split_once('T')
        .expect("an RFC 3339 instant separates its date and time with 'T'");
    let date: String = date.chars().filter(|held| held.is_ascii_digit()).collect();
    let time: String = time
        .chars()
        .filter(|held| held.is_ascii_digit())
        .take(6)
        .collect();
    (format!("{date}T{time}Z"), date)
}

/// Which route a row's refused request travels on: the three protocols this service's model
/// declares side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// `POST /service/{Service}/operation/{Operation}` with `smithy-protocol: rpc-v2-cbor`.
    Cbor,
    /// `POST /` with `x-amz-target` and the JSON media type.
    Json,
    /// `POST /` with a form body naming the `Action`.
    Query,
}

/// The empty CBOR map, which is the one item this protocol's encoder writes for an input whose
/// members are all optional — a body the route can read, so nothing about the body is what a
/// row's refusal is about.
const EMPTY_CBOR_MAP: &[u8] = &[0xa0];

/// Dispatch one call on `route`, signed with `access_key_id` and a signature that is not the one
/// the emulator computes, answering the HTTP status and the body as answered.
async fn refused_call(
    router: &MultiServiceRouter,
    route: Route,
    access_key_id: &str,
    operation: &str,
) -> (u16, Vec<u8>) {
    let (signing_instant, signing_date) = signed_at();
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/{signing_date}/{REGION}/{SIGNING_NAME}/\
         aws4_request, SignedHeaders=host;x-amz-date, Signature={WRONG_SIGNATURE}"
    );
    let mut builder = ::http::Request::builder()
        .method("POST")
        .header("host", endpoint_host())
        .header("x-amz-date", &signing_instant)
        .header("authorization", authorization);
    let body: Vec<u8> = match route {
        Route::Cbor => {
            builder = builder
                .uri(format!("/service/{SERVICE_SHAPE}/operation/{operation}"))
                .header("content-type", "application/cbor")
                .header("accept", "application/cbor")
                .header("smithy-protocol", "rpc-v2-cbor");
            EMPTY_CBOR_MAP.to_vec()
        }
        Route::Json => {
            builder = builder
                .uri("/")
                .header("content-type", "application/x-amz-json-1.0")
                .header("x-amz-target", format!("{SERVICE_SHAPE}.{operation}"));
            b"{}".to_vec()
        }
        Route::Query => {
            builder = builder
                .uri("/")
                .header("content-type", "application/x-www-form-urlencoded");
            format!("Action={operation}&Version={QUERY_API_VERSION}").into_bytes()
        }
    };
    let request = builder
        .body(::bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.into_body().to_vec())
}

/// The class and the sentence `body` states, read the way a client of `route` reads them.
fn stated(case: &str, route: Route, body: &[u8]) -> (String, String) {
    match route {
        Route::Cbor => {
            let entries = error_entries(body).unwrap_or_else(|| {
                panic!("case {case:?}: the error body must decode as a CBOR map, got {body:?}")
            });
            let read = |key: &str| {
                entries
                    .iter()
                    .find(|(member, _)| member == key)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_default()
            };
            (read("__type"), read("message"))
        }
        Route::Json => {
            let document: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
            let read = |key: &str| {
                document
                    .get(key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            (read("__type"), read("message"))
        }
        Route::Query => {
            let text = String::from_utf8_lossy(body).into_owned();
            (
                element(&text, "Code").unwrap_or_default(),
                element(&text, "Message").unwrap_or_default(),
            )
        }
    }
}

/// The text of the first `<tag>` element of an `awsQuery` envelope, read with the XML reader
/// this crate's tests read that wire with.
fn element(body: &str, tag: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(body);
    let mut inside = false;
    loop {
        match reader.read_event().ok()? {
            quick_xml::events::Event::Start(start) => {
                inside = start.name().as_ref() == tag.as_bytes();
            }
            quick_xml::events::Event::Text(chunk) if inside => {
                return Some(chunk.xml10_content().ok()?.into_owned());
            }
            quick_xml::events::Event::Eof => return None,
            _ => continue,
        }
    }
}

/// Which credential a row presents.
#[derive(Debug, Clone, Copy)]
enum Presented {
    /// An access key id this emulator never issued, so it resolves to no credential.
    NeverIssued,
    /// The key id the emulator published for this run, which DOES resolve — so what the row is
    /// about is the signature computed under its secret.
    PublishedKey,
}

/// One row: the route the refused request travels on, the credential it presents, and the class
/// and sentence this service answers for that failure on that route.
struct Row {
    case: &'static str,
    route: Route,
    presented: Presented,
    class: &'static str,
    message: &'static str,
}

/// The operations the rows address: a WRITE and a READ, so the answer is shown to follow from
/// the credential rather than from the call.
const OPERATIONS: &[&str] = &["PutMetricData", "DescribeAlarms"];

#[tokio::test]
async fn an_authentication_refusal_names_the_framework_class_of_the_route_it_travels_on() {
    let (mut router, published) = verifying_emulator();

    let rows = vec![
        Row {
            case: "a tampered signature on the CBOR route",
            route: Route::Cbor,
            presented: Presented::PublishedKey,
            class: SIGNATURE_MISMATCH_CLASS,
            message: SIGNATURE_MISMATCH_MESSAGE,
        },
        Row {
            case: "a key id that resolves to nothing, on the CBOR route",
            route: Route::Cbor,
            presented: Presented::NeverIssued,
            class: UNRESOLVED_CREDENTIAL_CLASS,
            message: UNRESOLVED_CREDENTIAL_MESSAGE,
        },
        Row {
            case: "a tampered signature on the JSON route",
            route: Route::Json,
            presented: Presented::PublishedKey,
            class: SIGNATURE_MISMATCH_CLASS,
            message: SIGNATURE_MISMATCH_MESSAGE,
        },
        Row {
            case: "a key id that resolves to nothing, on the JSON route",
            route: Route::Json,
            presented: Presented::NeverIssued,
            class: UNRESOLVED_CREDENTIAL_CLASS,
            message: UNRESOLVED_CREDENTIAL_MESSAGE,
        },
        Row {
            case: "a tampered signature on the query wire",
            route: Route::Query,
            presented: Presented::PublishedKey,
            class: SIGNATURE_MISMATCH_CODE,
            message: SIGNATURE_MISMATCH_MESSAGE,
        },
        Row {
            case: "a key id that resolves to nothing, on the query wire",
            route: Route::Query,
            presented: Presented::NeverIssued,
            class: UNRESOLVED_CREDENTIAL_CODE,
            message: UNRESOLVED_CREDENTIAL_MESSAGE,
        },
    ];

    for Row {
        case,
        route,
        presented,
        class: expected_class,
        message: expected_message,
    } in rows
    {
        let access_key_id = match presented {
            Presented::NeverIssued => NEVER_ISSUED_KEY.to_string(),
            Presented::PublishedKey => published.clone(),
        };
        for operation in OPERATIONS {
            let case = format!("{case} on {operation}");
            let (status, body) = refused_call(&router, route, &access_key_id, operation).await;
            assert_eq!(
                status, REFUSED_STATUS,
                "case {case:?}: expected HTTP {REFUSED_STATUS}, got {status} with body {:?}",
                String::from_utf8_lossy(&body)
            );
            let (class, message) = stated(&case, route, &body);
            assert_eq!(
                (class.as_str(), message.as_str()),
                (expected_class, expected_message),
                "case {case:?}: expected the class {expected_class:?} with AWS's own wording, \
                 got {class:?} with {message:?}"
            );
            assert_ne!(
                class.as_str(), AUTHORIZATION_DENIAL,
                "case {case:?}: an authentication failure must not be answered as an \
                 authorization denial, got {class:?}"
            );
            // The whole point of the class on a `__type` wire: a client resolves an exception
            // class by matching that value, so the name has to carry the package of the layer
            // that refused the request.
            if route != Route::Query {
                assert!(
                    class.starts_with(FRAMEWORK_PACKAGE),
                    "case {case:?}: expected a {FRAMEWORK_PACKAGE}-namespaced name, got {class:?}"
                );
            }
        }
    }

    // The contrast the rule needs: the refusals above are the CREDENTIAL's, not this service
    // declining to serve the route — the very same CBOR call, with the very same tampered
    // signature, is served once authentication is not enforced.
    router.set_request_authentication(false);
    let (status, body) = refused_call(&router, Route::Cbor, &published, "DescribeAlarms").await;
    assert_eq!(
        status,
        200,
        "case the same call with authentication off: expected it served, got {status} with body \
         {:?}",
        String::from_utf8_lossy(&body)
    );
}
