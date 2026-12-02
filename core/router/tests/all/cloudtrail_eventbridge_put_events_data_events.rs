// SPDX-License-Identifier: CC0-1.0

//! What a LOGGING trail delivers for the account's EventBridge PUBLICATIONS: the calls that
//! put an event onto an event bus, as against the control-plane calls that administer the
//! account's buses and rules.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: EventBridge
//! serves the publication, CloudTrail holds the trail and decides the delivery, and Amazon S3
//! is where the log files land. Every call goes over the wire the way a client makes it, and
//! the log bucket is created, policied and listed through Amazon S3's own API over the same
//! router, so a delivered log file counts only if the object store itself answers with it.
//!
//! RULE: an advanced event selector's `resources.type` admits every resource type CloudTrail
//! logs data events for — the event bus among them — so a selector naming one is STORED and
//! read back rather than refused; and a call on the CONTENTS of such a resource is a
//! CloudTrail DATA event of it, delivered as a log file into the bucket of each trail whose
//! event selectors admit it and of no other. For EventBridge the call on a bus's contents is
//! the PUBLICATION, whose record carries the `Data` category, the operation as its
//! `eventName`, the publication's write class, and the bus it reached as its one resource —
//! by the `AWS::Events::EventBus` type and that bus's ARN, which is what a selector selects
//! it by.
//!
//! The trail's own SELECTOR is what each row asserts the record through: a selector admits an
//! event only when every one of its field selectors does, so a file arriving under a trail
//! that pins the category, the resource type, the resource ARN, the event name and the
//! read/write class is that record carrying those very values — and a near miss on any one of
//! them arriving nowhere is the same statement from the other side. The rows therefore span
//! what the rule generalises over: which fields the trail's selector pins and which values it
//! pins them to, which bus the publication names and how it names it, how many entries and
//! how many buses one call carries, and whether the call is a publication at all.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, which is the Region the trails are homed in
/// and so the Region their log files land under.
const REGION: &str = "us-east-1";

/// The account every emulated resource and every delivered record belongs to.
const ACCOUNT: &str = "000000000000";

/// The `eventCategory` of a data event.
const DATA_CATEGORY: &str = "Data";

/// The resource type an event bus is named by in a delivered record's `resources` and in a
/// selector's `resources.type` field — the type this issue's selector names.
const EVENT_BUS_RESOURCE_TYPE: &str = "AWS::Events::EventBus";

/// Another data-event resource type, for the selector that admits a class this account never
/// serves here. Not one the issue cited.
const OBJECT_RESOURCE_TYPE: &str = "AWS::S3::Object";

/// The operation a publication is recorded as, and a control-plane operation of the same bus
/// for the selector that names another one.
const PUT_EVENTS_EVENT_NAME: &str = "PutEvents";
const CONTROL_PLANE_EVENT_NAME: &str = "DescribeEventBus";

/// The segments of a log file's key, and what its name ends with.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";
const LOG_FILE_SUFFIX: &str = ".json.gz";

/// The bucket every trail below delivers into.
const LOG_BUCKET: &str = "put-events-data-event-logs";

/// The buses this account holds: the one a scoped selector names, a sibling it must not
/// admit, and the account's own default bus, which a publication naming no bus reaches.
const SUBJECT_BUS: &str = "put-events-data-event-subject";
const SIBLING_BUS: &str = "put-events-data-event-sibling";
const DEFAULT_BUS: &str = "default";

/// The `Source` and `DetailType` every published entry carries: the three members an entry
/// must have for EventBridge to accept it are `Detail`, `DetailType` and `Source`.
const EVENT_SOURCE: &str = "com.example.orders";
const EVENT_DETAIL_TYPE: &str = "order placed";
const EVENT_DETAIL: &str = r#"{"orderId":"A-1"}"#;

/// How often, and for how long at most, a poll looks for a delivery. The deadline is far
/// above the span a delivery takes, so a loaded host waits longer rather than failing.
const LOOK: Duration = Duration::from_millis(50);
const LOOKS: usize = 400;

/// One answer as its caller reads it: the status, the raw body and the body parsed as JSON.
struct Answered {
    status: u16,
    text: String,
    body: Value,
}

/// EventBridge, CloudTrail and Amazon S3 over one shared engine, exactly as
/// `core/router/src/lib.rs` mounts them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so requests are unauthenticated; the credential scope
    // is still carried, because it is what names the Region and the caller.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` whose credential scope names `signing_name`, which is what routes
/// the request. The signature is never checked here.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Dispatch one request and read back its status and body.
async fn dispatch(
    router: &MultiServiceRouter,
    method: &str,
    signing_name: &str,
    uri: &str,
    content_type: &str,
    body: Vec<u8>,
    headers: &[(&str, &str)],
) -> Answered {
    let mut builder = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let text = String::from_utf8_lossy(&bytes).to_string();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Answered { status, text, body }
}

/// One CloudTrail call (`awsJson1_1`, `CloudTrail_20131101.<Operation>`), answered as it
/// stands — a case asserts the status itself.
async fn cloudtrail_call(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        "POST",
        "cloudtrail",
        "/",
        "application/x-amz-json-1.1",
        body.to_string().into_bytes(),
        &[(
            "x-amz-target",
            &format!("CloudTrail_20131101.{operation}"),
        )],
    )
    .await
}

/// One CloudTrail call that must be served, answered as its parsed body.
async fn cloudtrail(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let answered = cloudtrail_call(router, operation, body).await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {} with {}",
        answered.status, answered.text
    );
    answered.body
}

/// One EventBridge call (`awsJson1_1`, `AWSEvents.<Operation>`), answered as it stands.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> Answered {
    dispatch(
        router,
        "POST",
        "events",
        "/",
        "application/x-amz-json-1.1",
        body.to_string().into_bytes(),
        &[("x-amz-target", &format!("AWSEvents.{operation}"))],
    )
    .await
}

/// One EventBridge call that must be served, answered as its parsed body.
async fn served_events(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let answered = events(router, operation, body).await;
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {} with {}",
        answered.status, answered.text
    );
    answered.body
}

/// Create the bucket the trails deliver into, carrying the policy that lets CloudTrail write
/// its log files there — exactly the two calls a client makes.
async fn log_bucket(router: &MultiServiceRouter) {
    let created = dispatch(
        router,
        "PUT",
        "s3",
        &format!("/{LOG_BUCKET}"),
        "application/xml",
        Vec::new(),
        &[],
    )
    .await;
    assert_eq!(
        created.status, 200,
        "setup: CreateBucket({LOG_BUCKET:?}) must succeed, got {} with {}",
        created.status, created.text
    );
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AWSCloudTrailWrite",
            "Effect": "Allow",
            "Principal": { "Service": "cloudtrail.amazonaws.com" },
            "Action": "s3:PutObject",
            "Resource": format!("arn:aws:s3:::{LOG_BUCKET}/*"),
            "Condition": {
                "StringEquals": { "s3:x-amz-acl": "bucket-owner-full-control" },
            },
        }],
    })
    .to_string();
    let policied = dispatch(
        router,
        "PUT",
        "s3",
        &format!("/{LOG_BUCKET}?policy"),
        "application/json",
        policy.into_bytes(),
        &[],
    )
    .await;
    assert!(
        (200..300).contains(&policied.status),
        "setup: PutBucketPolicy({LOG_BUCKET:?}) must succeed, got {} with {}",
        policied.status,
        policied.text
    );
}

/// Create one custom event bus and answer the ARN EventBridge minted for it.
async fn event_bus(router: &MultiServiceRouter, name: &str) -> String {
    let created = served_events(router, "setup", "CreateEventBus", &json!({ "Name": name })).await;
    created["EventBusArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateEventBus({name:?}) answers an EventBusArn"))
        .to_string()
}

/// The ARN of the account's default bus, as EventBridge reports it.
async fn default_bus_arn(router: &MultiServiceRouter) -> String {
    let described =
        served_events(router, "setup", "DescribeEventBus", &json!({ "Name": DEFAULT_BUS })).await;
    described["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: DescribeEventBus answers an Arn, got {described}"))
        .to_string()
}

/// Point a trail at the log bucket under `key_prefix` — `None` for a trail that carries none,
/// whose files land at the bucket's root — configure it with `selectors` and start it logging:
/// the calls a client makes, each of which must be served.
///
/// `selectors` is the whole `PutEventSelectors` body but the trail's name, so a case can
/// configure the trail with ADVANCED selectors or with none at all. The trail is addressed by
/// the ARN `CreateTrail` answered from then on.
async fn logging_trail(
    router: &MultiServiceRouter,
    case: &str,
    trail: &str,
    key_prefix: Option<&str>,
    selectors: Option<&Value>,
) -> String {
    let mut created = json!({
        "Name": trail,
        "S3BucketName": LOG_BUCKET,
        "IsMultiRegionTrail": false,
        "IncludeGlobalServiceEvents": false,
    });
    if let Some(key_prefix) = key_prefix {
        created["S3KeyPrefix"] = json!(key_prefix);
    }
    let created = cloudtrail(router, case, "CreateTrail", &created).await;
    let trail_arn = created["TrailARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: CreateTrail answers a TrailARN, got {created}"))
        .to_string();
    if let Some(selectors) = selectors {
        let mut body = json!({ "TrailName": trail_arn });
        for (member, value) in selectors
            .as_object()
            .expect("a case's selectors are a document")
        {
            body[member] = value.clone();
        }
        let applied = cloudtrail_call(router, "PutEventSelectors", &body).await;
        // The first half of the rule: a selector naming a resource type data events are
        // logged for is STORED, so the refusal of a valid type is a defect of its own.
        assert_eq!(
            applied.status, 200,
            "case {case:?}: PutEventSelectors must accept {}, got {} with {}",
            body,
            applied.status,
            applied.text
        );
        let read = cloudtrail(router, case, "GetEventSelectors", &json!({ "TrailName": trail_arn }))
            .await;
        assert_eq!(
            read.get("AdvancedEventSelectors"),
            selectors.get("AdvancedEventSelectors"),
            "case {case:?}: expected the applied selectors read back verbatim, got {read}"
        );
    }
    cloudtrail(router, case, "StartLogging", &json!({ "Name": trail_arn })).await;
    let status = cloudtrail(router, case, "GetTrailStatus", &json!({ "Name": trail_arn })).await;
    assert_eq!(
        status.get("IsLogging"),
        Some(&json!(true)),
        "case {case:?}: expected the trail to report itself logging, got {status}"
    );
    trail_arn
}

/// Stop and remove the trail a case installed, so what one case delivered is read apart from
/// every other case's.
async fn remove_trail(router: &MultiServiceRouter, case: &str, trail_arn: &str) {
    cloudtrail(router, case, "StopLogging", &json!({ "Name": trail_arn })).await;
    cloudtrail(router, case, "DeleteTrail", &json!({ "Name": trail_arn })).await;
}

/// The trail's whole delivery area under the key prefix it was created with, which is where a
/// consumer of the trail looks for its files — the bucket's own root for a trail that carries
/// no prefix.
fn delivery_prefix(key_prefix: Option<&str>) -> String {
    let prefix = key_prefix
        .map(|prefix| format!("{prefix}/"))
        .unwrap_or_default();
    format!("{prefix}{LOG_FILE_ROOT_SEGMENT}/{ACCOUNT}/{LOG_FILE_SERVICE_SEGMENT}/")
}

/// Every object key the log bucket holds under `prefix`, as Amazon S3's own `ListObjectsV2`
/// reports them.
async fn keys_under(router: &MultiServiceRouter, case: &str, prefix: &str) -> Vec<String> {
    let listed = dispatch(
        router,
        "GET",
        "s3",
        &format!("/{LOG_BUCKET}?list-type=2&prefix={prefix}"),
        "application/xml",
        Vec::new(),
        &[],
    )
    .await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: listing {LOG_BUCKET}/{prefix} must succeed, got {} with {}",
        listed.status, listed.text
    );
    let mut keys: Vec<String> = Vec::new();
    let mut rest = listed.text.as_str();
    while let Some(start) = rest.find("<Key>") {
        let after = &rest[start + "<Key>".len()..];
        let Some(end) = after.find("</Key>") else { break };
        keys.push(after[..end].to_string());
        rest = &after[end..];
    }
    keys.sort();
    keys
}

/// Assert `key` is laid out the way a CloudTrail log file of this trail is: the trail's own
/// delivery area, then the Region, the day, and a file named for the account, the service and
/// the Region.
fn assert_log_file_key(case: &str, key: &str, key_prefix: Option<&str>) {
    let prefix = format!("{}{REGION}/", delivery_prefix(key_prefix));
    assert!(
        key.starts_with(&prefix),
        "case {case:?}: expected a log file under {prefix:?}, got {key:?}"
    );
    let segments: Vec<&str> = key[prefix.len()..].split('/').collect();
    assert_eq!(
        segments.len(),
        4,
        "case {case:?}: expected <year>/<month>/<day>/<file> under {prefix:?}, got {key:?}"
    );
    for (index, width) in [(0_usize, 4_usize), (1, 2), (2, 2)] {
        let segment = segments[index];
        assert!(
            segment.len() == width && segment.chars().all(char::is_numeric),
            "case {case:?}: expected a {width}-digit date segment, got {segment:?} in {key:?}"
        );
    }
    let file = segments[3];
    let expected_start = format!("{ACCOUNT}_{LOG_FILE_SERVICE_SEGMENT}_{REGION}_");
    assert!(
        file.starts_with(&expected_start) && file.ends_with(LOG_FILE_SUFFIX),
        "case {case:?}: expected a file named {expected_start}<minute>_<unique>\
         {LOG_FILE_SUFFIX}, got {file:?}"
    );
}

/// One advanced event selector, as the field selectors it states.
fn advanced(fields: Vec<Value>) -> Value {
    json!({ "AdvancedEventSelectors": [{ "Name": "the case's selector", "FieldSelectors": fields }] })
}

/// One field selector stating `Equals` over `values`, which is the only operator the category,
/// the resource type and the read/write field take.
fn equals(field: &str, values: &[&str]) -> Value {
    json!({ "Field": field, "Equals": values })
}

/// The selector a client installs to log the publications onto every bus of the account: the
/// `Data` category and the event-bus resource type.
fn published_bus_selector() -> Value {
    advanced(vec![
        equals("eventCategory", &[DATA_CATEGORY]),
        equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
    ])
}

/// One `PutEvents` entry onto `bus` — `None` for an entry naming no bus at all, which
/// publishes onto the account's default bus.
fn entry(bus: Option<&str>) -> Value {
    let mut entry = json!({
        "Source": EVENT_SOURCE,
        "DetailType": EVENT_DETAIL_TYPE,
        "Detail": EVENT_DETAIL,
    });
    if let Some(bus) = bus {
        entry["EventBusName"] = json!(bus);
    }
    entry
}

/// Which call a case makes.
enum Call {
    /// A publication of the given entries.
    Publish(Vec<Value>),
    /// A control-plane read of a bus, which is a management call.
    Read(&'static str),
}

/// One case of the delivery table: the trail the account carries, the call the client makes,
/// and whether that trail delivers a record for it.
struct Delivery {
    case: String,
    /// The trail's event selectors, as the `PutEventSelectors` body but the trail's name —
    /// `None` for a trail configured with none at all, which logs management events only.
    selectors: Option<Value>,
    /// The call the client makes.
    call: Call,
    /// How many records the trail must have delivered for it.
    delivered: usize,
}

/// RULE: a publication is delivered as a DATA event of the bus it reached, into the bucket of
/// each trail whose event selectors admit it and of no other — and the selector that names
/// the event-bus resource type is stored rather than refused.
#[tokio::test]
async fn a_publication_is_delivered_only_to_a_trail_whose_selector_admits_it() {
    let router = router();
    log_bucket(&router).await;
    let subject = event_bus(&router, SUBJECT_BUS).await;
    let sibling = event_bus(&router, SIBLING_BUS).await;
    let default = default_bus_arn(&router).await;

    let cases: Vec<Delivery> = vec![
        Delivery {
            case: "the published event-bus data selector".to_string(),
            selectors: Some(published_bus_selector()),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "the same selector, publishing onto the default bus".to_string(),
            selectors: Some(published_bus_selector()),
            call: Call::Publish(vec![entry(None)]),
            delivered: 1,
        },
        Delivery {
            case: "a selector scoped to the bus the entry named".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
                equals("resources.ARN", &[&subject]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "a selector scoped to the bus, named by its ARN in the entry".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&subject]),
            ])),
            call: Call::Publish(vec![entry(Some(&subject))]),
            delivered: 1,
        },
        Delivery {
            case: "a selector scoped to a sibling bus, publishing onto the subject".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&sibling]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 0,
        },
        Delivery {
            case: "a selector scoped to a sibling bus, publishing onto the sibling".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&sibling]),
            ])),
            call: Call::Publish(vec![entry(Some(SIBLING_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "a selector scoped to the default bus, publishing onto a custom one"
                .to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&default]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 0,
        },
        Delivery {
            case: "one scoped selector, a batch naming the scoped bus and another".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&subject]),
            ])),
            call: Call::Publish(vec![entry(Some(SIBLING_BUS)), entry(Some(SUBJECT_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "one scoped selector, a batch naming two other buses".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.ARN", &[&subject]),
            ])),
            call: Call::Publish(vec![entry(Some(SIBLING_BUS)), entry(None)]),
            delivered: 0,
        },
        Delivery {
            case: "a data selector over another resource type".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.type", &[OBJECT_RESOURCE_TYPE]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 0,
        },
        Delivery {
            case: "a data selector narrowed to reads, which a publication is not".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
                equals("readOnly", &["true"]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 0,
        },
        Delivery {
            case: "a data selector narrowed to writes, which a publication is".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
                equals("readOnly", &["false"]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "a data selector naming the publication".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("eventName", &[PUT_EVENTS_EVENT_NAME]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 1,
        },
        Delivery {
            case: "a data selector naming a control-plane operation".to_string(),
            selectors: Some(advanced(vec![
                equals("eventCategory", &[DATA_CATEGORY]),
                equals("eventName", &[CONTROL_PLANE_EVENT_NAME]),
            ])),
            call: Call::Publish(vec![entry(Some(SUBJECT_BUS))]),
            delivered: 0,
        },
        Delivery {
            case: "a control-plane read of the same bus".to_string(),
            selectors: Some(published_bus_selector()),
            call: Call::Read(SUBJECT_BUS),
            delivered: 0,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        // One trail per case, each with a key prefix of its own, removed once the case has
        // been read — so what one case delivered is never read as another's.
        let trail = format!("case-{index}-trail");
        let key_prefix = format!("case-{index}");
        let trail_arn = logging_trail(
            &router,
            &case.case,
            &trail,
            Some(&key_prefix),
            case.selectors.as_ref(),
        )
        .await;
        match &case.call {
            Call::Publish(entries) => {
                let answered =
                    served_events(&router, &case.case, "PutEvents", &json!({ "Entries": entries }))
                        .await;
                assert_eq!(
                    answered.get("FailedEntryCount"),
                    Some(&json!(0)),
                    "case {:?}: every entry must be ingested, got {answered}",
                    case.case
                );
            }
            Call::Read(bus) => {
                served_events(
                    &router,
                    &case.case,
                    CONTROL_PLANE_EVENT_NAME,
                    &json!({ "Name": bus }),
                )
                .await;
            }
        }

        let delivered = keys_under(&router, &case.case, &delivery_prefix(Some(&key_prefix))).await;
        assert_eq!(
            delivered.len(),
            case.delivered,
            "case {:?}: expected {} delivered log file(s), got {delivered:?}",
            case.case,
            case.delivered
        );
        for key in &delivered {
            assert_log_file_key(&case.case, key, Some(&key_prefix));
        }
        remove_trail(&router, &case.case, &trail_arn).await;
    }
}

/// RULE: the selectors a trail carries decide every LATER call, so a selector applied to a
/// trail that is ALREADY logging takes effect for the next publication, and one re-applied
/// over another bus's moves what the trail logs with it.
///
/// This is the rule from the other side: a trail "processes and logs the event" when "the
/// event matches any event selector", which is a test made per call against the selectors in
/// force at that moment — never against the set a trail happened to carry when it started.
#[tokio::test]
async fn a_selector_applied_while_the_trail_logs_decides_the_next_publication() {
    let router = router();
    log_bucket(&router).await;
    let subject = event_bus(&router, SUBJECT_BUS).await;
    let sibling = event_bus(&router, SIBLING_BUS).await;
    let case = "a selector re-applied while the trail is logging";
    let key_prefix = "reconfigured-while-logging";
    // Started with a selector naming the SIBLING bus, so what the trail logs has to move
    // before the subject's publications are delivered at all.
    let trail_arn = logging_trail(
        &router,
        case,
        "reconfigured-trail",
        Some(key_prefix),
        Some(&advanced(vec![
            equals("eventCategory", &[DATA_CATEGORY]),
            equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
            equals("resources.ARN", &[&sibling]),
        ])),
    )
    .await;

    // The subject's publication is admitted by no selector this trail carries yet.
    served_events(
        &router,
        case,
        "PutEvents",
        &json!({ "Entries": [entry(Some(SUBJECT_BUS))] }),
    )
    .await;
    let delivered = keys_under(&router, case, &delivery_prefix(Some(key_prefix))).await;
    assert!(
        delivered.is_empty(),
        "case {case:?}: a publication onto a bus no selector names must reach the bucket \
         nowhere, got {delivered:?}"
    );

    // The selector now names the SUBJECT bus, on the very trail that is already logging.
    let reconfigured = advanced(vec![
        equals("eventCategory", &[DATA_CATEGORY]),
        equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
        equals("resources.ARN", &[&subject]),
    ]);
    let mut body = json!({ "TrailName": trail_arn });
    for (member, value) in reconfigured
        .as_object()
        .expect("the reconfigured selectors are a document")
    {
        body[member] = value.clone();
    }
    cloudtrail(&router, case, "PutEventSelectors", &body).await;

    // The next publication onto the subject is delivered, and the sibling's is not.
    served_events(
        &router,
        case,
        "PutEvents",
        &json!({ "Entries": [entry(Some(SUBJECT_BUS))] }),
    )
    .await;
    served_events(
        &router,
        case,
        "PutEvents",
        &json!({ "Entries": [entry(Some(SIBLING_BUS))] }),
    )
    .await;
    let mut delivered: Vec<String> = Vec::new();
    for _ in 0..LOOKS {
        delivered = keys_under(&router, case, &delivery_prefix(Some(key_prefix))).await;
        if !delivered.is_empty() {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the one publication the re-applied selector names, got \
         {delivered:?}"
    );
    assert_log_file_key(case, &delivered[0], Some(key_prefix));
    remove_trail(&router, case, &trail_arn).await;
}

/// RULE: a publication reaches the trail's bucket and NO event history — "data events are not
/// logged by default when you create a trail", and a lookup serves management and Insights
/// events — while the control-plane calls of the same account stay in that history.
///
/// Served on a MULTI-THREADED runtime, as the emulator's own entrypoint runs: the record of a
/// call is handed from the operation that served it to the layer that delivers it, so a
/// hand-over that only holds while one thread drives everything would pass the suite above and
/// fail the moment a second worker exists. The trail here carries NO key prefix either, so its
/// files land at the bucket's root under the documented layout.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_publication_is_delivered_as_a_data_event_and_never_into_event_history() {
    let router = router();
    log_bucket(&router).await;
    let subject = event_bus(&router, SUBJECT_BUS).await;
    let case = "a trail logging the publications onto one bus";
    logging_trail(
        &router,
        case,
        "event-history-trail",
        None,
        Some(&advanced(vec![
            equals("eventCategory", &[DATA_CATEGORY]),
            equals("resources.type", &[EVENT_BUS_RESOURCE_TYPE]),
            equals("resources.ARN", &[&subject]),
        ])),
    )
    .await;

    served_events(
        &router,
        case,
        "PutEvents",
        &json!({ "Entries": [entry(Some(SUBJECT_BUS))] }),
    )
    .await;

    // Looked for until it is there: the delivery is made while the call is served, so one look
    // is normally enough — the loop is what keeps a loaded host waiting rather than failing.
    let mut delivered: Vec<String> = Vec::new();
    for _ in 0..LOOKS {
        delivered = keys_under(&router, case, &delivery_prefix(None)).await;
        if !delivered.is_empty() {
            break;
        }
        tokio::time::sleep(LOOK).await;
    }
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the publication's one log file, got {delivered:?}"
    );
    assert_log_file_key(case, &delivered[0], None);

    let looked_up = cloudtrail(&router, case, "LookupEvents", &json!({})).await;
    let names: Vec<String> = looked_up["Events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["EventName"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !names.contains(&PUT_EVENTS_EVENT_NAME.to_string()),
        "case {case:?}: no data event may reach event history, got {names:?}"
    );
    assert!(
        names.contains(&"CreateTrail".to_string()),
        "case {case:?}: the account's management calls stay in event history, got {names:?}"
    );
}
