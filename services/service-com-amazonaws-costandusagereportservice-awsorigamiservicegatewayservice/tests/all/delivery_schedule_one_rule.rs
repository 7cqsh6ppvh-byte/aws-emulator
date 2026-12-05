// SPDX-License-Identifier: CC0-1.0

//! The ONE schedule every delivery of a report follows, driven over the awsJson1_1 wire with
//! Amazon S3 beside this service on one engine.
//!
//! The rule under test: the next delivery of a report falls due one delivery span after the
//! instant that starts it — whichever instant that is, the call that ACCEPTS the definition
//! (`PutReportDefinition`, `ModifyReportDefinition`) or the DELIVERY that was just performed
//! (the one a read of the definition materialises). So a report's delivery status never moves
//! before that whole span has been crossed and moves as soon as it has, with no scheduling
//! path owing its next delivery sooner or later than another.
//!
//! The rows differ along what the rule generalises over: where in the span the read that must
//! see nothing new falls (a millisecond in, a third, a half, all but a millisecond), the
//! destination bucket's name, the prefix the report is delivered under, and the format,
//! compression and time unit the report carries. Every span is crossed by advancing the
//! emulator's own clock, so nothing here waits for time to pass and no outcome depends on how
//! fast the host runs.
//!
//! WHAT a delivery reports is not restated here — the outcomes a destination can give one are
//! `recorded_report_delivery.rs`'s subject. These rows use the two outcomes a bucket's mere
//! existence decides (no such bucket, and a bucket whose policy grants the delivery nothing),
//! so that a destination changing between two spans is observable in the status without any
//! instant being read off the wall clock.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_costandusagereportservice_awsorigamiservicegatewayservice as cur;

use cur::state::{
    ReportDelivery, DELIVERY_INTERVAL, LAST_STATUS_ERROR_NO_BUCKET, LAST_STATUS_ERROR_PERMISSIONS,
};

use super::report_definition_lifecycle::assert_delivery_status;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// This service and Amazon S3 over ONE shared engine, plus the engine itself, so a test can
/// cross the span a delivery is owed after by advancing the emulator's clock.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature is not what is under test: WHEN a delivery falls due is.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(cur::EmulatedService::new(Arc::clone(&engine)));
        // The emulator's clock is STOPPED for the whole case, so a span is crossed only where
        // a test crosses it.
        service_common::clock::stop(&*engine).expect("the shared in-memory engine holds a clock");
        Self { engine, router }
    }

    /// One call to this service on the awsJson1_1 wire.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("AWSOrigamiServiceGatewayService.{operation}"),
            )
            .header("authorization", authorization("cur"))
            .body(Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Make `bucket` in this account through Amazon S3's own API, carrying no policy — a
    /// destination that exists and grants the delivery nothing.
    async fn ungranted_bucket(&self, case: &str, bucket: &str) {
        let host = format!("s3.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("https://{host}/{bucket}"))
            .header("host", host)
            .header("authorization", authorization("s3"))
            .body(Bytes::new())
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        assert_eq!(
            status,
            200,
            "case {case:?}: CreateBucket {bucket:?} must answer 200, got {status} with {:?}",
            String::from_utf8_lossy(response.into_body().as_ref())
        );
    }

    /// The definition the account holds under `report_name`, as this service reports it —
    /// the read that also materialises whatever delivery the clock has made due.
    async fn described_as(&self, case: &str, report_name: &str) -> Value {
        let (status, body) = self.call("DescribeReportDefinitions", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeReportDefinitions must answer 200, got {status} with {body:?}"
        );
        body["ReportDefinitions"]
            .as_array()
            .expect("ReportDefinitions is a list")
            .iter()
            .find(|listed| listed["ReportName"].as_str() == Some(report_name))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the account must hold {report_name:?}"))
    }

    /// Advance the emulator's own clock by `span`, so whatever the clock owes by then falls
    /// due without anything waiting for it.
    fn advance(&self, span: Duration) {
        service_common::clock::advance(&*self.engine, span)
            .expect("the shared in-memory engine holds a clock");
    }
}

/// A SigV4 `Authorization` header scoped to `service` in [`REGION`]: the credential scope is
/// how the router picks the service a request is for. Nothing here is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261201/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One row: a report definition, and where in the delivery span the read that must still see
/// the previous state falls.
struct Row {
    case: &'static str,
    /// How much of the span is crossed before the read that must see no new delivery; the
    /// rest of it ([`Row::rest`]) is what then makes exactly one delivery due. Never zero and
    /// never the whole span, so every row leaves part of the span on each side of that read.
    part: Duration,
    bucket: &'static str,
    prefix: &'static str,
    format: &'static str,
    compression: &'static str,
    time_unit: &'static str,
}

/// The rows this suite spans.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a millisecond into the span, a single prefix segment",
            part: Duration::from_millis(1),
            bucket: "schedule-bucket-one",
            prefix: "cur",
            format: "textORcsv",
            compression: "GZIP",
            time_unit: "DAILY",
        },
        Row {
            case: "a third into the span, no prefix at all",
            part: DELIVERY_INTERVAL / 3,
            bucket: "schedule.bucket-two",
            prefix: "",
            format: "textORcsv",
            compression: "ZIP",
            time_unit: "HOURLY",
        },
        Row {
            case: "half into the span, a nested prefix and a Parquet report",
            part: DELIVERY_INTERVAL / 2,
            bucket: "schedule-bucket.three",
            prefix: "teams/finance/cur",
            format: "Parquet",
            compression: "Parquet",
            time_unit: "MONTHLY",
        },
        Row {
            case: "all but a millisecond into the span, a prefix written with separators",
            part: DELIVERY_INTERVAL - Duration::from_millis(1),
            bucket: "schedule-bucket-four",
            prefix: "/reports/",
            format: "textORcsv",
            compression: "GZIP",
            time_unit: "MONTHLY",
        },
    ]
}

impl Row {
    /// The report name this row's definition is created under.
    fn report_name(&self) -> String {
        format!("schedule-report-{}", self.bucket)
    }

    /// The rest of the span, after [`Row::part`] of it: crossing both makes exactly one
    /// delivery due, wherever the row splits the span.
    fn rest(&self) -> Duration {
        DELIVERY_INTERVAL - self.part
    }

    /// This row's definition, naming `bucket` as its destination, with every required member
    /// filled.
    fn definition(&self, bucket: &str) -> Value {
        json!({
            "ReportName": self.report_name(),
            "TimeUnit": self.time_unit,
            "Format": self.format,
            "Compression": self.compression,
            "AdditionalSchemaElements": ["RESOURCES"],
            "S3Bucket": bucket,
            "S3Prefix": self.prefix,
            "S3Region": REGION,
        })
    }
}

/// A recorded delivery that ended `status`, for [`assert_delivery_status`]: the instant a
/// delivery happened at is the service's own fact, so only its FORM is asserted there.
fn delivery_that_ended(status: &str) -> ReportDelivery {
    ReportDelivery {
        at: SystemTime::UNIX_EPOCH,
        status: status.to_string(),
    }
}

#[tokio::test]
async fn one_span_governs_the_delivery_an_accepting_call_owes() {
    // The span the call that ACCEPTS a definition starts, asserted for both such calls: a
    // read a part of the span in still states no delivery for a report whose first one is
    // owed, and an update restarts the span from the instant of the update, so the delivery
    // it owes is not due at the instant the previous schedule would have made one due.
    for row in rows() {
        let emulator = Emulator::new();
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition(row.bucket) }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );

        // The create's span: nothing is delivered inside it, and the delivery it owes is
        // performed as soon as the whole of it has been crossed. The destination is a bucket
        // the object store does not hold, which is the outcome that delivery reports.
        emulator.advance(row.part);
        let case = format!("{} / inside the span the create started", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            None,
        );
        emulator.advance(row.rest());
        let case = format!("{} / the delivery the create owed", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_NO_BUCKET)),
        );

        // The update's span: it starts at the update, PART of the span after that delivery,
        // so crossing the rest of the span reaches the instant the delivery's own schedule
        // pointed at and still owes nothing — the status may only move a full span after the
        // update itself.
        emulator.advance(row.part);
        let (status, body) = emulator
            .call(
                "ModifyReportDefinition",
                &json!({
                    "ReportName": row.report_name(),
                    "ReportDefinition": row.definition(row.bucket),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the update must be served, got {status} with {body:?}",
            row.case
        );
        // The destination appears once the update has been served, granting the delivery
        // nothing: the outcome the update's own delivery then reports, and nothing a read
        // before that delivery may state.
        emulator.ungranted_bucket(row.case, row.bucket).await;
        emulator.advance(row.rest());
        let case = format!("{} / inside the span the update started", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_NO_BUCKET)),
        );
        emulator.advance(row.part);
        let case = format!("{} / the delivery the update owed", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_PERMISSIONS)),
        );
    }
}

#[tokio::test]
async fn the_same_span_governs_the_delivery_that_follows_a_performed_one() {
    // The span a PERFORMED delivery starts, with no call accepting a definition in between:
    // the destination changes under the report through the object store alone, and the status
    // moves onto that change only once the whole span after the previous delivery has been
    // crossed — the same span, measured from the delivery rather than from a call.
    for row in rows() {
        let emulator = Emulator::new();
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition(row.bucket) }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );
        emulator.advance(DELIVERY_INTERVAL);
        let case = format!("{} / the delivery the create owed", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_NO_BUCKET)),
        );

        // The destination now exists, granting the delivery nothing: the next delivery is the
        // one that reports it, and it is owed a whole span after the delivery just performed.
        emulator.ungranted_bucket(row.case, row.bucket).await;
        emulator.advance(row.part);
        let case = format!("{} / inside the span the delivery started", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_NO_BUCKET)),
        );
        emulator.advance(row.rest());
        let case = format!("{} / the delivery after the performed one", row.case);
        assert_delivery_status(
            &case,
            &emulator.described_as(&case, &row.report_name()).await,
            Some(&delivery_that_ended(LAST_STATUS_ERROR_PERMISSIONS)),
        );
    }
}
