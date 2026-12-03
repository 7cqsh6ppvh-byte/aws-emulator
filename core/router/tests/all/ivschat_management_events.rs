// SPDX-License-Identifier: CC0-1.0

//! Served and REFUSED Amazon IVS Chat calls in CloudTrail event history, across two
//! services on one engine.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! that service — whether it served the call or REFUSED it — so `cloudtrail:LookupEvents`
//! reports the call under its own `eventName` with the serving service's `eventSource`, the
//! Region it was served in, `readOnly` saying whether the call only reported state, the
//! members the request carried as `requestParameters`, and the id the CALLER's own response
//! named the request by as `requestID`. A call that CHANGED something records what it
//! answered as `responseElements`; a REFUSED call records the fault shape's name and text as
//! `errorCode` / `errorMessage` and the document the caller was answered in — this service's
//! `Code`, `Message` and `Details` — as its `responseElements`. A member whose target the
//! model declares `@sensitive` never reaches a record: it is there behind the mask Amazon IVS
//! writes such a value as.
//!
//! Only a cross-service suite can pin this: the record is written by the service that SERVES
//! the call (Amazon IVS Chat, `restJson1`) and read back through CloudTrail (`awsJson1_1`) —
//! two services over ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! The rows span what the rule generalises over: both kinds of call (a read and a write),
//! every resource this service holds (a room, a logging configuration, a chat token) and the
//! three calls that act on a live room, both outcomes (served and refused), both places a
//! refusal is decided (ahead of the handler, by a modelled constraint, and by the handler
//! itself), two fault shapes, and a call whose answer carries a secret beside one whose
//! answer carries no content at all.
//!
//! Every call goes over the wire, on a router with request authentication off as every suite
//! in this crate runs it. Assembling the whole router costs stack (see `boot_serve.rs`), so
//! it is built — and the requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The percent-encoder this test crate owns, ONCE: a room ARN carries `:` and `/`, both of
// which a non-greedy `@httpLabel` must arrive escaped, and a suite that writes its own
// escape table drifts from the others.
use crate::cloudfront_key_value_store_handshake::segment;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every call below is signed for, and so the Region the records live in. Not the
/// emulator's default Region, so a record's `awsRegion` can only come from the request.
const REGION: &str = "us-west-2";

/// The access key id every call carries.
const ACCESS_KEY_ID: &str = "AKIDTESTIVSCHAT";

/// The signing name an AWS SDK Amazon IVS Chat client signs for, which is also the service
/// segment of every ARN this service mints.
const IVSCHAT_SIGNING_NAME: &str = "ivschat";

/// The `eventSource` CloudTrail stamps on an Amazon IVS Chat management event: the value the
/// model itself states (`aws.api#service` -> `cloudTrailEventSource`).
const IVSCHAT_EVENT_SOURCE: &str = "ivschat.amazonaws.com";

/// What a record of this service carries in place of a value it withholds — the form Amazon
/// IVS writes a masked member of its CloudTrail records as.
const RECORDED_MASK: &str = "***";

/// The modelled `ValidationExceptionReason` a refusal of one member's value carries.
const FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// The modelled `ResourceType` a room's not-found refusal names.
const ROOM_RESOURCE_TYPE: &str = "ROOM";

/// The length the model constrains the `ID` a call on a live room answers with to
/// (`smithy_query(query="operation", operation="SendEvent")` — `id`, len 12..12, pattern
/// `^[a-zA-Z0-9]+$`).
const OPERATION_ID_LEN: usize = 12;
/// What one call answered: its status, the id its response named the request by, and the
/// document it carried.
struct Answer {
    status: u16,
    request_id: String,
    body: Value,
}

/// Dispatch one request signed for `signing_name`.
fn dispatch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: bytes::Bytes,
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host.clone())
        .header(
            // The signature is never checked: this router runs with authentication off.
            // What the scope carries is the key id and the Region a handler reads.
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={ACCESS_KEY_ID}/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        );
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(body).expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        request_id: parts
            .headers
            .get("x-amzn-requestid")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
        body: if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        },
    }
}

/// One Amazon IVS Chat call: `restJson1`, one URI per operation.
fn ivschat(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        IVSCHAT_SIGNING_NAME,
        "POST",
        &format!("/{operation}"),
        &[("content-type", "application/json")],
        bytes::Bytes::from(body.to_string()),
    )
}

/// One Amazon IVS Chat call that must be served.
fn ivschat_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    let answered = ivschat(router, runtime, operation, body);
    assert!(
        (200..300).contains(&answered.status),
        "{operation} must be served, got {} with {}",
        answered.status,
        answered.body
    );
    answered
}

/// `cloudtrail:LookupEvents` filtered on one attribute, answering each event's
/// `CloudTrailEvent` document.
fn lookup(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    attribute_key: &str,
    attribute_value: &str,
) -> Vec<Value> {
    let answered = dispatch(
        router,
        runtime,
        "cloudtrail",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", "CloudTrail_20131101.LookupEvents"),
        ],
        bytes::Bytes::from(
            json!({
                "LookupAttributes": [{
                    "AttributeKey": attribute_key,
                    "AttributeValue": attribute_value,
                }],
            })
            .to_string(),
        ),
    );
    assert_eq!(
        answered.status, 200,
        "LookupEvents({attribute_key}={attribute_value}) must succeed, got {} with {}",
        answered.status, answered.body
    );
    answered.body["Events"]
        .as_array()
        .unwrap_or_else(|| panic!("LookupEvents reports an Events list, got {}", answered.body))
        .iter()
        .map(|event| {
            let document = event["CloudTrailEvent"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries its CloudTrailEvent: {event}"));
            serde_json::from_str(document)
                .unwrap_or_else(|error| panic!("CloudTrailEvent is JSON ({error}): {document}"))
        })
        .collect()
}

/// The one record of `event_name` that names the request answered under `request_id` — how a
/// client holding its own response finds the record of that very call.
fn record_of(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    event_name: &str,
    request_id: &str,
) -> Value {
    assert!(
        !request_id.is_empty(),
        "case {case:?}: the caller's response must name the request it answers"
    );
    let events = lookup(router, runtime, "EventName", event_name);
    let found: Vec<&Value> = events
        .iter()
        .filter(|event| event.get("requestID") == Some(&json!(request_id)))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one {event_name} record naming the request \
         {request_id:?}, got {events:?}"
    );
    found[0].clone()
}

/// The facts every record carries, whatever the call: the serving service, the Region the
/// call was signed for, the operation and the kind of call it was.
fn assert_identity(case: &str, record: &Value, event_name: &str, read_only: bool) {
    assert_eq!(
        record.get("eventSource"),
        Some(&json!(IVSCHAT_EVENT_SOURCE)),
        "case {case:?}: the record names the serving service, got {record}"
    );
    assert_eq!(
        record.get("eventName"),
        Some(&json!(event_name)),
        "case {case:?}: the record names the operation, got {record}"
    );
    assert_eq!(
        record.get("awsRegion"),
        Some(&json!(REGION)),
        "case {case:?}: the record names the Region the call was served in, got {record}"
    );
    assert_eq!(
        record.get("readOnly"),
        Some(&json!(read_only)),
        "case {case:?}: expected readOnly {read_only}, got {record}"
    );
    assert_eq!(
        record.get("eventCategory"),
        Some(&json!("Management")),
        "case {case:?}: a control-plane call is a management event, got {record}"
    );
}

/// One served call: the request it made and what its record must report.
struct Served {
    case: &'static str,
    operation: &'static str,
    /// The method the call is made with — the one the model binds the operation to.
    method: &'static str,
    /// The URI the call addresses, path and query both: one operation per path for the
    /// operations addressed by name, and the resource in the path for the tagging calls.
    path: String,
    /// The body the call sent, or `None` for a call that carries none.
    body: Option<Value>,
    /// Whether the operation only REPORTS state, which is the model's `@readonly` trait.
    read_only: bool,
    /// The document the record must carry as `requestParameters`: what the call sent, with
    /// every withheld member behind the mask.
    parameters: Value,
    /// The members the record must carry under `responseElements`: `None` for a call that
    /// answers nothing a record reports, and `Some(members)` for one that does — each named
    /// member with the value it must carry, so a row can require the answer without naming
    /// the per-call values in it.
    response_elements: Option<Value>,
}

impl Served {
    /// One call addressed by the operation's own name, which is how this service binds every
    /// operation but the three tagging ones.
    fn named(
        case: &'static str,
        operation: &'static str,
        body: Value,
        read_only: bool,
        parameters: Value,
        response_elements: Option<Value>,
    ) -> Self {
        Self {
            case,
            operation,
            method: "POST",
            path: format!("/{operation}"),
            body: Some(body),
            read_only,
            parameters,
            response_elements,
        }
    }
}

#[test]
fn served_ivschat_calls_are_in_cloudtrail_event_history() {
    std::thread::Builder::new()
        .name("ivschat-management-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // The room every call below addresses, and the log group a logging
            // configuration logs to — created through the service that OWNS each, so no
            // identifier here is one this suite made up.
            let created = ivschat_ok(
                &router,
                &runtime,
                "CreateRoom",
                &json!({"name": "audit-room", "tags": {"stage": "audit"}}),
            );
            let room = created.body["arn"]
                .as_str()
                .unwrap_or_else(|| panic!("CreateRoom answers the room's ARN: {}", created.body))
                .to_string();
            let log_group = "/aws/ivschat/audit-room-logs";
            let seeded = dispatch(
                &router,
                &runtime,
                "logs",
                "POST",
                "/",
                &[
                    ("content-type", "application/x-amz-json-1.1"),
                    ("x-amz-target", "Logs_20140328.CreateLogGroup"),
                ],
                bytes::Bytes::from(json!({"logGroupName": log_group}).to_string()),
            );
            assert_eq!(
                seeded.status, 200,
                "the destination log group must be created by CloudWatch Logs, got {} with {}",
                seeded.status, seeded.body
            );

            // The record of the create above is already in event history, which is the
            // first row of the table below.
            let tagged = format!("/tags/{}", segment(&room));
            let rows: Vec<Served> = vec![
                Served::named(
                    "a create that carries a name and tags",
                    "CreateRoom",
                    json!({"name": "audit-room", "tags": {"stage": "audit"}}),
                    false,
                    json!({"name": "audit-room", "tags": {"stage": "audit"}}),
                    Some(json!({"name": "audit-room"})),
                ),
                Served::named(
                    "a create that carries no member at all",
                    "CreateRoom",
                    json!({}),
                    false,
                    json!({}),
                    // The room it mints is still what it answered, so the record carries
                    // the answer; its values are per-call and are not asserted here.
                    Some(json!({})),
                ),
                Served::named(
                    "an update of one numeric member",
                    "UpdateRoom",
                    json!({"identifier": room, "maximumMessageRatePerSecond": 7}),
                    false,
                    json!({"identifier": room, "maximumMessageRatePerSecond": 7}),
                    Some(json!({"maximumMessageRatePerSecond": 7})),
                ),
                Served::named(
                    "a read of one room, which the model marks @readonly",
                    "GetRoom",
                    json!({"identifier": room}),
                    true,
                    json!({"identifier": room}),
                    None,
                ),
                Served::named(
                    "a listing with a page size, which the model marks @readonly",
                    "ListRooms",
                    json!({"maxResults": 10}),
                    true,
                    json!({"maxResults": 10}),
                    None,
                ),
                Served {
                    case: "a tag write, whose answer carries no content",
                    operation: "TagResource",
                    method: "POST",
                    path: tagged.clone(),
                    body: Some(json!({"tags": {"team": "audit", "stage": "audit"}})),
                    read_only: false,
                    parameters: json!({
                        "resourceArn": room,
                        "tags": {"team": "audit", "stage": "audit"},
                    }),
                    response_elements: None,
                },
                Served {
                    // The one member of this model bound to the query string: the query
                    // carried `tagKeys` ONCE, so the record holds that one value and not a
                    // one-element list.
                    case: "a tag removal naming one key in the query string",
                    operation: "UntagResource",
                    method: "DELETE",
                    path: format!("{tagged}?tagKeys=stage"),
                    body: None,
                    read_only: false,
                    parameters: json!({"resourceArn": room, "tagKeys": "stage"}),
                    response_elements: None,
                },
                Served {
                    // The same member carrying TWO values: what the query carried is both of
                    // them, which the record holds as the list it was.
                    case: "a tag removal naming two keys in the query string",
                    operation: "UntagResource",
                    method: "DELETE",
                    path: format!("{tagged}?tagKeys=team&tagKeys=absent"),
                    body: None,
                    read_only: false,
                    parameters: json!({
                        "resourceArn": room,
                        "tagKeys": ["team", "absent"],
                    }),
                    response_elements: None,
                },
                Served {
                    case: "a read of one resource's tags, which the model marks @readonly",
                    operation: "ListTagsForResource",
                    method: "GET",
                    path: tagged.clone(),
                    body: None,
                    read_only: true,
                    parameters: json!({"resourceArn": room}),
                    response_elements: None,
                },
                Served::named(
                    "an event sent to a live room",
                    "SendEvent",
                    json!({
                        "roomIdentifier": room,
                        "eventName": "app.moderation",
                        "attributes": {"k": "v"},
                    }),
                    false,
                    json!({
                        "roomIdentifier": room,
                        "eventName": "app.moderation",
                        "attributes": {"k": "v"},
                    }),
                    // The identifier it generates is what it answered; the value is
                    // per-call.
                    Some(json!({})),
                ),
                Served::named(
                    "a disconnect of one user, whose answer carries no content",
                    "DisconnectUser",
                    json!({
                        "roomIdentifier": room,
                        "userId": "audit-member",
                        "reason": "moderated",
                    }),
                    false,
                    // `userId` targets the `@sensitive` `UserID`, so the record carries the
                    // mask and not the participant's identity.
                    json!({
                        "roomIdentifier": room,
                        "userId": RECORDED_MASK,
                        "reason": "moderated",
                    }),
                    None,
                ),
                Served::named(
                    "a logging configuration naming its destination",
                    "CreateLoggingConfiguration",
                    json!({
                        "name": "audit-logs",
                        "destinationConfiguration": {
                            "cloudWatchLogs": {"logGroupName": log_group},
                        },
                    }),
                    false,
                    json!({
                        "name": "audit-logs",
                        "destinationConfiguration": {
                            "cloudWatchLogs": {"logGroupName": log_group},
                        },
                    }),
                    Some(json!({
                        "name": "audit-logs",
                        "destinationConfiguration": {
                            "cloudWatchLogs": {"logGroupName": log_group},
                        },
                    })),
                ),
                Served::named(
                    "a listing of logging configurations, which the model marks @readonly",
                    "ListLoggingConfigurations",
                    json!({}),
                    true,
                    json!({}),
                    None,
                ),
            ];

            for row in &rows {
                let case = row.case;
                let answered = dispatch(
                    &router,
                    &runtime,
                    IVSCHAT_SIGNING_NAME,
                    row.method,
                    &row.path,
                    &[("content-type", "application/json")],
                    row.body
                        .as_ref()
                        .map(|body| bytes::Bytes::from(body.to_string()))
                        .unwrap_or_default(),
                );
                assert!(
                    (200..300).contains(&answered.status),
                    "case {case:?}: {} must be served, got {} with {}",
                    row.operation,
                    answered.status,
                    answered.body
                );
                let record = record_of(
                    &router,
                    &runtime,
                    case,
                    row.operation,
                    &answered.request_id,
                );
                assert_identity(case, &record, row.operation, row.read_only);
                assert_eq!(
                    record.get("errorCode"),
                    None,
                    "case {case:?}: a served call carries no error code at all, got {record}"
                );
                assert_eq!(
                    record.get("requestParameters"),
                    Some(&row.parameters),
                    "case {case:?}: the record reports the members the call carried, got \
                     {record}"
                );
                match &row.response_elements {
                    None => assert_eq!(
                        record.get("responseElements"),
                        Some(&Value::Null),
                        "case {case:?}: this call answers nothing a record reports, got \
                         {record}"
                    ),
                    Some(expected) => {
                        let answered_members = record
                            .get("responseElements")
                            .unwrap_or(&Value::Null)
                            .clone();
                        assert!(
                            answered_members.is_object(),
                            "case {case:?}: a call that CHANGED something records what it \
                             answered, got {record}"
                        );
                        for (member, value) in expected
                            .as_object()
                            .expect("a row's expected responseElements is a document")
                        {
                            assert_eq!(
                                answered_members.get(member),
                                Some(value),
                                "case {case:?}: the record reports what the call answered, \
                                 got {answered_members}"
                            );
                        }
                    }
                }
            }

            // The one read of this service the model does NOT mark `@readonly`: a record of
            // it reports a call that changed something, which is what the model says and
            // not what the name reads like.
            let configuration = ivschat_ok(
                &router,
                &runtime,
                "CreateLoggingConfiguration",
                &json!({
                    "name": "audit-logs-read-back",
                    "destinationConfiguration": {
                        "cloudWatchLogs": {"logGroupName": log_group},
                    },
                }),
            );
            let configuration_arn = configuration.body["arn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "CreateLoggingConfiguration answers its ARN: {}",
                        configuration.body
                    )
                })
                .to_string();
            let read_back = ivschat_ok(
                &router,
                &runtime,
                "GetLoggingConfiguration",
                &json!({"identifier": configuration_arn}),
            );
            let record = record_of(
                &router,
                &runtime,
                "a read the model does not mark @readonly",
                "GetLoggingConfiguration",
                &read_back.request_id,
            );
            assert_identity(
                "a read the model does not mark @readonly",
                &record,
                "GetLoggingConfiguration",
                false,
            );
            assert_eq!(
                record.get("requestParameters"),
                Some(&json!({"identifier": configuration_arn})),
                "the record reports the members the read carried, got {record}"
            );

            // The SECRET a call answers never reaches event history: the issued token is
            // there behind the mask, and the plaintext appears nowhere in the record.
            let issued = ivschat_ok(
                &router,
                &runtime,
                "CreateChatToken",
                &json!({
                    "roomIdentifier": room,
                    "userId": "audit-member",
                    "sessionDurationInMinutes": 180,
                }),
            );
            let token = issued.body["token"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("CreateChatToken answers a token: {}", issued.body)
                })
                .to_string();
            let record = record_of(
                &router,
                &runtime,
                "the issued chat token",
                "CreateChatToken",
                &issued.request_id,
            );
            assert_identity("the issued chat token", &record, "CreateChatToken", false);
            assert_eq!(
                record["responseElements"].get("token"),
                Some(&json!(RECORDED_MASK)),
                "the issued token is recorded behind the mask, got {record}"
            );
            assert!(
                !record.to_string().contains(&token),
                "no part of the record may carry the issued token, got {record}"
            );
            assert_eq!(
                record["requestParameters"].get("userId"),
                Some(&json!(RECORDED_MASK)),
                "the participant's identity is withheld too, got {record}"
            );
            assert_eq!(
                record["requestParameters"].get("sessionDurationInMinutes"),
                Some(&json!(180)),
                "every member that is not withheld is reported as sent, got {record}"
            );
            assert!(
                record["responseElements"].get("sessionExpirationTime").is_some(),
                "the answer's other members are recorded as answered, got {record}"
            );
        })
        .expect("spawn the Amazon IVS Chat management-event thread")
        .join()
        .expect("served Amazon IVS Chat calls must be in CloudTrail event history");
}

/// One refused call: the request it made, the code and the detail its record must report.
struct Refused {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The status the caller is answered.
    status: u16,
    /// The fault shape's name, which is both the caller's `Code` and the record's
    /// `errorCode`.
    code: &'static str,
    /// Whether the operation only REPORTS state: a refused read is recorded as a read.
    read_only: bool,
    /// The members the record's `responseElements.Details` must carry.
    details: Value,
    /// The document the record must carry as `requestParameters`.
    parameters: Value,
}

#[test]
fn refused_ivschat_calls_record_the_document_the_caller_was_answered() {
    std::thread::Builder::new()
        .name("ivschat-refused-management-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // A room that WAS created and then deleted, so a call naming it is refused for
            // the state of the account rather than for its own values.
            let created = ivschat_ok(&router, &runtime, "CreateRoom", &json!({}));
            let gone = created.body["arn"]
                .as_str()
                .expect("CreateRoom answers the room's ARN")
                .to_string();
            ivschat_ok(&router, &runtime, "DeleteRoom", &json!({"identifier": gone}));
            // A live room, for the refusals that are about a member's value.
            let live = ivschat_ok(&router, &runtime, "CreateRoom", &json!({}))
                .body["arn"]
                .as_str()
                .expect("CreateRoom answers the room's ARN")
                .to_string();

            let rows: Vec<Refused> = vec![
                Refused {
                    case: "a write naming a room the account no longer holds",
                    operation: "UpdateRoom",
                    body: json!({"identifier": gone, "maximumMessageRatePerSecond": 7}),
                    status: 404,
                    code: "ResourceNotFoundException",
                    read_only: false,
                    details: json!({"resourceId": gone, "resourceType": ROOM_RESOURCE_TYPE}),
                    parameters: json!({
                        "identifier": gone,
                        "maximumMessageRatePerSecond": 7,
                    }),
                },
                Refused {
                    case: "a READ naming a room the account no longer holds",
                    operation: "GetRoom",
                    body: json!({"identifier": gone}),
                    status: 404,
                    code: "ResourceNotFoundException",
                    read_only: true,
                    details: json!({"resourceId": gone, "resourceType": ROOM_RESOURCE_TYPE}),
                    parameters: json!({"identifier": gone}),
                },
                Refused {
                    case: "an event sent to a room the account no longer holds",
                    operation: "SendEvent",
                    body: json!({"roomIdentifier": gone, "eventName": "app.moderation"}),
                    status: 404,
                    code: "ResourceNotFoundException",
                    read_only: false,
                    details: json!({"resourceId": gone, "resourceType": ROOM_RESOURCE_TYPE}),
                    parameters: json!({
                        "roomIdentifier": gone,
                        "eventName": "app.moderation",
                    }),
                },
                Refused {
                    case: "a session longer than the member's modelled maximum",
                    operation: "CreateChatToken",
                    body: json!({
                        "roomIdentifier": live,
                        "userId": "audit-member",
                        "sessionDurationInMinutes": 181,
                    }),
                    status: 400,
                    code: "ValidationException",
                    read_only: false,
                    details: json!({"reason": FIELD_VALIDATION_FAILED}),
                    parameters: json!({
                        "roomIdentifier": live,
                        "userId": RECORDED_MASK,
                        "sessionDurationInMinutes": 181,
                    }),
                },
                Refused {
                    case: "a name outside the member's modelled pattern, refused ahead of \
                           the handler",
                    operation: "CreateRoom",
                    body: json!({"name": "not a room name"}),
                    status: 400,
                    code: "ValidationException",
                    read_only: false,
                    details: json!({"reason": FIELD_VALIDATION_FAILED}),
                    parameters: json!({"name": "not a room name"}),
                },
                Refused {
                    case: "a required member the request did not send, refused ahead of the \
                           handler",
                    operation: "SendEvent",
                    body: json!({"roomIdentifier": live}),
                    status: 400,
                    code: "ValidationException",
                    read_only: false,
                    details: json!({"reason": FIELD_VALIDATION_FAILED}),
                    // A request the codec could not read carries no parameters a record can
                    // report, which is the one row whose `requestParameters` is null.
                    parameters: Value::Null,
                },
            ];

            for row in &rows {
                let case = row.case;
                let answered = ivschat(&router, &runtime, row.operation, &row.body);
                assert_eq!(
                    (answered.status, answered.body.get("Code")),
                    (row.status, Some(&json!(row.code))),
                    "case {case:?}: expected {} {}, got {} with {}",
                    row.status,
                    row.code,
                    answered.status,
                    answered.body
                );
                let message = answered.body["Message"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: a refusal states what to fix: {}", answered.body)
                    })
                    .to_string();

                let record = record_of(
                    &router,
                    &runtime,
                    case,
                    row.operation,
                    &answered.request_id,
                );
                assert_identity(case, &record, row.operation, row.read_only);
                assert_eq!(
                    record.get("errorCode"),
                    Some(&json!(row.code)),
                    "case {case:?}: the record names the fault shape, got {record}"
                );
                assert_eq!(
                    record.get("errorMessage"),
                    Some(&json!(message)),
                    "case {case:?}: the record carries the text the caller saw, got {record}"
                );
                assert_eq!(
                    record.get("requestParameters"),
                    Some(&row.parameters),
                    "case {case:?}: the record reports what the refused call carried, got \
                     {record}"
                );
                // The document the caller was answered in, as the record of what the call
                // answered: the same three members, with the same values.
                let elements = record
                    .get("responseElements")
                    .unwrap_or(&Value::Null)
                    .clone();
                assert_eq!(
                    (elements.get("Code"), elements.get("Message")),
                    (Some(&json!(row.code)), Some(&json!(message))),
                    "case {case:?}: the record carries the refusal document, got {record}"
                );
                for (member, value) in row
                    .details
                    .as_object()
                    .expect("a row's expected details is a document")
                {
                    assert_eq!(
                        elements["Details"].get(member),
                        Some(value),
                        "case {case:?}: the refusal's detail is recorded, got {elements}"
                    );
                }
            }

            // A call this emulator does not implement is NOT an event: nothing served it.
            let events = lookup(&router, &runtime, "EventSource", IVSCHAT_EVENT_SOURCE);
            assert!(
                !events.is_empty(),
                "every call above is an Amazon IVS Chat management event"
            );
            assert!(
                events.iter().all(|event| event.get("errorCode")
                    != Some(&json!("NotImplemented"))),
                "no record may report the scaffold's signal, got {events:?}"
            );
        })
        .expect("spawn the Amazon IVS Chat refusal management-event thread")
        .join()
        .expect("refused Amazon IVS Chat calls must be in CloudTrail event history");
}

/// The three calls that act on a live room: each answers the identifier Amazon IVS Chat
/// generates for it — 12 characters of `^[a-zA-Z0-9]+$`, a fresh one per call — or the
/// modelled not-found when the room is not one the account holds.
#[test]
fn calls_on_a_live_room_answer_a_generated_identifier() {
    std::thread::Builder::new()
        .name("ivschat-room-calls".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            let room = ivschat_ok(&router, &runtime, "CreateRoom", &json!({}))
                .body["arn"]
                .as_str()
                .expect("CreateRoom answers the room's ARN")
                .to_string();
            let absent = format!(
                "arn:aws:ivschat:{REGION}:{}:room/0123456789ab",
                emulator_server::emulator_account_id()
            );

            // The rows differ in the operation, in which optional members they carry and in
            // the values of the ones they do: what the rule generalises over is the call, not
            // one body.
            let rows: Vec<(&str, &str, Value, bool)> = vec![
                (
                    "an event with attributes",
                    "SendEvent",
                    json!({
                        "roomIdentifier": room,
                        "eventName": "app.moderation",
                        "attributes": {"k": "v"},
                    }),
                    true,
                ),
                (
                    "an event with no attributes and a one-character name",
                    "SendEvent",
                    json!({"roomIdentifier": room, "eventName": "a"}),
                    true,
                ),
                (
                    "an event whose name is as long as the member admits",
                    "SendEvent",
                    json!({"roomIdentifier": room, "eventName": "e".repeat(100)}),
                    true,
                ),
                (
                    "a message deletion with a reason",
                    "DeleteMessage",
                    json!({
                        "roomIdentifier": room,
                        "id": "ABCDEFGHIJKL",
                        "reason": "moderated",
                    }),
                    true,
                ),
                (
                    "a message deletion with no reason",
                    "DeleteMessage",
                    json!({"roomIdentifier": room, "id": "000000000000"}),
                    true,
                ),
                (
                    "a disconnect with a reason",
                    "DisconnectUser",
                    json!({
                        "roomIdentifier": room,
                        "userId": "audit-member",
                        "reason": "moderated",
                    }),
                    false,
                ),
                (
                    "a disconnect with no reason",
                    "DisconnectUser",
                    json!({"roomIdentifier": room, "userId": "u"}),
                    false,
                ),
            ];

            let mut answered_ids: Vec<String> = Vec::new();
            for (case, operation, body, answers_an_id) in &rows {
                let answered = ivschat(&router, &runtime, operation, body);
                assert_eq!(
                    answered.status, 200,
                    "case {case:?}: {operation} against a live room must answer 200, got {} \
                     with {}",
                    answered.status, answered.body
                );
                let id = answered.body.get("id").and_then(Value::as_str);
                if !answers_an_id {
                    assert_eq!(
                        id, None,
                        "case {case:?}: this operation's output declares no member, got {}",
                        answered.body
                    );
                    continue;
                }
                let id = id
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected an id, got {}", answered.body)
                    })
                    .to_string();
                assert_eq!(
                    (id.chars().count(), id.chars().all(char::is_alphanumeric)),
                    (OPERATION_ID_LEN, true),
                    "case {case:?}: expected {OPERATION_ID_LEN} alphanumeric characters, got \
                     {id:?}"
                );
                assert!(
                    !answered_ids.contains(&id),
                    "case {case:?}: every call answers its own id, got the already-answered \
                     {id:?}"
                );
                answered_ids.push(id);
            }

            // The same calls against a room the account does not hold are refused by the one
            // rule every operation of this service refuses a missing resource with.
            for (case, operation, mut body) in [
                (
                    "an event",
                    "SendEvent",
                    json!({"roomIdentifier": "", "eventName": "app.moderation"}),
                ),
                (
                    "a message deletion",
                    "DeleteMessage",
                    json!({"roomIdentifier": "", "id": "ABCDEFGHIJKL"}),
                ),
                (
                    "a disconnect",
                    "DisconnectUser",
                    json!({"roomIdentifier": "", "userId": "audit-member"}),
                ),
            ] {
                body["roomIdentifier"] = json!(absent);
                let answered = ivschat(&router, &runtime, operation, &body);
                assert_eq!(
                    (answered.status, answered.body.get("Code")),
                    (404, Some(&json!("ResourceNotFoundException"))),
                    "case {case:?}: expected 404 ResourceNotFoundException for a room the \
                     account does not hold, got {} with {}",
                    answered.status,
                    answered.body
                );
                assert_eq!(
                    answered.body.get("Message"),
                    Some(&json!(format!("Resource: {absent} not found"))),
                    "case {case:?}: the refusal names the identifier the caller sent, got {}",
                    answered.body
                );
            }
        })
        .expect("spawn the Amazon IVS Chat room-call thread")
        .join()
        .expect("calls on a live room must answer a generated identifier");
}
