// SPDX-License-Identifier: CC0-1.0

//! What this media endpoint answers when the emulator carries no store for this service.
//!
//! The rule under test: an operation that IS implemented and cannot run because this
//! emulator was assembled without the state it reads answers the server-side fault it is —
//! HTTP 500 with the error code `InternalFailure` and the one sentence this service states
//! for a missing media store — and never the scaffold signal (HTTP 501 `NotImplemented`),
//! which claims the operation has no implementation at all. The fault is on the server, so
//! nothing the caller sent changes the answer, and both routes of the one endpoint answer
//! it identically.
//!
//! The table's rows differ along what the rule generalises over: the ROUTE (the modelled
//! read `POST /getMedia` and the ingest front end `POST /putMedia` beside it), the stream
//! identifier the request names (by name, by ARN, both at once, neither), the
//! `StartSelectorType` and whether its companion member is there, how a session's Cluster
//! timecodes are read, and whether the request is one that would otherwise be served, be
//! refused as an invalid argument or be refused as an absent stream.
//!
//! An engine of any type other than the shared `InMemoryEngine` is exactly the emulator
//! assembled without this service's store — the condition `state::service_state` answers
//! `None` for, and the branch this suite pins — so the same table is driven twice: once
//! over such an engine, where every row must earn the server fault, and once over the
//! shared engine, where every row must get PAST the store and earn its own answer. The
//! second run is what shows the 500 came from the missing store and from nothing else.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;
use media::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The host a `GetDataEndpoint` answer points a data-plane call at in this suite: a host
/// that NAMES this service family, so the address narrows nothing and each route's own
/// handler decides.
const ENDPOINT_HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The SigV4 credential scope every request carries: its service field is the routing key
/// the five Kinesis Video services share.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20261204/us-east-1/kinesisvideo/aws4_request, \
     SignedHeaders=host, Signature=0000";

/// The error code a fault of this emulator's own assembly is stated under, on either
/// route: not a limit the caller reached and not a fault in its request.
const INTERNAL_FAILURE: &str = "InternalFailure";

/// The ONE sentence both routes answer a missing media store with, written out here so a
/// route that drifted from the other is caught.
const STORE_UNAVAILABLE: &str = "The media store is unavailable.";

/// An engine that carries no store for this service.
///
/// `media::state::service_state` answers the shared `InMemoryEngine` alone, so a service
/// mounted on any other engine type is the emulator assembled without this service's
/// store. It holds no state at all, and nothing can be registered on it.
#[derive(Debug, Default)]
struct NoMediaStore;

/// One request under test: where it goes, the headers it carries beyond the common ones,
/// and its body.
struct Row {
    case: &'static str,
    path: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

/// A modelled read of this endpoint carrying `body`.
fn read(case: &'static str, body: &serde_json::Value) -> Row {
    Row {
        case,
        path: "/getMedia",
        headers: vec![("content-type", "application/json".to_string())],
        body: serde_json::to_vec(body).expect("the request body serializes"),
    }
}

/// An ingest session addressed by `addressing`, with its timecodes read as
/// `timecode_type`, carrying `body` as its container.
fn ingest(
    case: &'static str,
    addressing: (&'static str, &str),
    timecode_type: &'static str,
    body: &[u8],
) -> Row {
    let producer_start = SystemTime::UNIX_EPOCH + Duration::from_millis(1_761_000_000_000);
    let seconds = producer_start
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
        / 1000.0;
    Row {
        case,
        path: "/putMedia",
        headers: vec![
            (addressing.0, addressing.1.to_string()),
            ("x-amzn-fragment-timecode-type", timecode_type.to_string()),
            ("x-amzn-producer-start-timestamp", format!("{seconds:.3}")),
            // The header a producer declares the payload hash its signature covers in;
            // without it the ingest front end refuses the request before it reads
            // anything else.
            ("x-amz-content-sha256", "UNSIGNED-PAYLOAD".to_string()),
        ],
        body: body.to_vec(),
    }
}

/// A stream ARN of the shape the control plane mints, for a row that addresses a stream by
/// ARN. Nothing registered it: a missing store is answered before any registry is read.
const STREAM_ARN: &str = "arn:aws:kinesisvideo:us-east-1:000000000000:stream/probe/1761000000";

/// Every request form the two routes of this endpoint take, spanning what the rule
/// generalises over.
fn rows() -> Vec<Row> {
    vec![
        read(
            "a read from the earliest chunk, addressed by name",
            &serde_json::json!({
                "StreamName": "probe",
                "StartSelector": { "StartSelectorType": "EARLIEST" },
            }),
        ),
        read(
            "a read of the live edge, addressed by ARN",
            &serde_json::json!({
                "StreamARN": STREAM_ARN,
                "StartSelector": { "StartSelectorType": "NOW" },
            }),
        ),
        read(
            "a read resuming from a continuation token",
            &serde_json::json!({
                "StreamName": "probe",
                "StartSelector": {
                    "StartSelectorType": "CONTINUATION_TOKEN",
                    "ContinuationToken": "kvm-0-0",
                },
            }),
        ),
        read(
            "a read starting after a fragment number",
            &serde_json::json!({
                "StreamName": "probe",
                "StartSelector": {
                    "StartSelectorType": "FRAGMENT_NUMBER",
                    "AfterFragmentNumber": "1",
                },
            }),
        ),
        read(
            "a read starting at a producer timestamp",
            &serde_json::json!({
                "StreamARN": STREAM_ARN,
                "StartSelector": {
                    "StartSelectorType": "PRODUCER_TIMESTAMP",
                    "StartTimestamp": 1_761_000_000.0,
                },
            }),
        ),
        read(
            "a read starting at a server timestamp",
            &serde_json::json!({
                "StreamName": "probe",
                "StartSelector": {
                    "StartSelectorType": "SERVER_TIMESTAMP",
                    "StartTimestamp": 1_761_000_000.0,
                },
            }),
        ),
        read(
            // Would otherwise be refused as the invalid argument it is: the two
            // identifiers name one resource.
            "a read naming both stream identifiers",
            &serde_json::json!({
                "StreamName": "probe",
                "StreamARN": STREAM_ARN,
                "StartSelector": { "StartSelectorType": "EARLIEST" },
            }),
        ),
        read(
            // Would otherwise be refused as the invalid argument it is: no stream named.
            "a read naming neither stream identifier",
            &serde_json::json!({
                "StartSelector": { "StartSelectorType": "EARLIEST" },
            }),
        ),
        read(
            // Would otherwise be refused as the invalid argument it is: the selector type
            // names no companion member.
            "a read whose selector carries no companion member",
            &serde_json::json!({
                "StreamName": "probe",
                "StartSelector": { "StartSelectorType": "FRAGMENT_NUMBER" },
            }),
        ),
        ingest(
            "an ingest session addressed by name, RELATIVE timecodes",
            ("x-amzn-stream-name", "probe"),
            "RELATIVE",
            b"not-a-container",
        ),
        ingest(
            "an ingest session addressed by ARN, ABSOLUTE timecodes",
            ("x-amzn-stream-arn", STREAM_ARN),
            "ABSOLUTE",
            b"not-a-container",
        ),
        ingest(
            // Would otherwise be reported in band as the unreadable container it is.
            "an ingest session carrying no media at all",
            ("x-amzn-stream-name", "probe"),
            "RELATIVE",
            b"",
        ),
    ]
}

/// Mount this service alone on `engine` and dispatch through the assembled router, as the
/// production router does.
fn router<Eng: Send + Sync + 'static>(engine: Arc<Eng>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    // No authenticator is registered in this process, so the signature itself is not
    // checked: what each row exercises is the handler, not the credential.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn dispatch(router: &MultiServiceRouter, row: &Row) -> http::Response<Bytes> {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{ENDPOINT_HOST}{}", row.path))
        .header("host", ENDPOINT_HOST)
        .header("authorization", AUTHORIZATION);
    for (name, value) in &row.headers {
        request = request.header(*name, value.clone());
    }
    router
        .dispatch(
            request
                .body(Bytes::from(row.body.clone()))
                .expect("a well-formed request"),
        )
        .await
}

fn status(response: &http::Response<Bytes>) -> u16 {
    response.status().as_u16()
}

fn error_code(response: &http::Response<Bytes>) -> String {
    response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

fn text(response: &http::Response<Bytes>) -> String {
    String::from_utf8_lossy(response.body()).to_string()
}

/// The message an answer states, in either envelope this endpoint writes one in: the
/// modelled error shape's `message` member, or the ingest plane's `Message`.
fn message(response: &http::Response<Bytes>) -> String {
    let parsed: serde_json::Value =
        serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null);
    parsed
        .get("Message")
        .or_else(|| parsed.get("message"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// RULE: with no store for this service on the engine, every request to either route of
/// this endpoint is answered HTTP 500 `InternalFailure` with the one sentence this service
/// states for a missing media store — never the 501 `NotImplemented` that would claim the
/// operation is unwritten.
#[tokio::test]
async fn a_missing_media_store_is_answered_as_this_emulators_own_internal_failure() {
    let router = router(Arc::new(NoMediaStore));

    for row in rows() {
        let case = row.case;
        let response = dispatch(&router, &row).await;
        let body = text(&response);

        assert_eq!(
            status(&response),
            500,
            "case {case:?}: expected HTTP 500 for a store this emulator was assembled \
             without, got {} ({})",
            status(&response),
            body
        );
        assert_eq!(
            error_code(&response),
            INTERNAL_FAILURE,
            "case {case:?}: expected the error code {INTERNAL_FAILURE}, got {:?} ({body})",
            error_code(&response)
        );
        assert_eq!(
            message(&response),
            STORE_UNAVAILABLE,
            "case {case:?}: expected the sentence {STORE_UNAVAILABLE:?}, got {:?}",
            message(&response)
        );
        assert!(
            !body.contains("NotImplemented") && !body.contains("scaffolded"),
            "case {case:?}: an implemented operation must not claim to be unwritten, \
             got {body}"
        );
    }
}

/// RULE, the other way round: on the shared engine every one of those same requests gets
/// PAST the store and earns the answer its own request form owes — so the server fault
/// above is the missing store speaking and nothing else.
#[tokio::test]
async fn the_same_requests_get_past_the_store_on_the_shared_engine() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let router = router(engine);

    for row in rows() {
        let case = row.case;
        let response = dispatch(&router, &row).await;
        let body = text(&response);

        assert_ne!(
            status(&response),
            500,
            "case {case:?}: the shared engine carries this service's store, so no request \
             may answer the emulator's own fault, got {body}"
        );
        assert_ne!(
            status(&response),
            501,
            "case {case:?}: this operation is implemented, so nothing may answer the \
             scaffold signal, got {body}"
        );
        assert!(
            error_code(&response) != INTERNAL_FAILURE
                && !body.contains("NotImplemented")
                && !body.contains("scaffolded"),
            "case {case:?}: expected this request form's own answer, got {} {:?} ({body})",
            status(&response),
            error_code(&response)
        );
    }
}
