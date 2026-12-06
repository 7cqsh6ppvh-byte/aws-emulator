// SPDX-License-Identifier: CC0-1.0

//! What a client on this service's `rpcv2Cbor` route reads off a refusal whose signature really
//! was computed and then TAMPERED with, beside the other refusals the same route answers.
//!
//! The rule under test: **every refusal made by the framework in FRONT of this service — one
//! that belongs to no shape of its API model — is named on the `rpcv2Cbor` route by the FULLY
//! QUALIFIED, coral service-package shape id of that framework class, the authentication refusal
//! included, and each class is the one for the failure that was made: a signature that does not
//! verify under a credential that DOES resolve is the invalid-signature class carrying AWS's
//! fixed SigV4 sentence, a key id that resolves to no credential the unknown-credential class, a
//! frame the route cannot read the serialization class, and an operation the service does not
//! have the unknown-operation class.** `__type` is the whole discriminator of a binary wire: a
//! bare local name — the legacy `<Code>` the `awsQuery` envelope of the same service names that
//! class by — resolves to no exception class at all, so a client that branches on it can tell
//! neither "your signature is wrong" from "your bytes are wrong" nor an authentication failure
//! (non-retryable, refresh your credentials) from a framing one.
//!
//! `tests/all/authentication_refusal_class.rs` holds the same rule across the three routes this
//! service declares, under a signature that was never computed at all. What these rows add is
//! the other end of it: the signature is the one the emulator's own verifier computes and then
//! differs from in a few characters, so what fails is the COMPARISON and nothing else about the
//! request — and the contrast legs beside it carry a signature that DOES verify, which is what
//! says the class a row earns follows from the failure rather than from the route.
//!
//! The rows differ along what the rule generalises over: WHICH framework failure is made (a
//! signature that does not verify, a credential that resolves to nothing, a frame that cannot be
//! read, an operation that does not exist), HOW a signature stops verifying (its last characters
//! replaced, its first character replaced, a signature computed over another body), WHICH
//! operation the refused request names (a write and a read), and WHICH status each class is
//! answered under. The positive control is the same well-formed frame signed and left alone,
//! which must be SERVED — without it a row asserting a refusal says nothing.
//!
//! The sentences belong to the whole tree rather than to this suite, so they are read from the
//! module that owns them (`service_common::authentication_refusal`); only the CLASSES, which are
//! this service's own, are stated here.

use std::sync::Arc;

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::CborCodec;
use aws_smithy_types::DateTime;
use service_common::authentication_refusal::{
    SIGNATURE_MISMATCH_MESSAGE, UNRESOLVED_CREDENTIAL_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::ops::types::{
    DescribeAlarmsInput, Dimension, MetricDatum, PutMetricDataInput, DESCRIBE_ALARMS_INPUT_SCHEMA,
    PUT_METRIC_DATA_INPUT_SCHEMA,
};
// The entries a client decodes out of an answer on this route: the service's own reader, so this
// suite holds no second definition of it.
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::service::cbor_error_envelope::error_entries;

/// The Region every row signs for, and the signing name its credential scope names — which is
/// what routes a request to this service.
const REGION: &str = "us-east-1";
const SIGNING_NAME: &str = "monitoring";

/// The Smithy service shape this route addresses in its path.
const SERVICE_SHAPE: &str = "GraniteServiceVersion20100801";

/// The member an error map on this route names its class in, and the two spellings the classes
/// below state a sentence under.
const TYPE_MEMBER: &str = "__type";
const MESSAGE_MEMBER: &str = "message";

/// The package every class of the framework in front of the service is named in: what a client
/// resolving an exception class matches the start of.
const FRAMEWORK_PACKAGE: &str = "com.amazon.coral.service#";

/// The classes that framework answers the four failures these rows make with, written out whole —
/// the value a client reads off the wire rather than composed the way the code composes it.
const INVALID_SIGNATURE: &str = "com.amazon.coral.service#InvalidSignatureException";
const UNRECOGNIZED_CLIENT: &str = "com.amazon.coral.service#UnrecognizedClientException";
const SERIALIZATION: &str = "com.amazon.coral.service#SerializationException";
const UNKNOWN_OPERATION: &str = "com.amazon.coral.service#UnknownOperationException";

/// The legacy code the `awsQuery` envelope of this same service names the signature failure by,
/// which is the bare local name no client of THIS route can resolve to a class.
const QUERY_WIRE_SIGNATURE_CODE: &str = "SignatureDoesNotMatch";

/// The authorization denial, which no row below may be answered: that is what a principal this
/// emulator DID resolve gets for an action its policies do not permit.
const AUTHORIZATION_DENIAL: &str = "AccessDenied";

/// The statuses this route answers each class under: the front door's own for a caller it cannot
/// authenticate, this protocol's routing status for a request it cannot route, and the caller's
/// own 400 for a frame it cannot read.
const REFUSED_STATUS: u16 = 403;
const NOT_ROUTED_STATUS: u16 = 404;
const UNREADABLE_STATUS: u16 = 400;

/// An access key id this emulator never issued, of the long-term form.
const NEVER_ISSUED_KEY: &str = "AKIAIOSFODNN7EXAMPLE";

/// The namespace the publishes of this suite address.
const NAMESPACE: &str = "Sim/CborSignature";

/// The host a client reaches this service's regional endpoint at.
fn endpoint_host() -> String {
    format!("{SIGNING_NAME}.{REGION}.amazonaws.com")
}

/// One emulator with this service mounted and request authentication ON — the front door the
/// emulator serves traffic in — together with the key pair it published for this run, the one
/// credential a request of these rows can have RESOLVE and verify under.
fn verifying_emulator() -> (MultiServiceRouter, Credentials) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    let published = match router.vended_credentials().into_iter().next() {
        Some(emulator_server::VendedCredentials::AwsAccessKey {
            access_key_id,
            secret_access_key,
        }) => Credentials::new(access_key_id, secret_access_key, None, None, "published"),
        other => panic!("with verification on the emulator must vend a key pair, got {other:?}"),
    };
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(engine),
    );
    (router, published)
}

/// `input` as the `rpcv2Cbor` request body a client sends: a definite-length CBOR frame written
/// through the protocol's own codec against the operation's input schema, so nothing here encodes
/// CBOR by hand.
fn request_body<I: SerializableStruct>(input_schema: &Schema, input: &I) -> Vec<u8> {
    let codec = CborCodec::default();
    let mut serializer = codec.create_serializer();
    serializer
        .write_struct(input_schema, input)
        .expect("the input shape serializes");
    serializer.finish()
}

/// A well-formed `PutMetricData` frame: one datapoint, dimensioned, stamped a minute back so it
/// sits inside the retention a publish is accepted within.
fn publish_frame() -> Vec<u8> {
    let a_minute_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs_f64()
        - 60.0;
    let input = PutMetricDataInput {
        namespace: NAMESPACE.to_string(),
        metric_data: Some(vec![MetricDatum {
            metric_name: "M".to_string(),
            dimensions: Some(vec![Dimension {
                name: "writer".to_string(),
                value: "cbor".to_string(),
            }]),
            timestamp: Some(DateTime::from_secs_f64(a_minute_ago)),
            value: Some(4.5),
            unit: Some("Count".to_string()),
            ..MetricDatum::default()
        }]),
        ..PutMetricDataInput::default()
    };
    request_body(PUT_METRIC_DATA_INPUT_SCHEMA, &input)
}

/// A well-formed `DescribeAlarms` frame: the read these rows address beside the write.
fn read_frame() -> Vec<u8> {
    request_body(
        DESCRIBE_ALARMS_INPUT_SCHEMA,
        &DescribeAlarmsInput::default(),
    )
}

/// One unsigned call on this route: `POST /service/{service}/operation/{operation}` with the
/// protocol's own discriminator and the headers a CBOR client sends.
fn cbor_request(operation: &str, body: Vec<u8>) -> ::http::Request<Vec<u8>> {
    ::http::Request::builder()
        .method("POST")
        .uri(format!("/service/{SERVICE_SHAPE}/operation/{operation}"))
        .header("host", endpoint_host())
        .header("content-type", "application/cbor")
        .header("accept", "application/cbor")
        .header("smithy-protocol", "rpc-v2-cbor")
        .body(body)
        .expect("a well-formed rpcv2Cbor request")
}

/// `request` signed with SigV4 by `credentials`, as an SDK signs one: the emulator verifies a
/// request by signing it again with this same signer, so a signature produced here is the one it
/// computes.
fn signed(
    mut request: ::http::Request<Vec<u8>>,
    credentials: &Credentials,
) -> ::http::Request<Vec<u8>> {
    let identity = credentials.clone().into();
    let params = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(SIGNING_NAME)
        .time(std::time::SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete");
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let headers = request.headers().iter().map(|(name, value)| {
        (
            name.as_str(),
            value.to_str().expect("a header of ASCII characters"),
        )
    });
    let signable = SignableRequest::new(
        &method,
        &uri,
        headers,
        SignableBody::Bytes(request.body()),
    )
    .expect("a signable request");
    let signing = sign(signable, &params.into()).expect("the request signs");
    signing.into_parts().0.apply_to_request_http1x(&mut request);
    request
}

/// The `Authorization` header of `request`, as the signer wrote it.
fn authorization(request: &::http::Request<Vec<u8>>) -> String {
    request
        .headers()
        .get("authorization")
        .expect("the signer wrote an Authorization header")
        .to_str()
        .expect("the header is ASCII")
        .to_string()
}

/// `header` with the last `count` characters of its `Signature=` field replaced by hex digits
/// that are not the ones there: the value keeps a signature's shape and length, so what fails is
/// the COMPARISON rather than the parse.
fn with_the_signature_tail_replaced(header: &str, count: usize) -> String {
    let (prefix, signature) = header
        .rsplit_once("Signature=")
        .expect("a signed header states its signature");
    let kept = signature.len().saturating_sub(count);
    let replaced: String = signature[kept..]
        .chars()
        .map(|held| if held == '0' { '1' } else { '0' })
        .collect();
    format!("{prefix}Signature={}{replaced}", &signature[..kept])
}

/// The same with the FIRST character of the signature replaced, so a verifier that compared only
/// a suffix would still answer the row.
fn with_the_signature_head_replaced(header: &str) -> String {
    let (prefix, signature) = header
        .rsplit_once("Signature=")
        .expect("a signed header states its signature");
    let mut characters = signature.chars();
    let first = characters.next().expect("a signature of some length");
    let replaced = if first == '0' { '1' } else { '0' };
    format!(
        "{prefix}Signature={replaced}{}",
        characters.collect::<String>()
    )
}

/// Dispatch `request` and answer the status and the body as answered.
async fn answered(
    router: &MultiServiceRouter,
    request: ::http::Request<Vec<u8>>,
) -> (u16, Vec<u8>) {
    let (parts, body) = request.into_parts();
    let request = ::http::Request::from_parts(parts, ::bytes::Bytes::from(body));
    let response = router.dispatch(request).await;
    (response.status().as_u16(), response.into_body().to_vec())
}

/// The value the answer's error map holds under `key`, as a client decoding the map reads it.
fn entry(case: &str, body: &[u8], key: &str) -> Option<String> {
    let entries = error_entries(body).unwrap_or_else(|| {
        panic!("case {case:?}: the error body must decode as a CBOR map, got {body:?}")
    });
    entries
        .iter()
        .find(|(member, _)| member == key)
        .map(|(_, value)| value.clone())
}

/// The class `body` names, which every row asserts.
fn named_class(case: &str, body: &[u8]) -> String {
    entry(case, body, TYPE_MEMBER)
        .unwrap_or_else(|| panic!("case {case:?}: the error map must name its class, got {body:?}"))
}

/// How a row's request stops being the one the emulator would accept.
#[derive(Debug, Clone, Copy)]
enum Presented {
    /// Signed by the published key pair and left exactly as the signer wrote it.
    AsSigned,
    /// Signed by it, then the last `n` characters of the signature replaced.
    TailReplaced(usize),
    /// Signed by it, then the first character of the signature replaced.
    HeadReplaced,
    /// Signed by it over the EMPTY CBOR map and then sent carrying the row's own body: a
    /// signature that verifies for another payload.
    SignedForAnotherBody,
    /// Signed by a key id the emulator never issued, so there is no credential to verify under.
    NeverIssuedKey,
}

/// The empty CBOR map, the body the `SignedForAnotherBody` presentation signs instead.
const EMPTY_CBOR_MAP: &[u8] = &[0xa0];

/// `operation`'s call, carrying `body`, as `presented` presents it.
fn presented_call(
    operation: &str,
    body: Vec<u8>,
    presented: Presented,
    published: &Credentials,
) -> ::http::Request<Vec<u8>> {
    match presented {
        Presented::AsSigned => signed(cbor_request(operation, body), published),
        Presented::TailReplaced(count) => {
            let request = signed(cbor_request(operation, body), published);
            let tampered = with_the_signature_tail_replaced(&authorization(&request), count);
            resigned_header(request, tampered)
        }
        Presented::HeadReplaced => {
            let request = signed(cbor_request(operation, body), published);
            let tampered = with_the_signature_head_replaced(&authorization(&request));
            resigned_header(request, tampered)
        }
        Presented::SignedForAnotherBody => {
            let other = signed(cbor_request(operation, EMPTY_CBOR_MAP.to_vec()), published);
            let header = authorization(&other);
            let request = cbor_request(operation, body);
            let request = with_the_signing_instant_of(request, &other);
            resigned_header(request, header)
        }
        Presented::NeverIssuedKey => {
            let never_issued = Credentials::new(
                NEVER_ISSUED_KEY,
                published.secret_access_key(),
                None,
                None,
                "never issued",
            );
            signed(cbor_request(operation, body), &never_issued)
        }
    }
}

/// `request` carrying `header` as its `Authorization`, in place of whatever it held.
fn resigned_header(
    mut request: ::http::Request<Vec<u8>>,
    header: String,
) -> ::http::Request<Vec<u8>> {
    request.headers_mut().insert(
        "authorization",
        header.parse().expect("an ASCII header value"),
    );
    request
}

/// `request` stamped with the instant `signed_at` was signed at: a signature is bound to the
/// `x-amz-date` it was computed over, so a row replaying one carries that same instant.
fn with_the_signing_instant_of(
    mut request: ::http::Request<Vec<u8>>,
    signed_at: &::http::Request<Vec<u8>>,
) -> ::http::Request<Vec<u8>> {
    let instant = signed_at
        .headers()
        .get("x-amz-date")
        .expect("the signer stamped the signing instant")
        .clone();
    request.headers_mut().insert("x-amz-date", instant);
    request
}

/// One row: how the request is presented, which operation it names, and the class and status this
/// route answers that failure with.
struct Row {
    case: &'static str,
    operation: &'static str,
    presented: Presented,
    status: u16,
    class: &'static str,
    /// The sentence the class states, where the failure's sentence is AWS's fixed text for it.
    message: Option<&'static str>,
}

#[tokio::test]
async fn a_signature_that_does_not_verify_names_the_frameworks_coral_class() {
    let (router, published) = verifying_emulator();

    let rows = vec![
        Row {
            case: "the last four characters of a computed signature replaced, on a write",
            operation: "PutMetricData",
            presented: Presented::TailReplaced(4),
            status: REFUSED_STATUS,
            class: INVALID_SIGNATURE,
            message: Some(SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            case: "the last four characters replaced, on a read",
            operation: "DescribeAlarms",
            presented: Presented::TailReplaced(4),
            status: REFUSED_STATUS,
            class: INVALID_SIGNATURE,
            message: Some(SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            case: "one character of a computed signature replaced",
            operation: "PutMetricData",
            presented: Presented::TailReplaced(1),
            status: REFUSED_STATUS,
            class: INVALID_SIGNATURE,
            message: Some(SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            case: "the FIRST character of a computed signature replaced",
            operation: "PutMetricData",
            presented: Presented::HeadReplaced,
            status: REFUSED_STATUS,
            class: INVALID_SIGNATURE,
            message: Some(SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            case: "a signature computed over another body",
            operation: "PutMetricData",
            presented: Presented::SignedForAnotherBody,
            status: REFUSED_STATUS,
            class: INVALID_SIGNATURE,
            message: Some(SIGNATURE_MISMATCH_MESSAGE),
        },
        Row {
            case: "a key id this emulator never issued",
            operation: "PutMetricData",
            presented: Presented::NeverIssuedKey,
            status: REFUSED_STATUS,
            class: UNRECOGNIZED_CLIENT,
            message: Some(UNRESOLVED_CREDENTIAL_MESSAGE),
        },
    ];

    for row in rows {
        let body = body_for(row.operation);
        let request = presented_call(row.operation, body, row.presented, &published);
        assert_refused(&router, &row, request).await;
    }
}

#[tokio::test]
async fn a_verified_caller_still_earns_the_framing_and_routing_classes() {
    // The contrast the rule needs: the rows above fail on the CREDENTIAL, and these on the bytes
    // and the path, under a signature that DOES verify — so the class a client resolves follows
    // from the failure that was made rather than from the route all of them travel on.
    let (router, published) = verifying_emulator();

    let rows = vec![
        (
            "a garbage frame, correctly signed",
            "PutMetricData",
            vec![0xff_u8, 0xff, 0xff, 0xff],
            UNREADABLE_STATUS,
            SERIALIZATION,
        ),
        (
            "a JSON body on the CBOR route, correctly signed",
            "PutMetricData",
            br#"{"Namespace":"json-not-cbor"}"#.to_vec(),
            UNREADABLE_STATUS,
            SERIALIZATION,
        ),
        (
            "a body carrying no bytes at all, correctly signed",
            "PutMetricData",
            Vec::new(),
            UNREADABLE_STATUS,
            SERIALIZATION,
        ),
        (
            "an operation this service does not have, correctly signed",
            "NoSuchOperationAtAll",
            EMPTY_CBOR_MAP.to_vec(),
            NOT_ROUTED_STATUS,
            UNKNOWN_OPERATION,
        ),
    ];

    for (case, operation, body, status, class) in rows {
        let row = Row {
            case,
            operation,
            presented: Presented::AsSigned,
            status,
            class,
            message: None,
        };
        let request = presented_call(operation, body, Presented::AsSigned, &published);
        assert_refused(&router, &row, request).await;
    }
}

#[tokio::test]
async fn the_same_frames_signed_and_left_alone_are_served() {
    // The positive control: every refusal above differs from one of these calls in the signature
    // it carries, the bytes it frames or the path it addresses, and in nothing else — so without
    // this, a row asserting a refusal would say nothing about WHY the request was refused.
    let (router, published) = verifying_emulator();
    for operation in ["PutMetricData", "DescribeAlarms"] {
        let request = signed(cbor_request(operation, body_for(operation)), &published);
        let (status, body) = answered(&router, request).await;
        assert_eq!(
            status,
            200,
            "case {operation:?} signed and left alone: expected it served, got {status} with \
             body {:?}",
            String::from_utf8_lossy(&body)
        );
    }
}

/// The well-formed body of `operation`, for the rows that carry one.
fn body_for(operation: &str) -> Vec<u8> {
    match operation {
        "DescribeAlarms" => read_frame(),
        _ => publish_frame(),
    }
}

/// Assert `request` is refused as `row` states: that status, that class named in the framework's
/// own package, and that sentence where the class states a fixed one.
async fn assert_refused(
    router: &MultiServiceRouter,
    row: &Row,
    request: ::http::Request<Vec<u8>>,
) {
    let case = format!("{} on {}", row.case, row.operation);
    let (status, body) = answered(router, request).await;
    assert_eq!(
        status, row.status,
        "case {case:?}: expected HTTP {}, got {status} with body {:?}",
        row.status,
        String::from_utf8_lossy(&body)
    );
    let named = named_class(&case, &body);
    assert_eq!(
        named, row.class,
        "case {case:?}: expected the class {:?}, got {named:?}",
        row.class
    );
    assert!(
        named.starts_with(FRAMEWORK_PACKAGE),
        "case {case:?}: expected a {FRAMEWORK_PACKAGE}-namespaced name, got {named:?}"
    );
    assert_ne!(
        named, QUERY_WIRE_SIGNATURE_CODE,
        "case {case:?}: the legacy query code names no class a client of this route can resolve"
    );
    assert_ne!(
        named, AUTHORIZATION_DENIAL,
        "case {case:?}: an authentication failure is not an authorization denial"
    );
    if let Some(expected) = row.message {
        let stated = entry(&case, &body, MESSAGE_MEMBER);
        assert_eq!(
            stated.as_deref(),
            Some(expected),
            "case {case:?}: expected AWS's own sentence under {MESSAGE_MEMBER:?}, got {stated:?}"
        );
    }
}
