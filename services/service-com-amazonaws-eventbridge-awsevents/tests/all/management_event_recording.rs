// SPDX-License-Identifier: CC0-1.0

//! What this service RECORDS of the calls it serves: the management events CloudTrail's
//! `LookupEvents` reports for EventBridge.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! its own event source, whatever that call answered — a call it served and a call its
//! handler REFUSED are both events of the account — each carrying the operation's own
//! `readOnly`, the Region the call was signed for, the account it was served for, the
//! `requestParameters` it was dispatched with, the `responseElements` a mutating call
//! answered, and — on a refusal — the classification this control plane hands CloudTrail for
//! it (with no `responseElements` at all). A call on the CONTENTS of a resource is no
//! control-plane call, so event history holds none.
//!
//! WHICH code and sentence a refusal is classified under is this API's own fact, pinned by
//! `tests/all/refused_call_audit_classification.rs`; what the rows here state is that a
//! refused call is recorded and carries a classification at all, and a served one carries
//! none.
//!
//! The rows span what the rule generalises over: which operation was called (a create, a
//! read of what it created, a tag write, a tag read, a delete), both outcomes a served call
//! can have (answered, refused by the handler), the two `readOnly` values, and — on the other
//! side of the rule — the publication that is recorded nowhere in event history.
//!
//! Every call goes over the wire as a client's would (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) and the records are read back out of the SHARED log
//! in the engine: the one store CloudTrail's `LookupEvents` reports.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use service_common::management_events::{ManagementEvent, ManagementEventLog};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, and so the Region of every record.
const REGION: &str = "eu-west-2";

/// The `eventSource` CloudTrail stamps on a management event of this service, spelled here
/// independently of the crate under test.
///
/// SOURCE: the model's own answer — `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: events.amazonaws.com`.
const EVENT_SOURCE: &str = "events.amazonaws.com";

/// The event bus the audited calls create, read, tag and delete.
const BUS: &str = "audited-event-bus";

/// The tag pair the create and the tag write carry, so a record can be read for it.
const TAG_KEY: &str = "sim2real";
const TAG_VALUE: &str = "dup";

/// The `errorCode` a record of a call this control plane REFUSED carries: its own
/// classification of every failure, which is not the modelled exception the caller read.
///
/// Spelled here independently of the crate under test; the rule it belongs to is pinned by
/// `tests/all/refused_call_audit_classification.rs`.
const AUDITED_REFUSAL_CODE: &str = "UnknownError";

/// The emulator: one router carrying only this service over one shared engine, so the log
/// read back below is the one the service wrote to.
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
            // Nothing is verified: the router runs with request authentication off. What
            // the scope carries is the Region and the key id a handler reads.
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
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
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

/// The ONE record of `records` that names `event_name`.
fn only_record<'a>(case: &str, records: &'a [Value], event_name: &str) -> &'a Value {
    let found: Vec<&Value> = records
        .iter()
        .filter(|document| document.get("eventName") == Some(&json!(event_name)))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one record of {event_name}, got {found:?}"
    );
    found[0]
}

/// One audited call: what it is, what the caller must see, and what its record must carry.
struct Audited {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The status the caller must see.
    status: u16,
    /// The event's `readOnly`: the operation's own property, whatever the call answered.
    read_only: bool,
    /// The `errorCode` the record must carry, and `None` for a call that was served.
    ///
    /// A refused call's is the ONE code this control plane hands CloudTrail for every
    /// refusal it answers, not the modelled exception its caller read
    /// (`tests/all/refused_call_audit_classification.rs`).
    error_code: Option<&'static str>,
    /// `(JSON pointer, value)` pairs the record's `requestParameters` must hold.
    parameters: Vec<(&'static str, Value)>,
    /// Whether the record carries a `responseElements` document: what a mutating call that
    /// SUCCEEDED answered. A read, a refusal and a call whose modelled output declares no
    /// member record none.
    answers_elements: bool,
}

/// The rows, in the order the calls are made: a create, the create of a name already taken,
/// a read of the bus, a tag write, a tag read and the delete.
fn rows(bus_arn: &str) -> Vec<Audited> {
    vec![
        Audited {
            case: "the create",
            operation: "CreateEventBus",
            body: json!({"Name": BUS, "Tags": [{"Key": TAG_KEY, "Value": TAG_VALUE}]}),
            status: 200,
            read_only: false,
            error_code: None,
            parameters: vec![
                ("/name", json!(BUS)),
                ("/tags/0/key", json!(TAG_KEY)),
                ("/tags/0/value", json!(TAG_VALUE)),
            ],
            answers_elements: true,
        },
        Audited {
            case: "the create of a name already taken",
            operation: "CreateEventBus",
            body: json!({"Name": BUS}),
            status: 400,
            read_only: false,
            error_code: Some(AUDITED_REFUSAL_CODE),
            parameters: vec![("/name", json!(BUS))],
            answers_elements: false,
        },
        Audited {
            case: "the read of what the create made",
            operation: "DescribeEventBus",
            body: json!({"Name": BUS}),
            status: 200,
            read_only: true,
            error_code: None,
            parameters: vec![("/name", json!(BUS))],
            answers_elements: false,
        },
        Audited {
            case: "the tag write",
            operation: "TagResource",
            body: json!({
                "ResourceARN": bus_arn,
                "Tags": [{"Key": "owner", "Value": "audit"}],
            }),
            status: 200,
            read_only: false,
            error_code: None,
            parameters: vec![
                ("/resourceARN", json!(bus_arn)),
                ("/tags/0/key", json!("owner")),
                ("/tags/0/value", json!("audit")),
            ],
            // `TagResource`'s modelled output declares no member: the write answered nothing.
            answers_elements: false,
        },
        Audited {
            case: "the tag read",
            operation: "ListTagsForResource",
            body: json!({"ResourceARN": bus_arn}),
            status: 200,
            read_only: true,
            error_code: None,
            parameters: vec![("/resourceARN", json!(bus_arn))],
            answers_elements: false,
        },
        Audited {
            case: "the delete",
            operation: "DeleteEventBus",
            body: json!({"Name": BUS}),
            status: 200,
            read_only: false,
            error_code: None,
            parameters: vec![("/name", json!(BUS))],
            // `DeleteEventBus`'s modelled output declares no member: the delete answered
            // nothing.
            answers_elements: false,
        },
    ]
}

/// The ARN this service mints for a custom bus, spelled here independently of the crate
/// under test: `arn:aws:events:<region>:<account>:event-bus/<name>`.
fn bus_arn() -> String {
    format!(
        "arn:aws:events:{REGION}:{}:event-bus/{BUS}",
        engine::emulator_account_id()
    )
}

#[tokio::test]
async fn every_control_plane_call_is_recorded_as_a_management_event_of_this_service() {
    let aws = emulator();
    let arn = bus_arn();

    // The API side first, because a record can only carry what the caller was told.
    for row in rows(&arn) {
        let (status, answered) = call(&aws, row.operation, &row.body).await;
        assert_eq!(
            status, row.status,
            "case {:?}: {} must answer {}, got {status} with {answered}",
            row.case, row.operation, row.status
        );
    }

    let records = recorded(&aws);
    let reported: Vec<&str> = records
        .iter()
        .filter_map(|document| document["eventName"].as_str())
        .collect();
    assert_eq!(
        reported,
        vec![
            "CreateEventBus",
            "CreateEventBus",
            "DescribeEventBus",
            "TagResource",
            "ListTagsForResource",
            "DeleteEventBus",
        ],
        "expected one record per served call, in call order, got {reported:?}"
    );

    let account = engine::emulator_account_id().to_string();
    for row in rows(&arn) {
        // The two creates differ only in their outcome, so each is found by the outcome its
        // record reports rather than by its name alone.
        let document = records
            .iter()
            .filter(|document| document.get("eventName") == Some(&json!(row.operation)))
            .find(|document| {
                document.get("errorCode").and_then(Value::as_str) == row.error_code
            })
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected a record of {} with errorCode {:?}, got {records:?}",
                    row.case, row.operation, row.error_code
                )
            });
        assert_eq!(
            (
                document.get("eventSource"),
                document.get("eventType"),
                document.get("eventCategory"),
                document.get("managementEvent"),
                document.get("readOnly"),
                document.get("awsRegion"),
                document.get("recipientAccountId"),
            ),
            (
                Some(&json!(EVENT_SOURCE)),
                Some(&json!("AwsApiCall")),
                Some(&json!("Management")),
                Some(&json!(true)),
                Some(&json!(row.read_only)),
                Some(&json!(REGION)),
                Some(&json!(account)),
            ),
            "case {:?}: expected the served call's own record, got {document}",
            row.case
        );
        for (pointer, expected) in &row.parameters {
            assert_eq!(
                document.pointer(&format!("/requestParameters{pointer}")),
                Some(expected),
                "case {:?}: expected requestParameters{pointer} to be {expected}, got \
                 {document}",
                row.case
            );
        }
        // A refusal records the code AND the sentence this control plane classified it under,
        // and a served call records neither.
        match row.error_code {
            Some(code) => {
                assert_eq!(
                    document.get("errorCode"),
                    Some(&json!(code)),
                    "case {:?}: expected the refusal's audited code, got {document}",
                    row.case
                );
                assert!(
                    document
                        .get("errorMessage")
                        .and_then(Value::as_str)
                        .is_some_and(|message| !message.is_empty()),
                    "case {:?}: expected the refusal's own message, got {document}",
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
        // What the call ANSWERED: the output of a mutating call that succeeded, and
        // nothing — a null document, as CloudTrail reports — for a read or a refusal.
        if row.answers_elements {
            assert!(
                document
                    .get("responseElements")
                    .is_some_and(|elements| elements.is_object()),
                "case {:?}: expected the record to carry what the write answered, got \
                 {document}",
                row.case
            );
        } else {
            assert_eq!(
                document.get("responseElements"),
                Some(&Value::Null),
                "case {:?}: expected no response elements, got {document}",
                row.case
            );
        }
    }

    // The create's record carries what the call ANSWERED — the ARN of the bus it made —
    // and the tag write's names the resource it wrote to: the two things a client
    // reconciling "who created this" and "who tagged it" reads out of event history.
    let created = records
        .iter()
        .find(|document| {
            document.get("eventName") == Some(&json!("CreateEventBus"))
                && document.get("errorCode").is_none()
        })
        .unwrap_or_else(|| panic!("expected the served create's record, got {records:?}"));
    assert_eq!(
        created.pointer("/responseElements/eventBusArn"),
        Some(&json!(arn)),
        "expected the create's record to carry the ARN it answered, got {created}"
    );
    let tagged = only_record("the tag write", &records, "TagResource");
    assert_eq!(
        tagged.pointer("/requestParameters/resourceARN"),
        Some(&json!(arn)),
        "expected the tag write's record to name the bus ARN, got {tagged}"
    );
}

#[tokio::test]
async fn a_publication_is_not_event_history() {
    let aws = emulator();
    let (status, answered) = call(
        &aws,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": "sim2real.audit",
                "DetailType": "audited",
                "Detail": "{}",
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "PutEvents must be served, got {status} with {answered}"
    );

    // A call on the CONTENTS of a bus is a CloudTrail DATA event, which is never event
    // history: the log a lookup reports holds no record of it.
    let records = recorded(&aws);
    assert!(
        records.is_empty(),
        "expected event history to hold no record of a publication, got {records:?}"
    );
}

#[tokio::test]
async fn a_call_this_emulator_cannot_serve_is_not_event_history() {
    let aws = emulator();
    // A request that names no modelled operation at all reaches no operation of this
    // service, so there is no served call to record.
    let (status, _) = call(&aws, "NoSuchOperation", &json!({})).await;
    assert_ne!(
        status, 200,
        "a request naming no modelled operation must not be served"
    );
    let records = recorded(&aws);
    assert!(
        records.is_empty(),
        "expected event history to hold no record of a call nothing served, got {records:?}"
    );
}
