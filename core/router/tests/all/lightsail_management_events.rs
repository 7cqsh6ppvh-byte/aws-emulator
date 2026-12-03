// SPDX-License-Identifier: CC0-1.0

//! A Lightsail call in CloudTrail event history, across the services that serve one audit
//! question on one engine.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! THAT service, whatever the call answered, so `cloudtrail:LookupEvents` filtered on that
//! service's `eventSource` reports the call under its own `eventName` — one record per call,
//! carrying `readOnly` as the operation's own semantics decide it, the Region the call was
//! signed for, the account it was served for, the `requestParameters` the call was dispatched
//! with, the `responseElements` a mutating call answered, the serving service's error code and
//! message on a refused call and none on a served one, and an `eventTime` in call order. That
//! is how a client proves an action happened: compliance checks, change-detection pipelines,
//! incident timelines and "who deleted this" queries all read the record rather than the
//! caller's own response.
//!
//! Only a cross-service suite can pin this: the record is written by the service that SERVES
//! the call (Lightsail, awsJson1_1) and read back through CloudTrail (awsJson1_1) — two
//! services over ONE engine, as `core/router/src/lib.rs` mounts them.
//!
//! Every call goes over the wire, on a router with request authentication off as every suite
//! in this crate runs it. Assembling the whole router costs stack (see `boot_serve.rs`), so it
//! is built — and the requests driven — on a sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region the calls below are signed for, and the Region their records are looked up in.
const REGION: &str = "us-west-2";

/// The access key id every call carries: a key IAM holds no record of, so it resolves to the
/// account's own identity.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// The signing name of the service under audit.
const SIGNING_NAME: &str = "lightsail";

/// The `eventSource` CloudTrail stamps on a management event of this service.
///
/// SOURCE: the model's own answer — `smithy_query(query="service_info")` on the Lightsail
/// model reports `awsService.cloudTrailEventSource: lightsail.amazonaws.com`.
const EVENT_SOURCE: &str = "lightsail.amazonaws.com";

/// The `X-Amz-Target` prefix the Lightsail service routes on.
const TARGET_PREFIX: &str = "Lightsail_20161128";

/// The static IP the audited calls allocate, read and release.
const STATIC_IP: &str = "audited-static-ip";

/// A bucket bundle id the service does not offer, which is what makes the fourth call a
/// REFUSED one: its record is the one that must carry an `errorCode`.
const UNKNOWN_BUNDLE: &str = "no_such_bundle_9_9";

/// What one call answered.
struct Answer {
    status: u16,
    body: bytes::Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// Dispatch one awsJson1_1 request signed for `signing_name` in [`REGION`].
fn dispatch(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    target: &str,
    body: &Value,
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host.clone())
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header(
            // The signature is never checked: this router runs with authentication off.
            // What the scope carries is the key id and the Region a handler reads.
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential={ACCOUNT_KEY}/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One Lightsail call.
fn lightsail(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    dispatch(
        router,
        runtime,
        SIGNING_NAME,
        &format!("{TARGET_PREFIX}.{operation}"),
        body,
    )
}

/// `cloudtrail:LookupEvents` in [`REGION`], filtered on one attribute, answering each
/// reported event's envelope paired with its parsed `CloudTrailEvent` document — in the
/// order the lookup reports them, which is "sorted by time. The most recent event is listed
/// first."
fn lookup(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    attribute_key: &str,
    attribute_value: &str,
) -> Vec<(Value, Value)> {
    let answered = dispatch(
        router,
        runtime,
        "cloudtrail",
        "CloudTrail_20131101.LookupEvents",
        &json!({
            "LookupAttributes": [{
                "AttributeKey": attribute_key,
                "AttributeValue": attribute_value,
            }],
            "MaxResults": 50,
        }),
    );
    assert_eq!(
        answered.status, 200,
        "LookupEvents({attribute_key}={attribute_value}) must succeed, got {} with {:?}",
        answered.status,
        answered.text()
    );
    answered.json()["Events"]
        .as_array()
        .unwrap_or_else(|| panic!("LookupEvents reports an Events list, got {}", answered.text()))
        .iter()
        .map(|event| {
            let raw = event["CloudTrailEvent"]
                .as_str()
                .unwrap_or_else(|| panic!("an event carries its CloudTrailEvent: {event}"));
            let document: Value = serde_json::from_str(raw)
                .unwrap_or_else(|error| panic!("CloudTrailEvent is JSON ({error}): {raw}"));
            (event.clone(), document)
        })
        .collect()
}

/// The ONE reported event of `records` whose record names `event_name`.
fn only_record<'a>(
    case: &str,
    records: &'a [(Value, Value)],
    event_name: &str,
) -> &'a (Value, Value) {
    let found: Vec<&(Value, Value)> = records
        .iter()
        .filter(|(_, document)| document.get("eventName") == Some(&json!(event_name)))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {case:?}: expected exactly one record of {event_name}, got {found:?}"
    );
    found[0]
}

#[test]
fn every_lightsail_call_is_in_cloudtrail_event_history() {
    std::thread::Builder::new()
        .name("lightsail-management-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            // The calls under audit, in this order: a write, a read of what it wrote, the
            // write that undoes it, and a call the service REFUSES. The API side is asserted
            // first, because a record can only carry what the caller was told.
            let allocated = lightsail(
                &router,
                &runtime,
                "AllocateStaticIp",
                &json!({"staticIpName": STATIC_IP}),
            );
            assert_eq!(
                allocated.status, 200,
                "AllocateStaticIp must be served, got {} with {:?}",
                allocated.status,
                allocated.text()
            );
            let read = lightsail(
                &router,
                &runtime,
                "GetStaticIp",
                &json!({"staticIpName": STATIC_IP}),
            );
            assert_eq!(
                (
                    read.status,
                    read.json()["staticIp"]["name"].as_str().map(str::to_string),
                    read.json()["staticIp"]["isAttached"].as_bool(),
                ),
                (200, Some(STATIC_IP.to_string()), Some(false)),
                "GetStaticIp must report the allocated address, got {} with {:?}",
                read.status,
                read.text()
            );
            let released = lightsail(
                &router,
                &runtime,
                "ReleaseStaticIp",
                &json!({"staticIpName": STATIC_IP}),
            );
            assert_eq!(
                released.status, 200,
                "ReleaseStaticIp must be served, got {} with {:?}",
                released.status,
                released.text()
            );
            let refused = lightsail(
                &router,
                &runtime,
                "CreateBucket",
                &json!({"bucketName": "audited-bucket", "bundleId": UNKNOWN_BUNDLE}),
            );
            let refusal_message = format!("The bundle id {UNKNOWN_BUNDLE} you provided is not valid.");
            assert_eq!(
                (
                    refused.status,
                    refused.json()["__type"].as_str().map(str::to_string),
                    refused.json()["message"].as_str().map(str::to_string),
                ),
                (
                    400,
                    Some("InvalidInputException".to_string()),
                    Some(refusal_message.clone()),
                ),
                "CreateBucket with an unknown bundle must be refused, got {} with {:?}",
                refused.status,
                refused.text()
            );

            // Found the way a client audits a service: a lookup over the account's event
            // history filtered on that service's event source.
            let records = lookup(&router, &runtime, "EventSource", EVENT_SOURCE);
            let reported: Vec<&str> = records
                .iter()
                .filter_map(|(_, document)| document["eventName"].as_str())
                .collect();
            // One record per call, and the lookup reports them most recent first — so the
            // reported order, reversed, is the order the calls were made in.
            let in_call_order: Vec<&str> = reported.iter().copied().rev().collect();
            assert_eq!(
                in_call_order,
                vec![
                    "AllocateStaticIp",
                    "GetStaticIp",
                    "ReleaseStaticIp",
                    "CreateBucket",
                ],
                "expected one record per served call, in call order, got {reported:?}"
            );

            // The `eventTime`s run in call order too: CloudTrail publishes them at
            // whole-second resolution, so calls served inside one second share an instant
            // and the order is non-decreasing rather than strict.
            let times: Vec<String> = records
                .iter()
                .rev()
                .map(|(_, document)| {
                    document["eventTime"]
                        .as_str()
                        .unwrap_or_else(|| panic!("a record carries its eventTime: {document}"))
                        .to_string()
                })
                .collect();
            for pair in times.windows(2) {
                assert!(
                    pair[0] <= pair[1],
                    "expected the eventTimes to run in call order, got {times:?}"
                );
            }

            // Each record's own fields: the three static-IP calls, which differ exactly along
            // what the rule generalises over — a write, a read, a write — and then the refused
            // call.
            let account = engine::emulator_account_id().to_string();
            // (case, eventName, readOnly, whether the record carries responseElements)
            let served: &[(&str, &str, bool, bool)] = &[
                ("the allocation", "AllocateStaticIp", false, true),
                ("the read between them", "GetStaticIp", true, false),
                ("the release", "ReleaseStaticIp", false, true),
            ];
            for (case, event_name, read_only, answers_elements) in served {
                let (event, document) = only_record(case, &records, event_name);
                assert_eq!(
                    (
                        document.get("eventName"),
                        document.get("eventSource"),
                        document.get("eventType"),
                        document.get("readOnly"),
                        document.get("awsRegion"),
                        document.get("recipientAccountId"),
                        document.get("managementEvent"),
                        document.get("errorCode"),
                        document.get("errorMessage"),
                        document.pointer("/requestParameters/staticIpName"),
                    ),
                    (
                        Some(&json!(event_name)),
                        Some(&json!(EVENT_SOURCE)),
                        Some(&json!("AwsApiCall")),
                        Some(&json!(read_only)),
                        Some(&json!(REGION)),
                        Some(&json!(account)),
                        Some(&json!(true)),
                        // A served call carries no error at all.
                        None,
                        None,
                        Some(&json!(STATIC_IP)),
                    ),
                    "case {case:?}: expected the served call's own record, got {document}"
                );
                // A read records a null `responseElements`, as CloudTrail does; a write
                // records what it answered — here the operation log entry the call reported.
                let elements = document.get("responseElements");
                if *answers_elements {
                    assert_eq!(
                        document.pointer("/responseElements/operations/0/resourceName"),
                        Some(&json!(STATIC_IP)),
                        "case {case:?}: expected the record to carry what the write answered, \
                         got {document}"
                    );
                } else {
                    assert_eq!(
                        elements,
                        Some(&Value::Null),
                        "case {case:?}: expected a read to record no response elements, got \
                         {document}"
                    );
                }
                // The envelope a lookup reports beside the record names the same call, and
                // carries the same id, so a client reading either finds the other.
                assert_eq!(
                    (
                        event.get("EventName"),
                        event.get("EventSource"),
                        event.get("ReadOnly"),
                        event.get("EventId"),
                    ),
                    (
                        Some(&json!(event_name)),
                        Some(&json!(EVENT_SOURCE)),
                        Some(&json!(read_only.to_string())),
                        document.get("eventID"),
                    ),
                    "case {case:?}: expected the envelope of its own record, got {event}"
                );
            }

            // The refused call: recorded as the write it attempted, with the service's own
            // error code and the message the caller was answered with, the parameters it was
            // dispatched with, and nothing for a response it never got.
            let (_, refused_record) = only_record("the refused create", &records, "CreateBucket");
            assert_eq!(
                (
                    refused_record.get("readOnly"),
                    refused_record.get("errorCode"),
                    refused_record.get("errorMessage"),
                    refused_record.pointer("/requestParameters/bucketName"),
                    refused_record.pointer("/requestParameters/bundleId"),
                    refused_record.get("responseElements"),
                ),
                (
                    Some(&json!(false)),
                    Some(&json!("InvalidInputException")),
                    Some(&json!(refusal_message)),
                    Some(&json!("audited-bucket")),
                    Some(&json!(UNKNOWN_BUNDLE)),
                    Some(&Value::Null),
                ),
                "case \"the refused create\": expected the refused call's own record, got \
                 {refused_record}"
            );

            // The lookup a client makes for ONE operation of this service finds that call's
            // record and no other, so the event source filter above is not the only way in.
            let by_name = lookup(&router, &runtime, "EventName", "GetStaticIp");
            assert_eq!(
                by_name.len(),
                1,
                "expected the one GetStaticIp record, got {by_name:?}"
            );
            assert_eq!(
                by_name[0].1.get("eventSource"),
                Some(&json!(EVENT_SOURCE)),
                "expected the record of this service's own call, got {}",
                by_name[0].1
            );
        })
        .expect("spawn the lightsail-management-events thread")
        .join()
        .expect("every Lightsail call must be in CloudTrail event history");
}
