// SPDX-License-Identifier: CC0-1.0

//! What a trail that is ALREADY logging delivers once its event selectors are REPLACED.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, EventBridge serves the publications the trail
//! logs as data events, and the object store is where the log files land. Every call goes over
//! the wire the way a client makes it, and the bucket is created, policied, listed and READ
//! through Amazon S3's own API, so a delivered record counts only if the object store itself
//! answers with it.
//!
//! RULE: a trail's event selectors are evaluated PER CALL against the set in force when that
//! call is served — "when an event occurs in your account, CloudTrail evaluates the event
//! selectors or advanced event selectors in all trails. For each trail, if the event matches
//! any event selector, the trail processes and logs the event" (`PutEventSelectors`) — and
//! `PutEventSelectors` REPLACES that set wholesale ("if you apply AdvancedEventSelectors to a
//! trail, any existing EventSelectors are overwritten"). So a replacement applied to a logging
//! trail decides every LATER call and no earlier one: a resource the new set names is logged
//! from that point on, one it stops naming is logged no longer, and the calls served before
//! the replacement stay exactly as the set then in force left them.
//!
//! The cases span what the rule generalises over rather than the one replacement that
//! motivated it: whether the new set WIDENS, NARROWS, MOVES or drops the resource condition,
//! whether it changes the event CATEGORY the trail logs at all, and whether it changes nothing
//! — and each case publishes SEVERAL times on each side of the replacement, so a delivery that
//! happens once and then stops is not read as the rule holding.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{cloudtrail_bucket_policy, TARGET_PREFIX};

/// The Region every call below is signed for, which is the Region the trail is homed in and so
/// the Region its log files land under.
const REGION: &str = "us-east-1";

/// EventBridge's `X-Amz-Target` prefix (that service's model declares the service shape
/// `AWSEvents`) and its `sigv4Name`.
const EVENTS_TARGET_PREFIX: &str = "AWSEvents";
const EVENTS_SIGNING_NAME: &str = "events";

/// The `eventCategory` values a selector pins: the data events a publication is one of, and
/// the management events a trail logs by default.
const DATA_CATEGORY: &str = "Data";
const MANAGEMENT_CATEGORY: &str = "Management";

/// The resource type an event bus is named by in a delivered record's `resources` and in a
/// selector's `resources.type` field.
const EVENT_BUS_TYPE: &str = "AWS::Events::EventBus";

/// The operation a publication is recorded as.
const PUT_EVENTS: &str = "PutEvents";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// The first segment of a log-file key under the trail's own prefix, and the segment naming
/// the service whose files it holds.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";

/// The bucket every trail below delivers into.
const LOG_BUCKET: &str = "selector-replacement-logs";

/// The three custom buses the cases publish onto, and the three members an entry must carry.
const FIRST_BUS: &str = "selector-replacement-first";
const SECOND_BUS: &str = "selector-replacement-second";
const THIRD_BUS: &str = "selector-replacement-third";
const EVENT_SOURCE_NAME: &str = "com.example.orders";
const EVENT_DETAIL_TYPE: &str = "order placed";
const EVENT_DETAIL: &str = r#"{"orderId":"A-1"}"#;

/// CloudTrail, EventBridge and the object store over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope is still carried, because it is what names the Region and the caller.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudtrail_cloudtrail_20131101::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One `X-Amz-Target` RPC call signed for `signing_name` — its status and parsed body.
    async fn rpc(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("x-amz-target", target)
            .header("content-type", "application/x-amz-json-1.1")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/{signing_name}\
                     /aws4_request, SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
                ),
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, answered) = self
            .rpc("cloudtrail", &format!("{TARGET_PREFIX}{operation}"), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {status} with \
             {answered}"
        );
        answered
    }

    /// One EventBridge call that has to be served.
    async fn events(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, answered) = self
            .rpc(
                EVENTS_SIGNING_NAME,
                &format!("{EVENTS_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with \
             {answered}"
        );
        answered
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// Create the log bucket and attach the policy that lets CloudTrail deliver into it.
    async fn log_bucket(&self) {
        self.s3()
            .create_bucket()
            .bucket(LOG_BUCKET)
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {LOG_BUCKET} must succeed, got {error:?}"));
        self.s3()
            .put_bucket_policy()
            .bucket(LOG_BUCKET)
            .policy(cloudtrail_bucket_policy(LOG_BUCKET))
            .send()
            .await
            .unwrap_or_else(|error| panic!("policying {LOG_BUCKET} must succeed, got {error:?}"));
    }

    /// Every object key the log bucket holds under `prefix`, as Amazon S3 lists them.
    async fn keys_under(&self, prefix: &str) -> Vec<String> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(LOG_BUCKET)
            .prefix(prefix)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("listing {LOG_BUCKET}/{prefix} must succeed, got {error:?}")
            });
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        keys.sort();
        keys
    }

    /// The records one delivered log file holds, read through `GetObject` and gunzipped.
    async fn records(&self, key: &str) -> Vec<Value> {
        let object = self
            .s3()
            .get_object()
            .bucket(LOG_BUCKET)
            .key(key)
            .send()
            .await
            .unwrap_or_else(|error| panic!("reading {key} must succeed, got {error:?}"));
        let body = object
            .body
            .collect()
            .await
            .unwrap_or_else(|error| panic!("reading {key}'s body must succeed, got {error:?}"))
            .into_bytes();
        let mut document = String::new();
        flate2::read::GzDecoder::new(body.as_ref())
            .read_to_string(&mut document)
            .unwrap_or_else(|error| panic!("{key} must be a gzip stream, got {error}"));
        let parsed: Value = serde_json::from_str(&document)
            .unwrap_or_else(|error| panic!("{key} must gunzip to JSON, got {error}"));
        parsed
            .get(RECORDS_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_else(|| panic!("{key} must hold {RECORDS_MEMBER}, got {parsed}"))
    }

    /// Every record the trail delivered under `prefix`.
    async fn delivered(&self, prefix: &str) -> Vec<Value> {
        let mut delivered = Vec::new();
        for key in self.keys_under(prefix).await {
            delivered.extend(self.records(&key).await);
        }
        delivered
    }

    /// The buses the publications delivered under `prefix` were about, one entry per record,
    /// sorted — so a case asserts WHICH records arrived and HOW MANY of each.
    async fn delivered_buses(&self, prefix: &str) -> Vec<String> {
        let mut buses: Vec<String> = self
            .delivered(prefix)
            .await
            .iter()
            .filter(|record| record["eventName"] == json!(PUT_EVENTS))
            .flat_map(buses_named_by)
            .collect();
        buses.sort();
        buses
    }

    /// Create one custom event bus and answer the ARN EventBridge minted for it.
    async fn event_bus(&self, name: &str) -> String {
        self.events("setup", "CreateEventBus", &json!({"Name": name}))
            .await["EventBusArn"]
            .as_str()
            .unwrap_or_else(|| panic!("setup: CreateEventBus({name:?}) answers an EventBusArn"))
            .to_string()
    }

    /// Apply `selectors` to the trail `trail_arn` names and read them back, which is what a
    /// client does to confirm the configuration it asked for is the one the trail now carries.
    async fn apply_selectors(&self, case: &str, trail_arn: &str, selectors: &Value) {
        let applied = self
            .cloudtrail(
                case,
                "PutEventSelectors",
                &json!({"TrailName": trail_arn, "AdvancedEventSelectors": selectors}),
            )
            .await;
        assert_eq!(
            applied.get("AdvancedEventSelectors"),
            Some(selectors),
            "case {case:?}: expected the applied selectors echoed back, got {applied}"
        );
        let read = self
            .cloudtrail(case, "GetEventSelectors", &json!({"TrailName": trail_arn}))
            .await;
        assert_eq!(
            read.get("AdvancedEventSelectors"),
            Some(selectors),
            "case {case:?}: expected the applied selectors read back verbatim, got {read}"
        );
    }

    /// Point a trail at the log bucket under `key_prefix`, apply `selectors` to it and start it
    /// logging — the calls a client makes — and answer the trail's ARN.
    async fn logging_trail(
        &self,
        case: &str,
        trail: &str,
        key_prefix: &str,
        selectors: &Value,
    ) -> String {
        let created = self
            .cloudtrail(
                case,
                "CreateTrail",
                &json!({
                    "Name": trail,
                    "S3BucketName": LOG_BUCKET,
                    "S3KeyPrefix": key_prefix,
                    "IsMultiRegionTrail": false,
                    "IncludeGlobalServiceEvents": false,
                }),
            )
            .await;
        let trail_arn = created["TrailARN"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: CreateTrail answers a TrailARN, got {created}")
            })
            .to_string();
        self.apply_selectors(case, &trail_arn, selectors).await;
        self.cloudtrail(case, "StartLogging", &json!({"Name": trail_arn}))
            .await;
        let status = self
            .cloudtrail(case, "GetTrailStatus", &json!({"Name": trail_arn}))
            .await;
        assert_eq!(
            status.get("IsLogging"),
            Some(&json!(true)),
            "case {case:?}: expected the trail to report itself logging, got {status}"
        );
        trail_arn
    }

    /// Publish one event onto each bus `buses` names, one call per bus, in order.
    async fn publish_onto(&self, case: &str, buses: &[&str]) {
        for bus in buses {
            self.events(
                case,
                PUT_EVENTS,
                &json!({"Entries": [{
                    "Source": EVENT_SOURCE_NAME,
                    "DetailType": EVENT_DETAIL_TYPE,
                    "Detail": EVENT_DETAIL,
                    "EventBusName": bus,
                }]}),
            )
            .await;
        }
    }
}

/// The account every trail, bucket, bus and record below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The trail's whole delivery area under the key prefix it was created with.
fn delivery_prefix(key_prefix: &str) -> String {
    format!(
        "{key_prefix}/{LOG_FILE_ROOT_SEGMENT}/{}/{LOG_FILE_SERVICE_SEGMENT}/",
        account()
    )
}

/// One field selector stating `Equals` over `values`.
fn equals(field: &str, values: &[&str]) -> Value {
    json!({"Field": field, "Equals": values})
}

/// A data-event selector over the event-bus resource type, narrowed to the buses `bus_arns`
/// names — or over every bus of the type when it names none.
fn bus_selector(bus_arns: &[&str]) -> Value {
    let mut fields = vec![
        equals("eventCategory", &[DATA_CATEGORY]),
        equals("resources.type", &[EVENT_BUS_TYPE]),
    ];
    if !bus_arns.is_empty() {
        fields.push(equals("resources.ARN", bus_arns));
    }
    json!([{"Name": "the case's selector", "FieldSelectors": fields}])
}

/// A selector over the MANAGEMENT category, which admits no data event at all.
fn management_selector() -> Value {
    json!([{
        "Name": "the case's selector",
        "FieldSelectors": [equals("eventCategory", &[MANAGEMENT_CATEGORY])],
    }])
}

/// The buses a record names, by the ARN of each resource it carries of the event-bus type.
fn buses_named_by(record: &Value) -> Vec<String> {
    record["resources"]
        .as_array()
        .map(|resources| {
            resources
                .iter()
                .filter(|resource| resource["type"] == json!(EVENT_BUS_TYPE))
                .filter_map(|resource| resource["ARN"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The buses a row expects records for, sorted the way [`Emulator::delivered_buses`] answers.
fn expected(buses: &[&str]) -> Vec<String> {
    let mut expected: Vec<String> = buses.iter().map(ToString::to_string).collect();
    expected.sort();
    expected
}

/// One row of the replacement table: the set the trail starts with, what is published under it,
/// the set that REPLACES it, what is published after, and the records the trail must have
/// delivered at each of the two points.
struct Replacement {
    case: &'static str,
    initial: Value,
    published_before: Vec<&'static str>,
    replacement: Value,
    published_after: Vec<&'static str>,
    /// The buses the records delivered BEFORE the replacement are about.
    delivered_before: Vec<String>,
    /// The buses the records delivered after it are about — the ones from before included,
    /// because a delivered log file is not taken back.
    delivered_after: Vec<String>,
}

/// RULE: a trail's event selectors are evaluated per call against the set in force then, and
/// `PutEventSelectors` replaces that set wholesale — so a replacement applied to a trail that
/// is already logging decides every later call and no earlier one.
#[tokio::test]
async fn a_replaced_selector_decides_every_later_call_and_no_earlier_one() {
    let emulator = Emulator::new();
    emulator.log_bucket().await;
    let first = emulator.event_bus(FIRST_BUS).await;
    let second = emulator.event_bus(SECOND_BUS).await;
    // A third bus, for the row whose replacement drops the resource condition and so admits
    // every bus of the type rather than the ones it listed.
    let third = emulator.event_bus(THIRD_BUS).await;

    let rows: Vec<Replacement> = vec![
        Replacement {
            case: "widened by one more ARN",
            initial: bus_selector(&[&first]),
            published_before: vec![FIRST_BUS, SECOND_BUS],
            replacement: bus_selector(&[&first, &second]),
            published_after: vec![FIRST_BUS, SECOND_BUS, SECOND_BUS],
            delivered_before: expected(&[&first]),
            delivered_after: expected(&[&first, &first, &second, &second]),
        },
        Replacement {
            case: "narrowed to one of the two ARNs",
            initial: bus_selector(&[&first, &second]),
            published_before: vec![FIRST_BUS, SECOND_BUS],
            replacement: bus_selector(&[&first]),
            published_after: vec![FIRST_BUS, SECOND_BUS, SECOND_BUS],
            delivered_before: expected(&[&first, &second]),
            delivered_after: expected(&[&first, &second, &first]),
        },
        Replacement {
            case: "moved to another ARN",
            initial: bus_selector(&[&first]),
            published_before: vec![FIRST_BUS, SECOND_BUS],
            replacement: bus_selector(&[&second]),
            published_after: vec![FIRST_BUS, SECOND_BUS],
            delivered_before: expected(&[&first]),
            delivered_after: expected(&[&first, &second]),
        },
        Replacement {
            case: "widened to every bus of the type",
            initial: bus_selector(&[&first]),
            published_before: vec![SECOND_BUS],
            replacement: bus_selector(&[]),
            published_after: vec![FIRST_BUS, SECOND_BUS, THIRD_BUS],
            delivered_before: Vec::new(),
            delivered_after: expected(&[&first, &second, &third]),
        },
        Replacement {
            case: "replaced by a management-category selector",
            initial: bus_selector(&[&first]),
            published_before: vec![FIRST_BUS],
            replacement: management_selector(),
            published_after: vec![FIRST_BUS, FIRST_BUS],
            delivered_before: expected(&[&first]),
            delivered_after: expected(&[&first]),
        },
        Replacement {
            case: "re-applied unchanged",
            initial: bus_selector(&[&first]),
            published_before: vec![FIRST_BUS],
            replacement: bus_selector(&[&first]),
            published_after: vec![FIRST_BUS, FIRST_BUS],
            delivered_before: expected(&[&first]),
            delivered_after: expected(&[&first, &first, &first]),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // One trail per row, each under a key prefix of its own, stopped and removed once the
        // row has been read — so what one row delivered is never read as another's.
        let key_prefix = format!("row-{index}");
        let trail_arn = emulator
            .logging_trail(
                row.case,
                &format!("row-{index}-trail"),
                &key_prefix,
                &row.initial,
            )
            .await;

        emulator
            .publish_onto(row.case, &row.published_before)
            .await;
        let delivered = emulator.delivered_buses(&delivery_prefix(&key_prefix)).await;
        assert_eq!(
            delivered, row.delivered_before,
            "case {:?}: expected the records the set in force admits before the replacement \
             ({:?}), got {delivered:?}",
            row.case, row.delivered_before
        );

        emulator
            .apply_selectors(row.case, &trail_arn, &row.replacement)
            .await;
        emulator.publish_onto(row.case, &row.published_after).await;
        let delivered = emulator.delivered_buses(&delivery_prefix(&key_prefix)).await;
        assert_eq!(
            delivered, row.delivered_after,
            "case {:?}: expected the replacement to decide every later call ({:?}), got \
             {delivered:?}",
            row.case, row.delivered_after
        );

        emulator
            .cloudtrail(row.case, "StopLogging", &json!({"Name": trail_arn}))
            .await;
        emulator
            .cloudtrail(row.case, "DeleteTrail", &json!({"Name": trail_arn}))
            .await;
    }
}
