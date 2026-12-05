// SPDX-License-Identifier: CC0-1.0

//! Every state-changing operation of this service leaves ONE structured record
//! on the emulator's audit target, naming the operation, the resource, the
//! identity the request presented and how the call ended — and nothing the
//! caller supplied.
//!
//! The capture is this binary's global `tracing` subscriber, so sibling suites
//! running in parallel write into it too; every assertion here filters on the
//! access key id THIS suite signs with, which is what lets it demand an exact
//! record count per call.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_partnercentralanalytics_partnercentralanalytics as pca;

/// The target `state::AUDIT_TARGET` names, written here as a literal so the
/// assertions pin the record a log sink sees rather than whatever the constant
/// happens to hold.
const AUDIT_TARGET: &str = "emulator::audit";

/// The access key ids this suite signs with: one per test, so each test's
/// records are identifiable among those every other test of this binary writes
/// in parallel into the same capture.
const WRITES_AKID: &str = "AKIDAUDITWRITES";
const READS_AKID: &str = "AKIDAUDITREADS";

/// The Region this suite signs for, which every record must carry.
const REGION: &str = "ca-central-1";

/// The records captured so far, in order.
#[derive(Clone, Default)]
struct CapturedRecords {
    all: Arc<Mutex<Vec<String>>>,
}

impl CapturedRecords {
    fn all(&self) -> Vec<String> {
        self.all
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// Renders an event's fields as ` name=value` onto one line.
struct RecordLine(String);

impl tracing::field::Visit for RecordLine {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let _ = write!(self.0, " {}={value:?}", field.name());
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        let _ = write!(self.0, " {}={value}", field.name());
    }
}

impl tracing::Subscriber for CapturedRecords {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::INFO
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        // The service emits events, never spans; an id is still required by the trait.
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = RecordLine(format!("{} ", event.metadata().target()));
        event.record(&mut line);
        self.all
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(line.0);
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// The capture, installed ONCE as this test binary's global `tracing`
/// subscriber.
///
/// Global rather than scoped on purpose: `tracing` caches per callsite whether
/// any subscriber is interested, the cache is process-wide, and sibling tests
/// run in parallel on other threads — so a thread-local subscriber is raced
/// away as soon as another thread re-evaluates a handler's callsite with no
/// subscriber of its own.
static AUDIT_CAPTURE: OnceLock<CapturedRecords> = OnceLock::new();

fn audit_capture() -> &'static CapturedRecords {
    AUDIT_CAPTURE.get_or_init(|| {
        let captured = CapturedRecords::default();
        // Another suite of this binary may already have installed one; either
        // way this suite reads through the handle it holds.
        let _ = tracing::subscriber::set_global_default(captured.clone());
        captured
    })
}

/// Every record `akid`'s calls produced for `operation`.
fn records_for(captured: &[String], operation: &str, akid: &str) -> Vec<String> {
    captured
        .iter()
        .filter(|record| {
            record.starts_with(&format!("{AUDIT_TARGET} "))
                && record.contains(&format!("operation={operation}"))
                && record.contains(&format!("access_key_id={akid}"))
        })
        .cloned()
        .collect()
}

/// One emulator whose requests `akid` signs.
struct Emulator {
    router: MultiServiceRouter,
    akid: String,
}

impl Emulator {
    fn new(akid: &str) -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(pca::EmulatedService::new(engine));
        Self {
            router,
            akid: akid.to_string(),
        }
    }

    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/20260101/{REGION}/partnercentral/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef",
            self.akid
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("http://localhost/{operation}"))
            .header("content-type", "application/json")
            .header("authorization", authorization)
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        (status, parsed)
    }
}

/// A create request for `dataset`, with a destination of its own.
fn create_request(dataset: &str, bucket: &str) -> Value {
    json!({
        "catalog": "AWS",
        "datasetName": dataset,
        "deliveryMethod": "S3",
        "s3Arn": format!("arn:aws:s3:::{bucket}"),
        "kmsKeyArn": "arn:aws:kms:us-east-1:123456789012:key/abcd-1234",
    })
}

/// RULE: a state-changing call leaves exactly one record per call, carrying the
/// operation, the resource, the signing Region, the presented access key id and
/// the outcome — and no value the caller supplied beyond those identifiers.
///
/// A table over the operations and the outcomes each one can report.
#[tokio::test]
async fn every_state_change_emits_one_structured_audit_record() {
    let captured = audit_capture();

    // Harness self-test, so a missing record below can never be mistaken for a
    // capture that receives nothing.
    tracing::info!(
        target: AUDIT_TARGET,
        operation = "Probe",
        access_key_id = WRITES_AKID,
        "probe",
    );
    let probe = records_for(&captured.all(), "Probe", WRITES_AKID);
    assert_eq!(
        probe.len(),
        1,
        "case subscriber-self-test: the capture must receive events, got {probe:?}"
    );

    let emulator = Emulator::new(WRITES_AKID);
    let secret_tag_value = "do-not-log-this-value";

    // 1. A create that succeeds.
    let (status, created) = emulator
        .call(
            "CreateDataSubscription",
            &json!({
                "catalog": "AWS",
                "datasetName": "PartnerOpportunities",
                "deliveryMethod": "S3",
                "s3Arn": "arn:aws:s3:::audited-bucket",
                "kmsKeyArn": "arn:aws:kms:us-east-1:123456789012:key/abcd-1234",
                "clientToken": "tok-audit",
                "tags": {"team": secret_tag_value},
            }),
        )
        .await;
    assert_eq!(status, 200, "the create must succeed, got {created}");
    let arn = created
        .get("dataSubscriptionIdentifier")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("dataSubscriptionIdentifier missing from {created}"))
        .to_string();

    // 2. The same token again: an idempotent replay, not a second subscription.
    let (replayed, _) = emulator
        .call(
            "CreateDataSubscription",
            &json!({
                "catalog": "AWS",
                "datasetName": "PartnerOpportunities",
                "deliveryMethod": "S3",
                "s3Arn": "arn:aws:s3:::audited-bucket",
                "kmsKeyArn": "arn:aws:kms:us-east-1:123456789012:key/abcd-1234",
                "clientToken": "tok-audit",
                "tags": {"team": secret_tag_value},
            }),
        )
        .await;
    assert_eq!(replayed, 200, "the replayed create must succeed");

    // 3. A create whose tags use the reserved prefix: refused.
    let (refused, _) = emulator
        .call(
            "CreateDataSubscription",
            &json!({
                "catalog": "AWS",
                "datasetName": "Reserved",
                "deliveryMethod": "S3",
                "s3Arn": "arn:aws:s3:::audited-bucket-2",
                "kmsKeyArn": "arn:aws:kms:us-east-1:123456789012:key/abcd-1234",
                "tags": {"aws:createdBy": secret_tag_value},
            }),
        )
        .await;
    assert_eq!(refused, 400, "a reserved tag key must be refused");

    // 4. A tag write, and 5. one on an identifier that names nothing.
    let (tagged, _) = emulator
        .call(
            "TagResource",
            &json!({"catalog": "AWS", "resourceArn": arn, "tags": {"env": "prod"}}),
        )
        .await;
    assert_eq!(tagged, 200, "the tag write must succeed");
    let absent_arn = "arn:aws:partnercentral::000000000000:catalog/AWS/ReportingData/Absent/\
         DataSubscription/ds-zzzzzzzzzzzzzzz";
    let (missing, _) = emulator
        .call(
            "TagResource",
            &json!({
                "catalog": "AWS",
                "resourceArn": absent_arn,
                "tags": {"env": "prod"},
            }),
        )
        .await;
    assert_eq!(missing, 404, "an unknown resource must be a 404");

    // 6. A delete, and 7. the same delete again.
    for expected in [200, 200] {
        let (status, _) = emulator
            .call(
                "DeleteDataSubscription",
                &json!({"catalog": "AWS", "dataSubscriptionIdentifier": arn}),
            )
            .await;
        assert_eq!(status, expected, "the delete must answer {expected}");
    }

    let all = captured.all();
    // One record per call, with the outcome each call must report.
    let cases: &[(&str, &[&str])] = &[
        (
            "CreateDataSubscription",
            &["created", "idempotent-replay", "reserved-tag-key"],
        ),
        ("TagResource", &["tagged", "not-found"]),
        ("DeleteDataSubscription", &["deleted", "already-deleted"]),
    ];
    for (operation, outcomes) in cases {
        let records = records_for(&all, operation, WRITES_AKID);
        assert_eq!(
            records.len(),
            outcomes.len(),
            "case {operation}: expected one record per call ({}), got {records:?}",
            outcomes.len()
        );
        for (record, outcome) in records.iter().zip(outcomes.iter()) {
            assert!(
                record.contains(&format!("outcome={outcome}")),
                "case {operation}/{outcome}: the record must report its outcome, got {record:?}"
            );
            assert!(
                record.contains(&format!("region={REGION}")),
                "case {operation}/{outcome}: the record must name the signing Region, got \
                 {record:?}"
            );
            assert!(
                record.contains("resource=") && record.contains("catalog/AWS/ReportingData/"),
                "case {operation}/{outcome}: the record must name the resource it is about, \
                 got {record:?}"
            );
        }
    }

    // A record carries identifiers only: nothing the caller put in a tag, and no
    // credential beyond the access key id, reaches the log.
    for record in records_for(&all, "CreateDataSubscription", WRITES_AKID)
        .into_iter()
        .chain(records_for(&all, "TagResource", WRITES_AKID))
        .chain(records_for(&all, "DeleteDataSubscription", WRITES_AKID))
    {
        for leaked in [secret_tag_value, "deadbeef", "Signature", "tok-audit"] {
            assert!(
                !record.contains(leaked),
                "an audit record must not carry {leaked:?}, got {record:?}"
            );
        }
    }
}

/// RULE: a reporting operation changes nothing, so it leaves no state-change
/// record behind.
#[tokio::test]
async fn a_read_emits_no_state_change_record() {
    let captured = audit_capture();
    let emulator = Emulator::new(READS_AKID);

    let (status, created) = emulator
        .call(
            "CreateDataSubscription",
            &create_request("Reads", "read-only-bucket"),
        )
        .await;
    assert_eq!(status, 200, "the create must succeed, got {created}");
    let arn = created
        .get("dataSubscriptionIdentifier")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("dataSubscriptionIdentifier missing from {created}"))
        .to_string();

    for (operation, request) in [
        (
            "GetDataSubscription",
            json!({"catalog": "AWS", "dataSubscriptionIdentifier": arn}),
        ),
        ("ListDataSubscriptions", json!({"catalog": "AWS"})),
        (
            "ListTagsForResource",
            json!({"catalog": "AWS", "resourceArn": arn}),
        ),
    ] {
        let (status, body) = emulator.call(operation, &request).await;
        assert_eq!(status, 200, "case {operation}: must succeed, got {body}");
        let records = records_for(&captured.all(), operation, READS_AKID);
        assert!(
            records.is_empty(),
            "case {operation}: a reporting operation must emit no state-change record, got \
             {records:?}"
        );
    }
}
