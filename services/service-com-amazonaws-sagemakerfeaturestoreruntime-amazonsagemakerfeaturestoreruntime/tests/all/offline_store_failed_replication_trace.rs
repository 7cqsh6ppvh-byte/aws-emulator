// SPDX-License-Identifier: CC0-1.0

//! What becomes of an offline-store delivery this data plane CANNOT make.
//!
//! RULE: a replication into a feature group's offline store that is not made leaves a trace
//! naming the feature group and the reason, whichever of its failures arose — the location
//! that names no Amazon S3 location, the row that cannot be laid out as an object, or the
//! write Amazon S3 refuses. The ingesting client is never told: "In both cases, Feature
//! Store appends the deleted record marker to the OfflineStore" (`DeleteRecord`) and the
//! whole-record writes replicate the record they accept, but the delivery is the service's
//! own asynchronous work, so every one of these calls still answers 200 and nothing is
//! written. The trace is therefore the only record a failed delivery leaves, and it exists
//! for each of the three failures and for every operation that replicates.
//!
//! Each case drives one wire operation of this data plane against a feature group the shared
//! feature-group directory holds — the directory `CreateFeatureGroup` registers a group in,
//! and the one this plane resolves names against — with the offline location the case needs,
//! and reads back BOTH what the client was told and what the emulator logged. The objects
//! are read through Amazon S3's own wire, mounted beside this plane on one shared engine.
//!
//! The row that cannot be laid out is reached through a DELETION, because the three column
//! names Feature Store adds to every offline record are refused on every posted record
//! before it is read (`crate::state::reserved_feature_posted`), while a delete marker's
//! columns are the feature group's OWN record-identifier and event-time features: a group
//! declaring one of the three there is the one way a row reaching the writer collides.

use std::sync::Arc;
use std::time::SystemTime;

use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{json, Value};
use service_common::feature_store_groups::{FeatureGroupDirectory, FeatureGroupRecord};
use service_common::feature_store_offline_store::{resolved_output_s3_uri, OfflineStoreDelivery};
use smithy_server_runtime::{http, MultiServiceRouter};

use service_com_amazonaws_sagemakerfeaturestoreruntime_amazonsagemakerfeaturestoreruntime::EmulatedService;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The host the requests name; the emulator serves one endpoint for every service.
const HOST: &str = "s3.us-east-1.amazonaws.com";

/// The record-identifier feature a group declares unless the case needs another.
const IDENTIFIER_FEATURE: &str = "customer_id";

/// The event-time feature a group declares unless the case needs another.
const EVENT_TIME_FEATURE: &str = "event_time";

/// A feature carrying the record's payload, so one row is distinguishable from another.
const PAYLOAD_FEATURE: &str = "payload";

/// The record identifier every case writes or deletes.
const IDENTIFIER: &str = "C1";

/// The event time every case's record and deletion carries.
const EVENT_TIME: &str = "2026-06-01T00:00:00Z";

/// The message a delivery that was not made is traced under.
const FAILED_MESSAGE: &str = "the record could not be written to the offline store";

/// One wire operation of this data plane that replicates into the offline store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    /// `PutRecord`: the whole-record ingestion.
    Put,
    /// `DeleteRecord`: the deleted-record marker.
    Delete,
    /// `BatchWriteRecord`: one entry of a batch.
    Batch,
    /// `UpdateRecord`: the record as merged, appended to the same location.
    Update,
}

/// Where the case's feature group has its offline store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Location {
    /// A `ResolvedOutputS3Uri` that names no Amazon S3 location at all, so the delivery
    /// fails before anything is laid out.
    Unreadable(&'static str),
    /// The resolved output path under a bucket this run creates.
    Held,
    /// The resolved output path under a bucket that does not exist, so Amazon S3 refuses the
    /// write itself.
    Absent,
}

/// One case of the rule: the feature group it drives, the way its delivery fails, and what
/// the trace it leaves must name.
struct Case {
    /// How the case is named in a report.
    name: &'static str,
    /// The group's offline location.
    location: Location,
    /// The group's `RecordIdentifierFeatureName`.
    identifier_feature: &'static str,
    /// The group's `EventTimeFeatureName`.
    event_time_feature: &'static str,
    /// The operation driven over the wire.
    operation: Operation,
    /// The text the trace must carry, beside the feature group's own name.
    expected: &'static [&'static str],
}

/// This data plane and Amazon S3 on one shared engine, as the router mounts them.
struct Aws {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Aws {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { engine, router }
    }

    /// Register one feature group the way `CreateFeatureGroup` does: in the ONE shared
    /// feature-group directory this data plane resolves names against, with an OnlineStore
    /// and the offline delivery the case needs.
    fn register_group(
        &self,
        group: &str,
        identifier_feature: &str,
        event_time_feature: &str,
        resolved_output_uri: &str,
    ) {
        self.engine
            .state::<FeatureGroupDirectory>()
            .lock()
            .register(FeatureGroupRecord {
                name: group.to_owned(),
                arn: format!(
                    "arn:aws:sagemaker:{REGION}:{}:feature-group/{group}",
                    engine::emulator_account_id()
                ),
                record_identifier_feature_name: identifier_feature.to_owned(),
                event_time_feature_name: event_time_feature.to_owned(),
                // No `FeatureDefinitions` are recorded for this group: the rules this
                // suite asserts hold whatever schema it declares, so a posted record is
                // held against the two feature names above alone.
                feature_definitions: Vec::new(),
                online_store_enabled: true,
                offline_store: Some(OfflineStoreDelivery {
                    resolved_output_s3_uri: resolved_output_uri.to_owned(),
                    // No IAM is mounted here, so no permission is withheld: what is under
                    // test is what a delivery that cannot be made records, not who may make
                    // it, which `offline_store_replication.rs` pins.
                    role_arn: format!(
                        "arn:aws:iam::{}:role/offline-store",
                        engine::emulator_account_id()
                    ),
                }),
                default_ttl_seconds: None,
                creation_failed: false,
            });
    }

    /// One request to this data plane, answering its status and parsed body.
    async fn data_plane(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", HOST)
            .header("content-type", "application/json")
            .header("authorization", authorization("sagemaker"))
            .body(
                body.map(|value| bytes::Bytes::from(value.to_string()))
                    .unwrap_or_default(),
            )
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice::<Value>(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One path-style Amazon S3 request.
    async fn s3(&self, method: &str, path: &str) -> (u16, bytes::Bytes) {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{HOST}{path}"))
            .header("host", HOST)
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::new())
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let (parts, body) = response.into_parts();
        (parts.status.as_u16(), body)
    }

    /// `PUT /<bucket>` — Amazon S3's `CreateBucket`.
    async fn create_bucket(&self, case: &str, bucket: &str) {
        let (status, body) = self.s3("PUT", &format!("/{bucket}")).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: the bucket {bucket} must be created, got {status} {}",
            String::from_utf8_lossy(&body)
        );
    }

    /// Every key `bucket` holds, read through `ListObjectsV2`.
    async fn keys(&self, case: &str, bucket: &str) -> Vec<String> {
        let (status, body) = self.s3("GET", &format!("/{bucket}?list-type=2")).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: listing {bucket} must be served, got {status} {}",
            String::from_utf8_lossy(&body)
        );
        let document = String::from_utf8_lossy(&body).into_owned();
        let mut reader = Reader::from_str(&document);
        let mut keys = Vec::new();
        let mut element = String::new();
        loop {
            match reader
                .read_event()
                .unwrap_or_else(|error| panic!("the listing must be well-formed XML: {error}"))
            {
                Event::Start(start) => {
                    element = String::from_utf8_lossy(start.name().as_ref()).into_owned();
                }
                Event::Text(text) => {
                    if element == "Key" {
                        keys.push(text.xml10_content().unwrap_or_default().into_owned());
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        keys
    }

    /// Drive `operation` against `group`, and answer the status and body it served.
    ///
    /// Each one replicates into the offline store: the ingestion writes the record, the
    /// deletion appends the marker, the batch entry writes its own record and the update
    /// appends the record as merged. The update's record has to exist first, so it is put
    /// with `TargetStores` naming the OnlineStore alone — the one way to seed it without
    /// replicating that write too.
    async fn drive(&self, group: &str, operation: Operation) -> (u16, Value) {
        match operation {
            Operation::Put => {
                self.data_plane(
                    "PUT",
                    &format!("/FeatureGroup/{group}"),
                    Some(json!({ "Record": record("first") })),
                )
                .await
            }
            Operation::Delete => {
                self.data_plane(
                    "DELETE",
                    &format!(
                        "/FeatureGroup/{group}?RecordIdentifierValueAsString={IDENTIFIER}\
                         &EventTime={EVENT_TIME}"
                    ),
                    None,
                )
                .await
            }
            Operation::Batch => {
                self.data_plane(
                    "POST",
                    "/BatchWriteRecord",
                    Some(json!({
                        "Entries": [
                            { "FeatureGroupName": group, "Record": record("first") },
                        ],
                    })),
                )
                .await
            }
            Operation::Update => {
                let (status, answered) = self
                    .data_plane(
                        "PUT",
                        &format!("/FeatureGroup/{group}"),
                        Some(json!({
                            "Record": record("first"),
                            "TargetStores": ["OnlineStore"],
                        })),
                    )
                    .await;
                assert_eq!(
                    status, 200,
                    "the update's record must be seeded online, got {status} with {answered}"
                );
                self.data_plane(
                    "POST",
                    &format!("/FeatureGroup/{group}/Record"),
                    Some(json!({
                        "RecordIdentifierValueAsString": IDENTIFIER,
                        "Features": [
                            { "FeatureName": PAYLOAD_FEATURE, "ValueAsString": "updated" },
                        ],
                    })),
                )
                .await
            }
        }
    }
}

/// A SigV4 `Authorization` header whose credential scope names `service` — the routing key
/// the router claims a request by. Neither the key id nor the signature is a credential:
/// this harness turns request authentication off, so nothing here is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One record, as a whole-record write carries it.
fn record(payload: &str) -> Value {
    json!([
        { "FeatureName": IDENTIFIER_FEATURE, "ValueAsString": IDENTIFIER },
        { "FeatureName": EVENT_TIME_FEATURE, "ValueAsString": EVENT_TIME },
        { "FeatureName": PAYLOAD_FEATURE, "ValueAsString": payload },
    ])
}

/// The `ResolvedOutputS3Uri` the control plane records for a group whose configured `S3Uri`
/// is `bucket`'s root, read through the ONE reading of that path both planes share.
fn resolved_under(bucket: &str, group: &str) -> String {
    resolved_output_s3_uri(
        &format!("s3://{bucket}/offline"),
        engine::emulator_account_id(),
        REGION,
        group,
        SystemTime::UNIX_EPOCH,
    )
    .expect("the configured S3Uri names a location")
}

/// A `MakeWriter` appending every rendered log line into a shared buffer, so a test can read
/// back what the emulator traced.
#[derive(Clone)]
struct CaptureWriter(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The one global capture buffer every trace of this test binary is rendered into.
///
/// It must be GLOBAL rather than per-test: `tracing` caches a callsite's interest against
/// the global dispatcher, so a thread-local subscriber installed later would see nothing of
/// a callsite another test had already reached.
static CAPTURED: std::sync::OnceLock<Arc<std::sync::Mutex<Vec<u8>>>> = std::sync::OnceLock::new();

/// Install the capturing subscriber once, and hand back the shared buffer.
fn captured() -> Arc<std::sync::Mutex<Vec<u8>>> {
    Arc::clone(CAPTURED.get_or_init(|| {
        let buffer = Arc::new(std::sync::Mutex::new(Vec::new()));
        // Only this crate's own traces are captured, at the level the delivery reports on.
        let directive = format!("{}=debug", env!("CARGO_PKG_NAME").replace('-', "_"));
        let subscriber = tracing_subscriber::fmt()
            .with_writer(CaptureWriter(Arc::clone(&buffer)))
            .with_ansi(false)
            .with_env_filter(tracing_subscriber::EnvFilter::new(directive))
            .finish();
        // Ignored if another component of this binary already set one: either way a
        // subscriber is in force, which is what the callsite needs.
        let _ = tracing::subscriber::set_global_default(subscriber);
        buffer
    }))
}

/// Every captured line reporting a delivery of `group` that was not made.
fn failure_traces(buffer: &Arc<std::sync::Mutex<Vec<u8>>>, group: &str) -> Vec<String> {
    let text = String::from_utf8_lossy(
        &buffer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    )
    .into_owned();
    text.lines()
        .filter(|line| line.contains(FAILED_MESSAGE) && line.contains(group))
        .map(str::to_owned)
        .collect()
}

/// RULE: every replication into a feature group's offline store that is not made is traced
/// with the feature group and the reason — whichever of the three failures arose and
/// whichever operation replicated — while the client is answered 200 and nothing is written.
///
/// The rows differ along the failure (a location naming no Amazon S3 location, in two
/// spellings; a row whose column collides with one of the three columns Feature Store adds,
/// at either of the two features a delete marker takes from the group; a bucket Amazon S3
/// does not hold) and along the operation that replicates.
#[tokio::test]
async fn every_offline_delivery_that_is_not_made_is_traced() {
    let cases: [Case; 9] = [
        Case {
            name: "a deletion whose offline location is no URI at all",
            location: Location::Unreadable("offline-store/data"),
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Delete,
            expected: &["names no Amazon S3 location", "offline-store/data"],
        },
        Case {
            name: "a deletion whose offline location is an https host that is no Amazon S3 \
                   endpoint",
            location: Location::Unreadable("https://offline.example.com/data"),
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Delete,
            expected: &[
                "names no Amazon S3 location",
                "https://offline.example.com/data",
            ],
        },
        Case {
            name: "an ingestion whose offline location names no Amazon S3 location",
            location: Location::Unreadable("offline-store/data"),
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Put,
            expected: &["names no Amazon S3 location"],
        },
        Case {
            name: "a batch entry whose offline location names no Amazon S3 location",
            location: Location::Unreadable("offline-store/data"),
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Batch,
            expected: &["names no Amazon S3 location"],
        },
        Case {
            name: "an update whose offline location names no Amazon S3 location",
            location: Location::Unreadable("offline-store/data"),
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Update,
            expected: &["names no Amazon S3 location"],
        },
        Case {
            name: "a deletion whose marker column is named after the write time",
            location: Location::Held,
            // `write_time`, one of the three columns Feature Store adds to every offline
            // record (`service_common::feature_store_groups::RESERVED_FEATURE_NAMES`).
            identifier_feature: "write_time",
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Delete,
            expected: &["the name of a column Feature Store adds", "write_time"],
        },
        Case {
            name: "a deletion whose marker column is named after the delete marker",
            location: Location::Held,
            identifier_feature: IDENTIFIER_FEATURE,
            // `is_deleted`, from the same list of three.
            event_time_feature: "is_deleted",
            operation: Operation::Delete,
            expected: &["the name of a column Feature Store adds", "is_deleted"],
        },
        Case {
            name: "a deletion whose offline bucket Amazon S3 does not hold",
            location: Location::Absent,
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Delete,
            expected: &["NoSuchBucket"],
        },
        Case {
            name: "an ingestion whose offline bucket Amazon S3 does not hold",
            location: Location::Absent,
            identifier_feature: IDENTIFIER_FEATURE,
            event_time_feature: EVENT_TIME_FEATURE,
            operation: Operation::Put,
            expected: &["NoSuchBucket"],
        },
    ];

    let buffer = captured();

    for (index, case) in cases.iter().enumerate() {
        let name = case.name;
        let aws = Aws::new();
        let group = format!("failedgroup{index}");
        let bucket = format!("offline-store-{index}");
        let resolved = match case.location {
            Location::Unreadable(uri) => uri.to_owned(),
            Location::Held => {
                aws.create_bucket(name, &bucket).await;
                resolved_under(&bucket, &group)
            }
            Location::Absent => resolved_under(&bucket, &group),
        };
        aws.register_group(
            &group,
            case.identifier_feature,
            case.event_time_feature,
            &resolved,
        );

        let (status, answered) = aws.drive(&group, case.operation).await;
        assert_eq!(
            status, 200,
            "case {name:?}: the client is answered before the delivery is made, so {:?} must \
             serve HTTP 200, got {status} with {answered}",
            case.operation
        );

        let traced = failure_traces(&buffer, &group);
        assert!(
            !traced.is_empty(),
            "case {name:?}: expected the delivery that was not made to be traced naming \
             {group:?}, got no such line"
        );
        for fragment in case.expected {
            assert!(
                traced.iter().any(|line| line.contains(*fragment)),
                "case {name:?}: expected a trace naming {fragment:?}, got {traced:?}"
            );
        }

        // Nothing landed: a failed delivery writes no object at all, so a bucket that exists
        // is still empty.
        if case.location == Location::Held {
            let keys = aws.keys(name, &bucket).await;
            assert!(
                keys.is_empty(),
                "case {name:?}: expected no object written, got {keys:?}"
            );
        }
    }
}

/// RULE: a delivery that IS made is no failure — the object lands under the group's resolved
/// output path and no failure is traced for that group — so the trace above reports only
/// what was not written.
///
/// The rows differ along the operation that replicates, each the success counterpart of a
/// failing row above.
#[tokio::test]
async fn a_delivery_that_lands_is_traced_as_no_failure() {
    let rows: [(&str, Operation); 4] = [
        (
            "an ingestion into an offline store that takes it",
            Operation::Put,
        ),
        ("a deletion whose marker is appended", Operation::Delete),
        ("a batch entry that is replicated", Operation::Batch),
        ("an update appended as merged", Operation::Update),
    ];

    let buffer = captured();

    for (index, (case, operation)) in rows.iter().enumerate() {
        let aws = Aws::new();
        let group = format!("writtengroup{index}");
        let bucket = format!("offline-store-written-{index}");
        aws.create_bucket(case, &bucket).await;
        let resolved = resolved_under(&bucket, &group);
        aws.register_group(&group, IDENTIFIER_FEATURE, EVENT_TIME_FEATURE, &resolved);

        let (status, answered) = aws.drive(&group, *operation).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation:?} to be served, got {status} with {answered}"
        );

        let keys = aws.keys(case, &bucket).await;
        assert_eq!(
            keys.len(),
            1,
            "case {case:?}: expected the one replicated object under the resolved path, got \
             {keys:?}"
        );
        let traced = failure_traces(&buffer, &group);
        assert!(
            traced.is_empty(),
            "case {case:?}: expected no failure traced for a delivery that landed, got \
             {traced:?}"
        );
    }
}
