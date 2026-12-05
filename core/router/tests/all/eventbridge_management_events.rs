// SPDX-License-Identifier: CC0-1.0

//! An EventBridge control-plane call in CloudTrail event history, across the services that
//! serve one audit question on one engine.
//!
//! RULE: a service that serves a control-plane API call records it as a management event of
//! THAT service's own event source, whatever the call answered, so `cloudtrail:LookupEvents`
//! reports the call under its own `eventName` with the `requestParameters` it was dispatched
//! with — and, for a call the service refused, the classification that service's control plane
//! hands CloudTrail and no `responseElements` at all. The two EventBridge APIs are two event
//! sources: the classic bus API records as `events.amazonaws.com` and the v2 bus API as
//! `eventsv2.amazonaws.com`, which is what lets a client tell apart which endpoint served a
//! call even though the two share one SigV4 signing name — and the two classify a refusal
//! differently, which is what a client keying on `errorCode` reads: the classic API hands
//! CloudTrail one opaque code for every refusal it answers ([`CLASSIC_REFUSAL_CODE`]), while
//! the v2 API propagates the modelled exception its caller was answered with
//! ([`MODELLED_REFUSAL_CODE`]). So ONE logical refusal — a bus name already taken — is two
//! audit buckets.
//!
//! Only a cross-service suite can pin this: the record is written by the service that SERVES
//! the call (EventBridge, `awsJson1_1`, and the v2 endpoint, `rpcv2Cbor`) and read back
//! through CloudTrail (`awsJson1_1`) — three services over ONE engine, as
//! `core/router/src/lib.rs` mounts them.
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

/// The Region every call below is signed for, and the Region its records are looked up in.
const REGION: &str = "us-west-2";

/// The access key id every call carries: a key IAM holds no record of, so it resolves to the
/// account's own identity.
const ACCOUNT_KEY: &str = "EMULATORTESTKEY12345";

/// The SigV4 signing name both EventBridge endpoints sign as — which is why the event source
/// below, and not the signing name, is what tells their records apart.
const SIGNING_NAME: &str = "events";

/// The `eventSource` CloudTrail stamps on a management event of the CLASSIC bus API.
///
/// SOURCE: that model's own answer — `smithy_query(query="service_info")` reports
/// `awsService.cloudTrailEventSource: events.amazonaws.com`.
const CLASSIC_EVENT_SOURCE: &str = "events.amazonaws.com";

/// The `eventSource` CloudTrail stamps on a management event of the V2 bus API.
///
/// SOURCE: `smithy_query(query="service_info")` on that model — it declares no
/// `cloudTrailEventSource`, and its `awsService.endpointPrefix` is `eventsv2`, which
/// CloudTrail stamps in its `<endpointPrefix>.amazonaws.com` form.
const V2_EVENT_SOURCE: &str = "eventsv2.amazonaws.com";

/// The `errorCode` a record of a refused call of the CLASSIC bus API carries: that control
/// plane's own classification of every failure it answers, which is not the modelled exception
/// its caller read — the callers of both refused creates below read
/// [`MODELLED_REFUSAL_CODE`].
const CLASSIC_REFUSAL_CODE: &str = "UnknownError";

/// The modelled exception a create of a name already taken is answered with on EITHER
/// endpoint, and the `errorCode` the V2 record carries: that API propagates the exception its
/// caller read (`smithy_query(query="operation", operation="CreateEventBus")` declares
/// `ResourceAlreadyExistsException` on both models).
const MODELLED_REFUSAL_CODE: &str = "ResourceAlreadyExistsException";

/// The bus name both endpoints create, so each record can be found by the name its call
/// carried.
const BUS: &str = "sim2real-audited-bus";

/// The tag pair the creates carry and the tag writes add.
const TAG_KEY: &str = "sim2real";
const TAG_VALUE: &str = "dup";

/// The number of lower-case alphanumeric characters an `EventBusArn` of the v2 endpoint ends
/// in: its modelled `@pattern` pins the identifier segment at exactly `[a-z0-9]{25}`
/// (`smithy_query(query="operation", operation="DescribeEventBus")`).
const V2_BUS_ID_LEN: usize = 25;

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

/// A SigV4 `Authorization` header whose credential scope names the Region and `signing_name`.
///
/// The signature is never checked: this router runs with authentication off. What the scope
/// carries is the key id and the Region a handler reads.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY}/20260101/{REGION}/{signing_name}/\
         aws4_request, SignedHeaders=host, Signature=not-verified"
    )
}

/// Dispatch one `awsJson1_1` request addressed to `host_prefix`'s endpoint.
fn json_call(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    host_prefix: &str,
    signing_name: &str,
    target: &str,
    body: &Value,
) -> Answer {
    let host = format!("{host_prefix}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization(signing_name))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// One call to the CLASSIC EventBridge endpoint.
fn classic(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    json_call(
        router,
        runtime,
        SIGNING_NAME,
        SIGNING_NAME,
        &format!("AWSEvents.{operation}"),
        body,
    )
}

/// One call to the V2 endpoint, whose `rpcv2Cbor` wire names the operation in the URI and
/// carries a CBOR body.
///
/// The endpoint HOST is what tells the router this is the v2 endpoint: its SigV4 signing name
/// is shared with the classic endpoint, and the two are told apart by the host and the URI
/// path space.
fn v2(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: Vec<u8>,
) -> Answer {
    let host = format!("eventsv2.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://{host}/service/AWSEventsV2/operation/{operation}"
        ))
        .header("host", host)
        .header("content-type", "application/cbor")
        .header("accept", "application/cbor")
        .header("smithy-protocol", "rpc-v2-cbor")
        .header("authorization", authorization(SIGNING_NAME))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let (parts, body) = response.into_parts();
    Answer {
        status: parts.status.as_u16(),
        body,
    }
}

/// `cloudtrail:LookupEvents` in [`REGION`], filtered on one attribute, answering each
/// reported event's envelope paired with its parsed `CloudTrailEvent` document.
fn lookup(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    attribute_key: &str,
    attribute_value: &str,
) -> Vec<(Value, Value)> {
    let answered = json_call(
        router,
        runtime,
        "cloudtrail",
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

/// The CBOR body of a v2 `CreateEventBus` naming `name` under `client_token`, tagged with the
/// one pair above.
fn v2_create_event_bus(name: &str, client_token: &str) -> Vec<u8> {
    let mut body = Vec::new();
    cbor_head(&mut body, 5, 3);
    cbor_text(&mut body, "Name");
    cbor_text(&mut body, name);
    cbor_text(&mut body, "ClientToken");
    cbor_text(&mut body, client_token);
    cbor_text(&mut body, "Tags");
    cbor_head(&mut body, 5, 1);
    cbor_text(&mut body, TAG_KEY);
    cbor_text(&mut body, TAG_VALUE);
    body
}

/// The CBOR body of a v2 `TagResource` writing one pair onto the resource at `arn`.
fn v2_tag_resource(arn: &str, key: &str, value: &str) -> Vec<u8> {
    let mut body = Vec::new();
    cbor_head(&mut body, 5, 2);
    cbor_text(&mut body, "ResourceArn");
    cbor_text(&mut body, arn);
    cbor_text(&mut body, "Tags");
    cbor_head(&mut body, 5, 1);
    cbor_text(&mut body, key);
    cbor_text(&mut body, value);
    body
}

/// A CBOR text string.
fn cbor_text(body: &mut Vec<u8>, text: &str) {
    cbor_head(body, 3, text.len() as u64);
    body.extend_from_slice(text.as_bytes());
}

/// The initial byte, and any length bytes after it, of a definite-length CBOR item of major
/// type `major` carrying the argument `value` — every width CBOR defines, so no length is
/// truncated into a head too narrow to hold it.
fn cbor_head(body: &mut Vec<u8>, major: u8, value: u64) {
    let major = major << 5;
    match value {
        0..=23 => body.push(major | value as u8),
        24..=0xFF => body.extend_from_slice(&[major | 24, value as u8]),
        0x100..=0xFFFF => {
            body.push(major | 25);
            body.extend_from_slice(&(value as u16).to_be_bytes());
        }
        0x1_0000..=0xFFFF_FFFF => {
            body.push(major | 26);
            body.extend_from_slice(&(value as u32).to_be_bytes());
        }
        _ => {
            body.push(major | 27);
            body.extend_from_slice(&value.to_be_bytes());
        }
    }
}

/// The ARN the v2 endpoint minted for the bus called [`BUS`], read out of its CBOR answer.
///
/// Nothing here decodes CBOR: the ARN's form is fixed by its modelled `@pattern` — the
/// prefix this emulator's account and Region determine, then the name, then one `/` and
/// exactly [`V2_BUS_ID_LEN`] characters — so the prefix is found in the answer's bytes and
/// the identifier read off its tail.
fn v2_bus_arn(answered: &Answer) -> String {
    let prefix = format!(
        "arn:aws:events:{REGION}:{}:event-busv2/{BUS}/",
        engine::emulator_account_id()
    );
    let bytes = &answered.body[..];
    let at = bytes
        .windows(prefix.len())
        .position(|window| window == prefix.as_bytes())
        .unwrap_or_else(|| {
            panic!(
                "the v2 CreateEventBus answer must carry the bus ARN, got {:?}",
                answered.text()
            )
        });
    let end = at + prefix.len() + V2_BUS_ID_LEN;
    assert!(
        end <= bytes.len(),
        "the v2 CreateEventBus answer must carry a whole bus ARN, got {:?}",
        answered.text()
    );
    String::from_utf8_lossy(&bytes[at..end]).to_string()
}

/// The `(eventSource, errorCode)` pairs `records` report, sorted so the set is comparable.
fn by_source_and_error(records: &[(Value, Value)]) -> Vec<(String, Option<String>)> {
    let mut pairs: Vec<(String, Option<String>)> = records
        .iter()
        .map(|(_, document)| {
            (
                document["eventSource"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                document
                    .get("errorCode")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )
        })
        .collect();
    pairs.sort();
    pairs
}

#[test]
fn both_eventbridge_endpoints_record_their_calls_in_cloudtrail_event_history() {
    std::thread::Builder::new()
        .name("eventbridge-management-events".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a current-thread runtime");

            // The classic endpoint: a create, then the same create again, which it refuses.
            let created = classic(
                &router,
                &runtime,
                "CreateEventBus",
                &json!({"Name": BUS, "Tags": [{"Key": TAG_KEY, "Value": TAG_VALUE}]}),
            );
            assert_eq!(
                created.status, 200,
                "the classic CreateEventBus must be served, got {} with {:?}",
                created.status,
                created.text()
            );
            let classic_arn = created.json()["EventBusArn"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "the classic CreateEventBus must report an EventBusArn, got {:?}",
                        created.text()
                    )
                })
                .to_string();
            let refused = classic(&router, &runtime, "CreateEventBus", &json!({"Name": BUS}));
            assert_ne!(
                refused.status, 200,
                "a classic create of a name already taken must be refused, got {:?}",
                refused.text()
            );
            // The CALLER of the classic endpoint reads the modelled exception, whatever the
            // record of that same call is classified under: the two sides of the rule.
            assert!(
                refused.json()["__type"]
                    .as_str()
                    .is_some_and(|wire| wire.ends_with(MODELLED_REFUSAL_CODE)),
                "the classic refusal must answer the modelled {MODELLED_REFUSAL_CODE}, got {:?}",
                refused.text()
            );

            // The v2 endpoint, whose buses live in a namespace of their own: the same two
            // calls, each under a client token of its own so idempotency answers neither.
            let v2_created = v2(
                &router,
                &runtime,
                "CreateEventBus",
                v2_create_event_bus(BUS, "token-for-the-audited-create"),
            );
            assert_eq!(
                v2_created.status, 200,
                "the v2 CreateEventBus must be served, got {} with {:?}",
                v2_created.status,
                v2_created.text()
            );
            let v2_arn = v2_bus_arn(&v2_created);
            let v2_refused = v2(
                &router,
                &runtime,
                "CreateEventBus",
                v2_create_event_bus(BUS, "token-for-the-refused-create"),
            );
            assert_ne!(
                v2_refused.status, 200,
                "a v2 create of a name already taken must be refused, got {:?}",
                v2_refused.text()
            );

            // A tag write on each endpoint's bus, through that endpoint's own API.
            let classic_tagged = classic(
                &router,
                &runtime,
                "TagResource",
                &json!({
                    "ResourceARN": classic_arn,
                    "Tags": [{"Key": TAG_KEY, "Value": TAG_VALUE}],
                }),
            );
            assert_eq!(
                classic_tagged.status, 200,
                "the classic TagResource must be served, got {} with {:?}",
                classic_tagged.status,
                classic_tagged.text()
            );
            let v2_tagged = v2(
                &router,
                &runtime,
                "TagResource",
                v2_tag_resource(&v2_arn, TAG_KEY, TAG_VALUE),
            );
            assert_eq!(
                v2_tagged.status, 200,
                "the v2 TagResource must be served, got {} with {:?}",
                v2_tagged.status,
                v2_tagged.text()
            );

            // Found the way a client audits these APIs: a lookup of the account's event
            // history for the operation it is reconciling.
            let creates = lookup(&router, &runtime, "EventName", "CreateEventBus");
            assert_eq!(
                by_source_and_error(&creates),
                vec![
                    (CLASSIC_EVENT_SOURCE.to_string(), None),
                    (
                        CLASSIC_EVENT_SOURCE.to_string(),
                        Some(CLASSIC_REFUSAL_CODE.to_string()),
                    ),
                    (V2_EVENT_SOURCE.to_string(), None),
                    (
                        V2_EVENT_SOURCE.to_string(),
                        Some(MODELLED_REFUSAL_CODE.to_string()),
                    ),
                ],
                "expected one record per create, keyed by the source that served it and the \
                 classification that source audits its refusal under, got {creates:?}"
            );
            for (case, document) in creates.iter().map(|(_, document)| {
                (
                    document["eventSource"].as_str().unwrap_or_default(),
                    document,
                )
            }) {
                assert_eq!(
                    (
                        document.pointer("/requestParameters/name"),
                        document.get("eventType"),
                        document.get("readOnly"),
                        document.get("awsRegion"),
                    ),
                    (
                        Some(&json!(BUS)),
                        Some(&json!("AwsApiCall")),
                        Some(&json!(false)),
                        Some(&json!(REGION)),
                    ),
                    "case {case:?}: expected the create's own record, got {document}"
                );
                // A refused create answered nothing, so its record carries a sentence and no
                // response elements; a served one carries what it answered and no error.
                match document.get("errorCode") {
                    Some(_) => assert!(
                        document
                            .get("errorMessage")
                            .and_then(Value::as_str)
                            .is_some_and(|message| !message.is_empty())
                            && document.get("responseElements") == Some(&Value::Null),
                        "case {case:?}: expected a refusal's sentence and no response \
                         elements, got {document}"
                    ),
                    None => assert!(
                        document
                            .get("responseElements")
                            .is_some_and(Value::is_object),
                        "case {case:?}: expected the served create to record what it \
                         answered, got {document}"
                    ),
                }
            }

            // The tag writes: one record per endpoint, each naming the bus it wrote to and
            // the pair it wrote — the classic API in the member its model declares
            // (`ResourceARN`) and the v2 API in its own (`ResourceArn`), each recorded with
            // the lower-case first letter CloudTrail spells a member with.
            let tag_writes = lookup(&router, &runtime, "EventName", "TagResource");
            let mut sources: Vec<&str> = tag_writes
                .iter()
                .filter_map(|(_, document)| document["eventSource"].as_str())
                .collect();
            sources.sort_unstable();
            assert_eq!(
                sources,
                vec![CLASSIC_EVENT_SOURCE, V2_EVENT_SOURCE],
                "expected a TagResource record from each endpoint, got {tag_writes:?}"
            );
            for (_, document) in &tag_writes {
                let source = document["eventSource"].as_str().unwrap_or_default();
                let (arn_member, tag_value) = if source == CLASSIC_EVENT_SOURCE {
                    ("/requestParameters/resourceARN", "/requestParameters/tags/0/value")
                } else {
                    (
                        "/requestParameters/resourceArn",
                        "/requestParameters/tags/sim2real",
                    )
                };
                let expected_arn = if source == CLASSIC_EVENT_SOURCE {
                    classic_arn.clone()
                } else {
                    v2_arn.clone()
                };
                assert_eq!(
                    (
                        document.pointer(arn_member),
                        document.pointer(tag_value),
                        document.get("readOnly"),
                        document.get("errorCode"),
                    ),
                    (
                        Some(&json!(expected_arn)),
                        Some(&json!(TAG_VALUE)),
                        Some(&json!(false)),
                        None,
                    ),
                    "case {source:?}: expected the tag write's record to carry the bus ARN \
                     and the pair it wrote, got {document}"
                );
            }
        })
        .expect("spawn the eventbridge-management-events thread")
        .join()
        .expect("both EventBridge endpoints must record their calls in event history");
}
