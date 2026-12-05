// SPDX-License-Identifier: CC0-1.0

//! How a REFUSED call of this service is classified in CloudTrail event history, as against
//! how the caller was answered on the wire.
//!
//! RULE: a record's `errorCode` / `errorMessage` are the classification the SERVING control
//! plane hands CloudTrail, which is not always the exception the caller read: this API hands
//! CloudTrail ONE opaque code with one fixed sentence for every refusal it answers, whatever
//! operation answered it and whatever exception the model declares for that operation, while
//! the caller keeps reading the modelled exception and its own sentence on the wire. A call
//! that was SERVED carries neither key, and a refused call's record carries no
//! `responseElements` at all.
//!
//! The rows span what the rule generalises over: the OPERATION (a create, two reads, a rule
//! write), the modelled exception CLASS the caller was answered with (a name already taken, a
//! resource that is not there, an event pattern the service does not accept), the kind of
//! resource addressed (an event bus, a rule, an archive), both `readOnly` values, and — on the
//! other side of the rule — a call this service SERVED.
//!
//! Every call goes over the wire as a client's would (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) and the records are read back out of the SHARED log
//! in the engine: the one store CloudTrail's `LookupEvents` reports.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use service_common::management_events::{ManagementEvent, ManagementEventLog};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for.
const REGION: &str = "us-east-2";

/// The bus the create rows act on: created once, then created again under the same name.
const BUS: &str = "classified-refusal-bus";

/// The `errorCode` this control plane's records carry for a call it refused, and the sentence
/// that goes with it — spelled here independently of the crate under test.
const OPAQUE_ERROR_CODE: &str = "UnknownError";
const OPAQUE_ERROR_MESSAGE: &str = "An unknown error occurred";

/// The emulator: one router carrying only this service over one shared engine, so the log read
/// back below is the one the service wrote to.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// One call of this service on its own wire, answering the status and the parsed body.
async fn call(aws: &Emulator, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            // Nothing is verified: the router runs with request authentication off. What the
            // scope carries is the Region and the key id a handler reads.
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/events/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = aws.router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type` on awsJson), without its namespace.
fn wire_error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` a failure body carries.
fn wire_message(body: &Value) -> &str {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Every record the shared log holds, oldest first, as the documents CloudTrail reports.
fn recorded(aws: &Emulator) -> Vec<Value> {
    let log = aws.engine.state::<ManagementEventLog>();
    let guard = log.lock();
    guard
        .iter()
        .map(ManagementEvent::to_cloudtrail_event_json)
        .collect()
}

/// One audited call: what it is, what the caller must read on the wire, and whether the record
/// of it carries the refusal classification.
struct Audited {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The status the caller must see.
    status: u16,
    /// The event's `readOnly`: the operation's own property, whatever the call answered.
    read_only: bool,
    /// The modelled exception the CALLER is answered with, and `None` for a served call.
    wire_code: Option<&'static str>,
}

/// The rows, in the order the calls are made.
///
/// The first create takes the name, so the second is refused for it; every other refusal
/// addresses a resource nothing created, or carries an event pattern this service does not
/// accept.
fn rows() -> Vec<Audited> {
    vec![
        Audited {
            case: "a create this service serves",
            operation: "CreateEventBus",
            body: json!({"Name": BUS}),
            status: 200,
            read_only: false,
            wire_code: None,
        },
        Audited {
            case: "a create of a name already taken",
            operation: "CreateEventBus",
            body: json!({"Name": BUS}),
            status: 400,
            read_only: false,
            wire_code: Some("ResourceAlreadyExistsException"),
        },
        Audited {
            case: "a read of the bus the create made",
            operation: "DescribeEventBus",
            body: json!({"Name": BUS}),
            status: 200,
            read_only: true,
            wire_code: None,
        },
        Audited {
            case: "a read of a bus the account does not hold",
            operation: "DescribeEventBus",
            body: json!({"Name": "classified-refusal-absent-bus"}),
            status: 400,
            read_only: true,
            wire_code: Some("ResourceNotFoundException"),
        },
        Audited {
            case: "a read of a rule nothing created",
            operation: "DescribeRule",
            body: json!({"Name": "classified-refusal-absent-rule"}),
            status: 400,
            read_only: true,
            wire_code: Some("ResourceNotFoundException"),
        },
        Audited {
            case: "a delete of an archive nothing created",
            operation: "DeleteArchive",
            body: json!({"ArchiveName": "classified-refusal-absent-archive"}),
            status: 400,
            read_only: false,
            wire_code: Some("ResourceNotFoundException"),
        },
        Audited {
            case: "a rule write carrying an event pattern this service does not accept",
            operation: "PutRule",
            body: json!({
                "Name": "classified-refusal-rule",
                "EventPattern": "{ this is not an event pattern",
            }),
            status: 400,
            read_only: false,
            wire_code: Some("InvalidEventPatternException"),
        },
    ]
}

/// The ONE record of `records` for `row`, found by the name of the operation and the outcome
/// its record reports — two rows can name one operation, so neither alone finds it.
fn record_of<'a>(records: &'a [Value], row: &Audited) -> &'a Value {
    let wanted = row.wire_code.map(|_| OPAQUE_ERROR_CODE);
    records
        .iter()
        .filter(|document| document.get("eventName") == Some(&json!(row.operation)))
        .find(|document| document.get("errorCode").and_then(Value::as_str) == wanted)
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a record of {} with errorCode {wanted:?}, got {records:?}",
                row.case, row.operation
            )
        })
}

#[tokio::test]
async fn a_refused_call_is_audited_under_this_control_planes_own_classification() {
    let aws = emulator();

    // The API side first, because a record can only be about a call that was answered — and
    // what the CALLER reads must not change with how the record classifies it.
    for row in rows() {
        let (status, answered) = call(&aws, row.operation, &row.body).await;
        assert_eq!(
            status, row.status,
            "case {:?}: {} must answer {}, got {status} with {answered}",
            row.case, row.operation, row.status
        );
        match row.wire_code {
            Some(expected) => {
                let code = wire_error_code(&answered);
                assert_eq!(
                    code, expected,
                    "case {:?}: expected the caller to read the modelled {expected}, got \
                     {code:?} in {answered}",
                    row.case
                );
                assert!(
                    !wire_message(&answered).is_empty(),
                    "case {:?}: expected the caller to read the refusal's own sentence, got \
                     {answered}",
                    row.case
                );
            }
            None => assert!(
                answered.get("__type").is_none(),
                "case {:?}: expected a served call to answer no error, got {answered}",
                row.case
            ),
        }
    }

    let records = recorded(&aws);
    for row in rows() {
        let document = record_of(&records, &row);
        assert_eq!(
            (document.get("readOnly"), document.get("awsRegion")),
            (Some(&json!(row.read_only)), Some(&json!(REGION))),
            "case {:?}: expected the served call's own record, got {document}",
            row.case
        );
        match row.wire_code {
            Some(modelled) => {
                assert_eq!(
                    (
                        document.get("errorCode"),
                        document.get("errorMessage"),
                        document.get("responseElements"),
                    ),
                    (
                        Some(&json!(OPAQUE_ERROR_CODE)),
                        Some(&json!(OPAQUE_ERROR_MESSAGE)),
                        Some(&Value::Null),
                    ),
                    "case {:?}: expected the refusal to be audited as {OPAQUE_ERROR_CODE} with \
                     {OPAQUE_ERROR_MESSAGE:?} and no response elements, got {document}",
                    row.case
                );
                // The modelled exception the caller read stays on the wire: nothing of it, and
                // nothing of what the request asked for, reaches the record's classification.
                let recorded_message = document
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                assert!(
                    !recorded_message.contains(modelled) && !recorded_message.contains(BUS),
                    "case {:?}: expected the recorded sentence to carry neither {modelled} nor \
                     anything the request named, got {recorded_message:?}",
                    row.case
                );
            }
            None => assert_eq!(
                (document.get("errorCode"), document.get("errorMessage")),
                (None, None),
                "case {:?}: expected a served call to record no error, got {document}",
                row.case
            ),
        }
    }
}
