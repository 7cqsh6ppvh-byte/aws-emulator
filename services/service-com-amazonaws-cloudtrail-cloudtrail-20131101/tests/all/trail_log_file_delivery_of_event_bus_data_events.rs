// SPDX-License-Identifier: CC0-1.0

//! What a LOGGING trail delivers for the account's EventBridge PUBLICATIONS, and what each
//! delivered record says.
//!
//! Three services are mounted on ONE engine, because the behaviour spans them: CloudTrail
//! holds the trail and decides the delivery, EventBridge serves the publication, and the
//! object store is where the log files land. Every call goes over the wire the way a client
//! makes it, and the bucket is created, policied, listed and READ through Amazon S3's own API
//! over the same in-process callback a handler uses, so a delivered log file counts only if
//! the object store itself answers with it.
//!
//! RULE: a call on the CONTENTS of a resource is a CloudTrail DATA event of that resource,
//! delivered into the bucket of each trail whose event selectors admit it and of no other.
//! For EventBridge the call on a bus's contents is the PUBLICATION, and one call is one
//! record per BUS it published onto: a record carries the `Data` category with
//! `managementEvent` false, this service's `eventSource`, the operation as its `eventName`,
//! the write class of a publication, the ONE bus it is about by type and ARN, the entries
//! published onto that bus as its parameters with their own receipts as its response, and the
//! id the CALLER was answered under as its `requestID`. A trail scoped to one bus therefore
//! learns nothing of what the same call published onto another.
//!
//! The cases span what the rule generalises over rather than the one call that motivated it:
//! how the entry addressed its bus, how many entries and how many buses one call carried,
//! which bus a scoped selector names, and whether the published entry was ingested or failed
//! on its own row.

use std::io::Read;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::emulator::{cloudtrail_bucket_policy, TARGET_PREFIX};

/// The Region every call below is signed for, which is the Region the trail is homed in and
/// so the Region its log files land under.
const REGION: &str = "us-east-1";

/// EventBridge's `X-Amz-Target` prefix (that service's model declares the service shape
/// `AWSEvents`) and its `sigv4Name`.
const EVENTS_TARGET_PREFIX: &str = "AWSEvents";
const EVENTS_SIGNING_NAME: &str = "events";

/// The `eventSource` CloudTrail stamps on an EventBridge record
/// (`smithy_query(query="service_info")` on that service ->
/// `awsService.cloudTrailEventSource: events.amazonaws.com`).
const EVENTS_EVENT_SOURCE: &str = "events.amazonaws.com";

/// The `eventCategory` of a data event, and the `eventType` of an API call.
const DATA_CATEGORY: &str = "Data";
const API_CALL_EVENT_TYPE: &str = "AwsApiCall";

/// The resource type an event bus is named by in a record and in a selector's
/// `resources.type` field.
const EVENT_BUS_TYPE: &str = "AWS::Events::EventBus";

/// The operation a publication is recorded as.
const PUT_EVENTS: &str = "PutEvents";

/// The member a log file's document holds its records in.
const RECORDS_MEMBER: &str = "Records";

/// The first segment of a log-file key under the trail's own prefix, and the segment naming
/// the service whose files it holds.
const LOG_FILE_ROOT_SEGMENT: &str = "AWSLogs";
const LOG_FILE_SERVICE_SEGMENT: &str = "CloudTrail";

/// The header a response names the request it answers in, lowercased as HTTP compares it.
const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The buses the cases below publish onto, and the `Source`, `DetailType` and `Detail` every
/// published entry carries — the three members an entry must have.
const SUBJECT_BUS: &str = "event-bus-data-events-subject";
const SIBLING_BUS: &str = "event-bus-data-events-sibling";
const EVENT_SOURCE_NAME: &str = "com.example.orders";
const EVENT_DETAIL_TYPE: &str = "order placed";
const EVENT_DETAIL: &str = r#"{"orderId":"A-1"}"#;

/// One answer as its caller reads it: the parsed body and the id the response named its
/// request by.
struct Answered {
    body: Value,
    request_id: String,
}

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

    /// One `X-Amz-Target` RPC call signed for `signing_name` — its status, parsed body and the
    /// id it was answered under.
    async fn rpc(&self, signing_name: &str, target: &str, body: &Value) -> (u16, Answered) {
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
        let request_id = response
            .headers()
            .get(REQUEST_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (
            status,
            Answered {
                body: parsed,
                request_id,
            },
        )
    }

    /// One CloudTrail call that has to be served.
    async fn cloudtrail(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self
            .rpc("cloudtrail", &format!("{TARGET_PREFIX}{operation}"), body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CloudTrail {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// One EventBridge call that has to be served.
    async fn events(&self, case: &str, operation: &str, body: &Value) -> Answered {
        let (status, answered) = self
            .rpc(
                EVENTS_SIGNING_NAME,
                &format!("{EVENTS_TARGET_PREFIX}.{operation}"),
                body,
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from EventBridge {operation}, got {status} with {}",
            answered.body
        );
        answered
    }

    /// The Amazon S3 client, over the same in-process callback the delivery uses — built by
    /// the same shared constructor, so the test's transport is the delivery's by
    /// construction.
    fn s3(&self) -> aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// Create `bucket` and attach the policy that lets CloudTrail deliver into it.
    async fn log_bucket(&self, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {bucket} must succeed, got {error:?}"));
        self.s3()
            .put_bucket_policy()
            .bucket(bucket)
            .policy(cloudtrail_bucket_policy(bucket))
            .send()
            .await
            .unwrap_or_else(|error| panic!("policying {bucket} must succeed, got {error:?}"));
    }

    /// Every object key the bucket holds under `prefix`, as Amazon S3 lists them.
    async fn keys_under(&self, bucket: &str, prefix: &str) -> Vec<String> {
        let listed = self
            .s3()
            .list_objects_v2()
            .bucket(bucket)
            .prefix(prefix)
            .send()
            .await
            .unwrap_or_else(|error| panic!("listing {bucket}/{prefix} must succeed, got {error:?}"));
        let mut keys: Vec<String> = listed
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        keys.sort();
        keys
    }

    /// The records one delivered log file holds, read through `GetObject` and gunzipped.
    async fn records(&self, bucket: &str, key: &str) -> Vec<Value> {
        let object = self
            .s3()
            .get_object()
            .bucket(bucket)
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
    async fn delivered(&self, bucket: &str, prefix: &str) -> Vec<Value> {
        let mut delivered = Vec::new();
        for key in self.keys_under(bucket, prefix).await {
            delivered.extend(self.records(bucket, &key).await);
        }
        delivered
    }

    /// Create one custom event bus and answer the ARN EventBridge minted for it.
    async fn event_bus(&self, name: &str) -> String {
        self.events("setup", "CreateEventBus", &json!({"Name": name}))
            .await
            .body["EventBusArn"]
            .as_str()
            .unwrap_or_else(|| panic!("setup: CreateEventBus({name:?}) answers an EventBusArn"))
            .to_string()
    }

    /// Point a trail at `bucket` under `key_prefix`, apply `selectors` to it and start it
    /// logging — the calls a client makes — and answer the trail's ARN.
    async fn logging_trail(
        &self,
        case: &str,
        trail: &str,
        bucket: &str,
        key_prefix: &str,
        selectors: &Value,
    ) -> String {
        let created = self
            .cloudtrail(
                case,
                "CreateTrail",
                &json!({
                    "Name": trail,
                    "S3BucketName": bucket,
                    "S3KeyPrefix": key_prefix,
                    "IsMultiRegionTrail": false,
                    "IncludeGlobalServiceEvents": false,
                }),
            )
            .await;
        let trail_arn = created.body["TrailARN"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: CreateTrail answers a TrailARN, got {}",
                    created.body
                )
            })
            .to_string();
        let applied = self
            .cloudtrail(
                case,
                "PutEventSelectors",
                &json!({"TrailName": trail_arn, "AdvancedEventSelectors": selectors}),
            )
            .await;
        assert_eq!(
            applied.body.get("AdvancedEventSelectors"),
            Some(selectors),
            "case {case:?}: expected the applied selectors echoed back, got {}",
            applied.body
        );
        let read = self
            .cloudtrail(case, "GetEventSelectors", &json!({"TrailName": trail_arn}))
            .await;
        assert_eq!(
            read.body.get("AdvancedEventSelectors"),
            Some(selectors),
            "case {case:?}: expected the applied selectors read back verbatim, got {}",
            read.body
        );
        self.cloudtrail(case, "StartLogging", &json!({"Name": trail_arn}))
            .await;
        trail_arn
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

/// The selector a client installs to log the publications onto the bus `bus_arn` names.
fn bus_selector(bus_arn: &str) -> Value {
    json!([{
        "Name": "event-bus-data-events",
        "FieldSelectors": [
            equals("eventCategory", &[DATA_CATEGORY]),
            equals("resources.type", &[EVENT_BUS_TYPE]),
            equals("resources.ARN", &[bus_arn]),
        ],
    }])
}

/// One `PutEvents` entry onto the bus `bus` names — `None` for an entry naming no bus at all,
/// which publishes onto the account's default bus.
fn entry(bus: Option<&str>) -> Value {
    let mut entry = json!({
        "Source": EVENT_SOURCE_NAME,
        "DetailType": EVENT_DETAIL_TYPE,
        "Detail": EVENT_DETAIL,
    });
    if let Some(bus) = bus {
        entry["EventBusName"] = json!(bus);
    }
    entry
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

/// RULE: a publication is delivered as a DATA event of the bus it reached, and the record says
/// what the call was: the category, the source, the operation, the write class, the one bus by
/// type and ARN, the entries published onto it, their receipts, and the id the caller was
/// answered under.
#[tokio::test]
async fn a_publication_is_delivered_as_a_data_event_naming_the_bus_it_reached() {
    let emulator = Emulator::new();
    let bucket = "event-bus-data-event-record";
    emulator.log_bucket(bucket).await;
    let subject = emulator.event_bus(SUBJECT_BUS).await;
    let case = "a trail logging the publications onto one bus";
    emulator
        .logging_trail(case, "record-trail", bucket, "record", &bus_selector(&subject))
        .await;

    let published = emulator
        .events(case, PUT_EVENTS, &json!({"Entries": [entry(Some(SUBJECT_BUS))]}))
        .await;
    let event_id = published.body["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: PutEvents answers an EventId per entry, got {}",
                published.body
            )
        })
        .to_string();

    let delivered = emulator.delivered(bucket, &delivery_prefix("record")).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the publication's one record, got {delivered:?}"
    );
    let record = &delivered[0];
    for (member, expected) in [
        ("eventCategory", json!(DATA_CATEGORY)),
        ("managementEvent", json!(false)),
        ("eventSource", json!(EVENTS_EVENT_SOURCE)),
        ("eventName", json!(PUT_EVENTS)),
        ("eventType", json!(API_CALL_EVENT_TYPE)),
        ("awsRegion", json!(REGION)),
        ("readOnly", json!(false)),
        ("recipientAccountId", json!(account())),
        ("requestID", json!(published.request_id)),
    ] {
        assert_eq!(
            record.get(member),
            Some(&expected),
            "case {case:?}: expected {member} {expected}, got {record}"
        );
    }
    assert_eq!(
        buses_named_by(record),
        vec![subject.clone()],
        "case {case:?}: expected the record to name the bus it reached, got {record}"
    );
    assert_eq!(
        record["requestParameters"],
        json!({"entries": [{
            "source": EVENT_SOURCE_NAME,
            "detailType": EVENT_DETAIL_TYPE,
            "detail": EVENT_DETAIL,
            "eventBusName": SUBJECT_BUS,
        }]}),
        "case {case:?}: expected the published entry as the call's parameters, got {record}"
    );
    assert_eq!(
        record["responseElements"],
        json!({"failedEntryCount": 0, "entries": [{"eventId": event_id}]}),
        "case {case:?}: expected the receipt the caller was answered with, got {record}"
    );
    assert!(
        !published.request_id.is_empty(),
        "case {case:?}: a publication must name the request it was answered under"
    );
}

/// RULE: one call is one record per BUS it published onto, so a trail scoped to one bus is
/// delivered what was published onto that bus and learns nothing of the rest of the batch.
///
/// The cases differ along how the entry addressed its bus, along how many entries and how many
/// buses the call carried, and along which of the call's buses the trail's selector names.
#[tokio::test]
async fn a_batch_is_one_record_per_bus_and_a_scoped_trail_sees_only_its_own() {
    let emulator = Emulator::new();
    let bucket = "event-bus-data-event-batches";
    emulator.log_bucket(bucket).await;
    let subject = emulator.event_bus(SUBJECT_BUS).await;
    // Created so the entries that name it address a bus this account really holds; the cases
    // below name it by name, so its ARN is not needed here.
    let _sibling = emulator.event_bus(SIBLING_BUS).await;

    // (case, the entries one PutEvents call carries, the entries the subject's trail must be
    //  delivered a record for)
    let cases: Vec<(&str, Vec<Value>, Vec<Value>)> = vec![
        (
            "one entry naming the subject bus by name",
            vec![entry(Some(SUBJECT_BUS))],
            vec![entry(Some(SUBJECT_BUS))],
        ),
        (
            "one entry naming the subject bus by ARN",
            vec![entry(Some(&subject))],
            vec![entry(Some(&subject))],
        ),
        (
            "one entry naming the sibling bus",
            vec![entry(Some(SIBLING_BUS))],
            Vec::new(),
        ),
        (
            "one entry naming no bus at all",
            vec![entry(None)],
            Vec::new(),
        ),
        (
            "a batch over the subject and the sibling",
            vec![entry(Some(SIBLING_BUS)), entry(Some(SUBJECT_BUS))],
            vec![entry(Some(SUBJECT_BUS))],
        ),
        (
            "a batch of two entries onto the subject",
            vec![entry(Some(SUBJECT_BUS)), entry(Some(&subject))],
            vec![entry(Some(SUBJECT_BUS)), entry(Some(&subject))],
        ),
        (
            "a batch over three buses, one of them the subject",
            vec![
                entry(None),
                entry(Some(SUBJECT_BUS)),
                entry(Some(SIBLING_BUS)),
            ],
            vec![entry(Some(SUBJECT_BUS))],
        ),
    ];

    for (index, (case, entries, expected)) in cases.into_iter().enumerate() {
        // One trail per case, each under a key prefix of its own, stopped once the case has
        // been read — so what one case delivered is never read as another's.
        let key_prefix = format!("case-{index}");
        let trail_arn = emulator
            .logging_trail(
                case,
                &format!("case-{index}-trail"),
                bucket,
                &key_prefix,
                &bus_selector(&subject),
            )
            .await;
        emulator
            .events(case, PUT_EVENTS, &json!({"Entries": entries}))
            .await;

        let delivered = emulator.delivered(bucket, &delivery_prefix(&key_prefix)).await;
        let expected_records = usize::from(!expected.is_empty());
        assert_eq!(
            delivered.len(),
            expected_records,
            "case {case:?}: expected {expected_records} record(s) for the subject bus, got \
             {delivered:?}"
        );
        for record in &delivered {
            assert_eq!(
                buses_named_by(record),
                vec![subject.clone()],
                "case {case:?}: a record delivered to this trail names its bus alone, got \
                 {record}"
            );
            let recorded: Vec<Value> = record["requestParameters"]["entries"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                recorded.len(),
                expected.len(),
                "case {case:?}: expected the {} entries published onto the subject bus, got \
                 {record}",
                expected.len()
            );
            for (published, reported) in expected.iter().zip(&recorded) {
                assert_eq!(
                    reported["eventBusName"],
                    published["EventBusName"],
                    "case {case:?}: expected the bus the entry named, got {reported}"
                );
                assert_eq!(
                    reported["detail"],
                    published["Detail"],
                    "case {case:?}: expected the published document, got {reported}"
                );
            }
        }
        emulator
            .cloudtrail(case, "StopLogging", &json!({"Name": trail_arn}))
            .await;
    }
}

/// RULE: a publication the service refused ON ITS OWN ROW is recorded as much as one it
/// ingested: the record of the bus carries that entry's own code and sentence, because an
/// audit pipeline must tell a refused publication from one that never happened.
#[tokio::test]
async fn a_failed_entry_is_recorded_with_the_code_its_row_carried() {
    let emulator = Emulator::new();
    let bucket = "event-bus-data-event-failures";
    emulator.log_bucket(bucket).await;
    let subject = emulator.event_bus(SUBJECT_BUS).await;
    let case = "an entry refused on its own row";
    emulator
        .logging_trail(
            case,
            "failure-trail",
            bucket,
            "failure",
            &bus_selector(&subject),
        )
        .await;

    // An entry whose `Detail` is no JSON object names no publishable event, so EventBridge
    // fails THAT entry and still answers the call.
    let published = emulator
        .events(
            case,
            PUT_EVENTS,
            &json!({"Entries": [{
                "Source": EVENT_SOURCE_NAME,
                "DetailType": EVENT_DETAIL_TYPE,
                "Detail": "not a json object",
                "EventBusName": SUBJECT_BUS,
            }]}),
        )
        .await;
    assert_eq!(
        published.body["FailedEntryCount"],
        json!(1),
        "case {case:?}: expected the entry to fail on its own row, got {}",
        published.body
    );
    let row = published.body["Entries"][0].clone();

    let delivered = emulator.delivered(bucket, &delivery_prefix("failure")).await;
    assert_eq!(
        delivered.len(),
        1,
        "case {case:?}: expected the refused publication's one record, got {delivered:?}"
    );
    let record = &delivered[0];
    assert_eq!(
        buses_named_by(record),
        vec![subject],
        "case {case:?}: expected the record to name the bus the entry addressed, got {record}"
    );
    assert_eq!(
        record["responseElements"],
        json!({
            "failedEntryCount": 1,
            "entries": [{
                "errorCode": row["ErrorCode"],
                "errorMessage": row["ErrorMessage"],
            }],
        }),
        "case {case:?}: expected the row the caller was answered with, got {record}"
    );
}
