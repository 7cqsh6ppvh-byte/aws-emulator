// SPDX-License-Identifier: CC0-1.0

//! How this service refuses an INVOCATION whose payload is past the cap of its invocation
//! type, and what such a refused request is worth to a client reading the function's own
//! metrics.
//!
//! Two rules are under test, each over a table of inputs the recorded case is one row of:
//!
//! 1. **An invocation whose payload is past the cap of its invocation type is refused `413`
//!    with the error code AWS answers (`RequestEntityTooLargeException`, the wire code of the
//!    modelled `RequestTooLargeException`, `@httpError(413)`) and a message naming the size
//!    the request actually carried, the invocation type whose cap it passed and that cap**:
//!    `<size> byte payload is too large for the <InvocationType> invocation type (limit
//!    <limit> bytes)` — the three things a caller acts on, since they say how far over the
//!    request was and which choice imposed the cap. The rows differ along what the rule
//!    generalises over: the entry point the payload arrives through (`Invoke`,
//!    `InvokeWithResponseStream`), the invocation type (named, defaulted), the cap that type
//!    is held to (the synchronous one, the asynchronous one) and the size class around it
//!    (far under, exactly at, one byte over, far over).
//! 2. **A request refused at that cap is no invocation of the function**: it never reaches
//!    the function, so it contributes no `AWS/Lambda` `Invocations` datapoint, while an
//!    admitted invocation beside it contributes exactly one. That half is read where a client
//!    reads it — CloudWatch's own `GetMetricStatistics` over the series Lambda publishes,
//!    with CloudWatch mounted beside Lambda on one engine.
//!
//! The namespace, metric, unit and dimension names are written as literals taken from the AWS
//! Lambda metric reference rather than from this crate's constants, so a series published
//! under a name no AWS reader would ask for fails here.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{create_active_function, package_bytes, send, Answer};
use crate::kinesis_event_source_delivery::cloudwatch;

/// "For synchronous invocations, the maximum payload size is 6 MB" (the model's own `Invoke`
/// documentation), written out here rather than read from the crate under test.
const SYNCHRONOUS_CAP: usize = 6 * 1024 * 1024;

/// "For asynchronous invocations, the maximum payload size is 1 MB" (the same sentence).
pub(crate) const ASYNCHRONOUS_CAP: usize = 1024 * 1024;

/// The error code AWS answers a payload past its cap with, and the status the modelled
/// `RequestTooLargeException` declares (`@httpError(413)`).
pub(crate) const TOO_LARGE_CODE: &str = "RequestEntityTooLargeException";
/// See [`TOO_LARGE_CODE`].
pub(crate) const TOO_LARGE_STATUS: u16 = 413;

/// Where `Invoke` is bound (`POST /2015-03-31/functions/{FunctionName}/invocations`).
pub(crate) const INVOCATIONS_URI: &str = "/2015-03-31/functions";

/// Where `InvokeWithResponseStream` is bound
/// (`POST /2021-11-15/functions/{FunctionName}/response-streaming-invocations`).
const RESPONSE_STREAMING_URI: &str = "/2021-11-15/functions";

/// The request header `Invoke$InvocationType` is bound to.
pub(crate) const INVOCATION_TYPE_HEADER: &str = "x-amz-invocation-type";

/// The invocation type an invocation naming none is: "RequestResponse (default) – Invoke the
/// function synchronously" (the model's own `InvocationType` documentation).
const DEFAULT_TYPE: &str = "RequestResponse";

/// The namespace Lambda's own metrics live in, the series this suite reads, its unit and the
/// dimensions it is reported per (the AWS Lambda metric reference).
const NAMESPACE: &str = "AWS/Lambda";
/// See [`NAMESPACE`].
const INVOCATIONS_SERIES: &str = "Invocations";
/// See [`NAMESPACE`].
const COUNT_UNIT: &str = "Count";
/// See [`NAMESPACE`].
const FUNCTION_DIMENSION: &str = "FunctionName";
/// See [`NAMESPACE`].
const RESOURCE_DIMENSION: &str = "Resource";

/// The `Period`, in seconds, every read uses: the one-minute granularity Lambda's own series
/// are stored at.
const PERIOD_SECS: i64 = 60;

/// How far either side of now a read's window reaches, in seconds — wide enough that the
/// minute a datapoint was published in is inside it however a run straddles a minute boundary.
const WINDOW_SECS: f64 = 600.0;

/// How long the metering half waits for a datapoint the invocation owes, and how often it
/// looks while waiting. Generous on purpose: nothing here is asserted about how fast the host
/// runs, and the wait is for the CONDITION rather than for a span.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const LOOK: Duration = Duration::from_millis(25);

/// Which entry point a payload arrives through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// `Invoke`, the buffered entry point.
    Invoke,
    /// `InvokeWithResponseStream`, whose request half is a synchronous invocation's.
    ResponseStream,
}

/// One row: how the payload arrives, how big it is, and the refusal it must be answered with
/// (`None` for a payload within its cap).
struct Row {
    case: &'static str,
    surface: Surface,
    /// The `InvocationType` header the request carries, or none at all.
    invocation_type: Option<&'static str>,
    bytes: usize,
    /// `(the invocation type the message must name, the cap it must state)`.
    refused: Option<(&'static str, usize)>,
}

/// The rows. Every refusal's type and cap is written out rather than derived from the row's
/// own header, so a row cannot agree with the code that answered it.
const ROWS: &[Row] = &[
    Row {
        case: "no type named, far under the synchronous cap",
        surface: Surface::Invoke,
        invocation_type: None,
        bytes: 32,
        refused: None,
    },
    Row {
        case: "no type named, exactly the synchronous cap",
        surface: Surface::Invoke,
        invocation_type: None,
        bytes: SYNCHRONOUS_CAP,
        refused: None,
    },
    Row {
        case: "no type named, one byte over the synchronous cap",
        surface: Surface::Invoke,
        invocation_type: None,
        bytes: SYNCHRONOUS_CAP + 1,
        refused: Some(("RequestResponse", SYNCHRONOUS_CAP)),
    },
    Row {
        case: "RequestResponse, one byte over its cap",
        surface: Surface::Invoke,
        invocation_type: Some("RequestResponse"),
        bytes: SYNCHRONOUS_CAP + 1,
        refused: Some(("RequestResponse", SYNCHRONOUS_CAP)),
    },
    Row {
        case: "RequestResponse, far over its cap",
        surface: Surface::Invoke,
        invocation_type: Some("RequestResponse"),
        bytes: SYNCHRONOUS_CAP + 8_192,
        refused: Some(("RequestResponse", SYNCHRONOUS_CAP)),
    },
    Row {
        case: "DryRun, which is held to the synchronous cap",
        surface: Surface::Invoke,
        invocation_type: Some("DryRun"),
        bytes: SYNCHRONOUS_CAP + 2,
        refused: Some(("DryRun", SYNCHRONOUS_CAP)),
    },
    Row {
        case: "Event, exactly its own cap",
        surface: Surface::Invoke,
        invocation_type: Some("Event"),
        bytes: ASYNCHRONOUS_CAP,
        refused: None,
    },
    Row {
        case: "Event, one byte over its own cap",
        surface: Surface::Invoke,
        invocation_type: Some("Event"),
        bytes: ASYNCHRONOUS_CAP + 1,
        refused: Some(("Event", ASYNCHRONOUS_CAP)),
    },
    Row {
        case: "Event, far over its own cap",
        surface: Surface::Invoke,
        invocation_type: Some("Event"),
        bytes: ASYNCHRONOUS_CAP + 7_777,
        refused: Some(("Event", ASYNCHRONOUS_CAP)),
    },
    Row {
        case: "the response-streaming entry point, exactly the synchronous cap",
        surface: Surface::ResponseStream,
        invocation_type: None,
        bytes: SYNCHRONOUS_CAP,
        refused: None,
    },
    Row {
        case: "the response-streaming entry point, one byte over the synchronous cap",
        surface: Surface::ResponseStream,
        invocation_type: None,
        bytes: SYNCHRONOUS_CAP + 1,
        refused: Some(("RequestResponse", SYNCHRONOUS_CAP)),
    },
    Row {
        case: "the response-streaming entry point naming RequestResponse, far over the cap",
        surface: Surface::ResponseStream,
        invocation_type: Some("RequestResponse"),
        bytes: SYNCHRONOUS_CAP + 4_096,
        refused: Some(("RequestResponse", SYNCHRONOUS_CAP)),
    },
];

/// Lambda and CloudWatch on one engine: the series Lambda publishes is CloudWatch's, so it is
/// read in-process through CloudWatch's own surface — the shape `core/router/src/lib.rs`
/// mounts them in.
fn emulator(engine: &Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(engine),
        ),
    );
    router
}

/// A JSON payload of exactly `bytes` bytes: a quoted string padded to length, so the size the
/// refusal states is the size the request carried and the body is still the JSON an invocation
/// carries.
pub(crate) fn payload_of(bytes: usize) -> Vec<u8> {
    format!("\"{}\"", "p".repeat(bytes.saturating_sub(2))).into_bytes()
}

/// The sentence a payload of `bytes` past the cap of `named_type` is refused with: the size
/// submitted, the invocation type that imposed the cap, and the cap.
///
/// `pub(crate)` because it is the ONE sentence every invocation payload is refused in, so the
/// suites that reach the cap through other surfaces state it from here rather than wording a
/// second copy of it.
pub(crate) fn payload_sentence(bytes: usize, named_type: &str, cap: usize) -> String {
    format!(
        "{bytes} byte payload is too large for the {named_type} invocation type (limit {cap} \
         bytes)"
    )
}

/// Drive one payload at `function` through `surface`, naming `invocation_type` when a row
/// does.
async fn invoke(
    router: &MultiServiceRouter,
    surface: Surface,
    function: &str,
    invocation_type: Option<&str>,
    payload: Vec<u8>,
) -> Answer {
    let uri = match surface {
        Surface::Invoke => format!("{INVOCATIONS_URI}/{function}/invocations"),
        Surface::ResponseStream => {
            format!("{RESPONSE_STREAMING_URI}/{function}/response-streaming-invocations")
        }
    };
    let headers: Vec<(&str, String)> = invocation_type
        .map(|named| vec![(INVOCATION_TYPE_HEADER, named.to_string())])
        .unwrap_or_default();
    send(
        router,
        "POST",
        &uri,
        "application/octet-stream",
        payload,
        &headers,
    )
    .await
}

/// The message a refusal carries, read from the member AWS's recorded body names it in. A
/// body that carries no such document — an accepted invocation answers an empty one, and the
/// response-streaming entry point answers an event stream — carries no message at all.
fn message(answered: &Answer) -> String {
    let document: Value = serde_json::from_slice(&answered.body).unwrap_or(Value::Null);
    document
        .get("Message")
        .or_else(|| document.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Now, in the epoch seconds a stored datapoint is stamped with.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The `Invocations` datapoints CloudWatch holds for the series `dimensions` identify.
async fn invocation_datapoints(
    router: &MultiServiceRouter,
    case: &str,
    dimensions: &Value,
) -> Vec<Value> {
    let now = now_secs();
    let (status, stats) = cloudwatch(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": NAMESPACE,
            "MetricName": INVOCATIONS_SERIES,
            "Dimensions": dimensions,
            "StartTime": now - WINDOW_SECS,
            "EndTime": now + WINDOW_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["Sum"],
            "Unit": COUNT_UNIT,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetMetricStatistics({INVOCATIONS_SERIES}, {dimensions}) answered \
         {status} {stats}"
    );
    stats["Datapoints"].as_array().cloned().unwrap_or_default()
}

/// What the series `dimensions` identify reports over the whole window: the SUM, which is the
/// magnitude a client bills or alarms on. A series with no datapoint at all sums to zero.
async fn invocation_sum(router: &MultiServiceRouter, case: &str, dimensions: &Value) -> f64 {
    invocation_datapoints(router, case, dimensions)
        .await
        .iter()
        .filter_map(|point| point["Sum"].as_f64())
        .sum()
}

/// The dimension set of the series reported per function.
fn function_dimensions(function: &str) -> Value {
    json!([{ "Name": FUNCTION_DIMENSION, "Value": function }])
}

/// The dimension set of the series reported per addressed resource, which for an unqualified
/// invocation is the function itself.
fn resource_dimensions(function: &str) -> Value {
    json!([
        { "Name": FUNCTION_DIMENSION, "Value": function },
        { "Name": RESOURCE_DIMENSION, "Value": function },
    ])
}

/// RULE 1: a payload past the cap of its invocation type is refused 413 with AWS's payload
/// sentence — the size submitted, the invocation type whose cap it passed and that cap — and a
/// payload within its cap is carried.
#[tokio::test]
async fn a_payload_past_its_invocation_types_cap_names_the_size_the_type_and_the_cap() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator(&engine);
    create_active_function(&router, &engine, "payload-cap", &package_bytes(64)).await;

    for row in ROWS {
        let case = row.case;
        let payload = payload_of(row.bytes);
        assert_eq!(
            payload.len(),
            row.bytes,
            "case {case:?}: the row's own payload must be {} bytes, got {}",
            row.bytes,
            payload.len()
        );
        let answered = invoke(
            &router,
            row.surface,
            "payload-cap",
            row.invocation_type,
            payload,
        )
        .await;
        match row.refused {
            None => {
                assert_ne!(
                    answered.status, TOO_LARGE_STATUS,
                    "case {case:?}: a payload within its cap must be carried, got {} {}",
                    answered.status,
                    String::from_utf8_lossy(&answered.body)
                );
                assert!(
                    !message(&answered).contains("too large"),
                    "case {case:?}: a payload within its cap must not be refused for its \
                     size, got {:?}",
                    message(&answered)
                );
            }
            Some((named_type, cap)) => {
                assert_eq!(
                    answered.status, TOO_LARGE_STATUS,
                    "case {case:?}: expected the status the model declares, got {} {}",
                    answered.status,
                    String::from_utf8_lossy(&answered.body)
                );
                // The wire code AWS records for this refusal is the name of the entity that
                // was too large rather than of the modelled shape, and it is recorded for
                // the BUFFERED entry point: the response-streaming route answers its own
                // modelled error, so only the buffered rows pin the recorded code.
                if row.surface == Surface::Invoke {
                    assert_eq!(
                        answered.error_code(),
                        TOO_LARGE_CODE,
                        "case {case:?}: expected the error code AWS answers, got {}",
                        answered.error_code()
                    );
                }
                let expected = payload_sentence(row.bytes, named_type, cap);
                assert_eq!(
                    message(&answered),
                    expected,
                    "case {case:?}: expected {expected:?}, got {:?}",
                    message(&answered)
                );
                // The invocation type the message names is the request's own, so a row that
                // named none is answered the documented default rather than the header's
                // absence.
                assert_eq!(
                    named_type,
                    row.invocation_type.unwrap_or(DEFAULT_TYPE),
                    "case {case:?}: the row must expect the type the request named, got \
                     {named_type:?}"
                );
            }
        }
    }
}

/// RULE 2: a request refused at the payload cap never reaches the function, so it is metered
/// as no invocation at all, while an admitted invocation beside it is metered as exactly one.
#[tokio::test]
async fn a_payload_refused_at_its_cap_is_metered_as_no_invocation() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator(&engine);
    // Two functions, so the series of one that served NOTHING but refused requests is read
    // beside the series of one that also served an admitted invocation.
    create_active_function(&router, &engine, "refused-only", &package_bytes(64)).await;
    create_active_function(&router, &engine, "one-admitted", &package_bytes(64)).await;

    // The refusals: one per cap, through both entry points, at each function.
    let refusals: &[(&str, Surface, Option<&str>, usize)] = &[
        (
            "a synchronous payload over its cap",
            Surface::Invoke,
            Some("RequestResponse"),
            SYNCHRONOUS_CAP + 1,
        ),
        (
            "an asynchronous payload over its cap",
            Surface::Invoke,
            Some("Event"),
            ASYNCHRONOUS_CAP + 1,
        ),
        (
            "a response-streaming payload over its cap",
            Surface::ResponseStream,
            None,
            SYNCHRONOUS_CAP + 1,
        ),
    ];
    for function in ["refused-only", "one-admitted"] {
        for (case, surface, invocation_type, bytes) in refusals {
            let answered = invoke(
                &router,
                *surface,
                function,
                *invocation_type,
                payload_of(*bytes),
            )
            .await;
            assert_eq!(
                answered.status, TOO_LARGE_STATUS,
                "case {case:?} at {function:?}: expected the payload refusal, got {} {}",
                answered.status,
                String::from_utf8_lossy(&answered.body)
            );
        }
    }

    // The admitted leg: one invocation of `one-admitted` whose payload is well within every
    // cap. What the run then comes to is no part of this rule — the invocation was admitted.
    let admitted = invoke(
        &router,
        Surface::Invoke,
        "one-admitted",
        Some("RequestResponse"),
        b"{}".to_vec(),
    )
    .await;
    assert_ne!(
        admitted.status, TOO_LARGE_STATUS,
        "the admitted invocation must not be refused for its size, got {} {}",
        admitted.status,
        String::from_utf8_lossy(&admitted.body)
    );

    // The datapoint the admitted invocation owes is published by the invocation itself, so the
    // read looks again until it is there rather than waiting out a span.
    let case = "one admitted invocation beside three refusals";
    let began = Instant::now();
    loop {
        let summed = invocation_sum(&router, case, &function_dimensions("one-admitted")).await;
        if summed >= 1.0 {
            break;
        }
        assert!(
            began.elapsed() < DEADLINE,
            "case {case:?}: expected the admitted invocation's datapoint within {DEADLINE:?}, \
             last saw a sum of {summed}"
        );
        tokio::time::sleep(LOOK).await;
    }

    for dimensions in [
        function_dimensions("one-admitted"),
        resource_dimensions("one-admitted"),
    ] {
        let summed = invocation_sum(&router, case, &dimensions).await;
        assert_eq!(
            summed, 1.0,
            "case {case:?}: {dimensions} must report exactly the admitted invocation, got \
             {summed}"
        );
    }

    // The function nothing was admitted to has no invocation to report at all: not a
    // datapoint of zero, no datapoint.
    let case = "three refusals and nothing admitted";
    for dimensions in [
        function_dimensions("refused-only"),
        resource_dimensions("refused-only"),
    ] {
        let points = invocation_datapoints(&router, case, &dimensions).await;
        assert!(
            points.is_empty(),
            "case {case:?}: {dimensions} must report no invocation, got {points:?}"
        );
    }
}
