// SPDX-License-Identifier: CC0-1.0

//! The DELIVERY this service performs for every report definition it accepts, and the
//! `ReportStatus` every read of that definition then reports — driven over the awsJson1_1
//! wire with Amazon S3 beside this service on ONE engine, so the destination a delivery is
//! judged against and written into is the bucket that service's own API made.
//!
//! The rule under test: a report definition this service holds is owed a delivery of the
//! report into the destination the definition names, so a delivery falls due a span after
//! the call that accepts the definition and the report's `ReportStatus` then states the
//! instant of that delivery and the outcome the destination gave it — the modelled
//! `ERROR_NO_BUCKET` when the object store holds no such bucket, the modelled
//! `ERROR_PERMISSIONS` when it holds the bucket but its policy does not grant the delivery,
//! and the modelled `SUCCESS` once the report's manifest IS an object of that bucket. Until
//! the first delivery falls due the report has none recorded against it, so a read of it
//! states what `cur::state::StoredReport::delivery_status` computes for such a report — the
//! one statement of the read path's own rule, asserted by
//! `super::report_definition_lifecycle::assert_delivery_status`.
//!
//! The rows differ along what the rule generalises over: the destination the definition
//! names, the prefix the report is delivered under (none, one segment, several, and one
//! written with leading and trailing separators), the format and compression the report
//! carries, its time unit, and WHICH verdict the destination gives the delivery — never
//! along the identity of one bucket or the name of one report. The spans are crossed by
//! advancing the emulator's own clock, so nothing here waits for time to pass.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_costandusagereportservice_awsorigamiservicegatewayservice as cur;

use super::report_definition_lifecycle::is_report_timestamp;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The span after which a delivery this service owes falls due, read off the service's own
/// constant so the suite and the handler cannot drift apart about WHEN one happens.
const DELIVERY_INTERVAL: Duration = cur::state::DELIVERY_INTERVAL;

/// This service and Amazon S3 over ONE shared engine, plus the engine itself, so a test can
/// cross the span a delivery is owed after by advancing the emulator's clock rather than by
/// waiting for it.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature is not what is under test: the deliveries performed and the status
        // reported for them are.
        router.set_request_authentication(false);
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(cur::EmulatedService::new(Arc::clone(&engine)));
        // The emulator's clock is STOPPED for the whole case: a span a delivery is owed
        // after is then crossed only where a test crosses it, so nothing here depends on how
        // long the host takes between two calls.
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

    /// One request to the Amazon S3 front door, path-style.
    async fn s3(&self, method: &str, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let host = format!("s3.{REGION}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("authorization", authorization("s3"))
            .body(Bytes::copy_from_slice(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, response.into_body().as_ref().to_vec())
    }

    /// A bucket of this account carrying `policy`, or carrying none for `None`.
    async fn bucket_with(&self, case: &str, bucket: &str, policy: Option<&Value>) {
        let (status, body) = self.s3("PUT", &format!("/{bucket}"), &[]).await;
        assert_eq!(
            status,
            200,
            "case {case:?}: CreateBucket {bucket:?} must answer 200, got {status} with {:?}",
            String::from_utf8_lossy(&body)
        );
        if let Some(policy) = policy {
            self.put_bucket_policy(case, bucket, policy).await;
        }
    }

    /// `PUT /<bucket>?policy` — Amazon S3's `PutBucketPolicy`.
    async fn put_bucket_policy(&self, case: &str, bucket: &str, document: &Value) {
        let (status, body) = self
            .s3(
                "PUT",
                &format!("/{bucket}?policy"),
                document.to_string().as_bytes(),
            )
            .await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: PutBucketPolicy on {bucket:?} must be accepted, got {status} with \
             {:?}",
            String::from_utf8_lossy(&body)
        );
    }

    /// `GET /<bucket>/<key>` — what Amazon S3 serves at that key, and its status.
    async fn object(&self, bucket: &str, key: &str) -> (u16, Vec<u8>) {
        self.s3("GET", &format!("/{bucket}/{key}"), &[]).await
    }

    /// The definition the account holds under `report_name`, as this service reports it.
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

    /// The `ReportStatus` this service reports for `report_name`.
    async fn report_status(&self, case: &str, report_name: &str) -> Value {
        self.described_as(case, report_name)
            .await
            .get("ReportStatus")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Cross one delivery span on the emulator's own clock, so what the clock owes falls due
    /// without anything waiting for it.
    fn cross_the_delivery_span(&self) {
        service_common::clock::advance(&*self.engine, DELIVERY_INTERVAL)
            .expect("the shared in-memory engine holds a clock");
    }
}

/// A SigV4 `Authorization` header scoped to `service` in [`REGION`]: the credential scope is
/// how the router picks the service a request is for. Nothing here is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261117/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One statement of a bucket policy.
fn statement(principal: Value, actions: Value, resources: Value) -> Value {
    json!({
        "Effect": "Allow",
        "Principal": principal,
        "Action": actions,
        "Resource": resources,
    })
}

/// The delivery grant AWS publishes for a report destination bucket: the bucket's ACL and
/// policy readable, and the report's objects writable, by the delivery principal. Built from
/// this service's own published constants, so a row grants what the delivery really performs.
fn delivery_grant(bucket: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            statement(
                json!({ "Service": cur::state::DELIVERY_SERVICE_PRINCIPAL }),
                json!(cur::state::BUCKET_DELIVERY_ACTIONS),
                json!(format!("arn:aws:s3:::{bucket}")),
            ),
            statement(
                json!({ "Service": cur::state::DELIVERY_SERVICE_PRINCIPAL }),
                json!(cur::state::OBJECT_DELIVERY_ACTION),
                json!(format!("arn:aws:s3:::{bucket}/*")),
            ),
        ],
    })
}

/// A policy that grants the delivery NOTHING: it names this account's own principal and an
/// action no delivery performs, so the document is there to be read and decides against the
/// delivery.
fn grant_to_nobody(bucket: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [statement(
            json!({ "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()) }),
            json!("s3:GetObject"),
            json!(format!("arn:aws:s3:::{bucket}/*")),
        )],
    })
}

/// One row of the table: a destination and a report definition against it, differing along
/// what the delivery rule generalises over.
struct Row {
    case: &'static str,
    bucket: &'static str,
    prefix: &'static str,
    format: &'static str,
    compression: &'static str,
    time_unit: &'static str,
}

/// The rows every test of this suite spans: the prefix the report is delivered under (none,
/// one segment, several, and one written with separators around it), the format and
/// compression pair the report carries (each pair the Parquet-preference rule admits), the
/// time unit, and the spelling of the destination bucket's name.
const ROWS: &[Row] = &[
    Row {
        case: "a single prefix segment",
        bucket: "cur-delivery-bucket",
        prefix: "cur",
        format: "textORcsv",
        compression: "GZIP",
        time_unit: "DAILY",
    },
    Row {
        case: "no prefix at all",
        bucket: "cur-undelivered-bucket",
        prefix: "",
        format: "textORcsv",
        compression: "ZIP",
        time_unit: "HOURLY",
    },
    Row {
        case: "a nested prefix, a Parquet report",
        bucket: "cur.delivery-bucket",
        prefix: "teams/finance/cur",
        format: "Parquet",
        compression: "Parquet",
        time_unit: "MONTHLY",
    },
    Row {
        case: "a prefix written with separators around it",
        bucket: "cur-delivery.reports",
        prefix: "/reports/",
        format: "textORcsv",
        compression: "GZIP",
        time_unit: "MONTHLY",
    },
];

impl Row {
    /// The report name this row's definition is created under.
    fn report_name(&self) -> String {
        format!("delivery-report-{}", self.bucket)
    }

    /// This row's definition, with every required member filled.
    fn definition(&self) -> Value {
        json!({
            "ReportName": self.report_name(),
            "TimeUnit": self.time_unit,
            "Format": self.format,
            "Compression": self.compression,
            "AdditionalSchemaElements": ["RESOURCES"],
            "S3Bucket": self.bucket,
            "S3Prefix": self.prefix,
            "S3Region": REGION,
        })
    }

    /// The key a delivery of this row's report writes its manifest at:
    /// `<S3Prefix>/<ReportName>/<ReportName>-Manifest.json`, with the prefix's own
    /// separators normalised.
    fn manifest_key(&self) -> String {
        let name = self.report_name();
        match self.prefix.trim_matches('/') {
            "" => format!("{name}/{name}-Manifest.json"),
            prefix => format!("{prefix}/{name}/{name}-Manifest.json"),
        }
    }
}

/// The delivery-status dictionary of a report NO delivery has been recorded against.
fn never_delivered() -> Value {
    json!({ "lastDelivery": "", "lastStatus": "" })
}

/// Assert that `status` is the delivery-status dictionary reporting an outcome of
/// `last_status`: both of its keys, the instant in the form this service states a report
/// timestamp in, and that outcome.
fn assert_delivered(case: &str, status: &Value, last_status: &str) {
    let keys: Vec<&str> = status
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        keys,
        vec!["lastDelivery", "lastStatus"],
        "case {case:?}: expected the two-element delivery-status dictionary, got {status:?}"
    );
    assert!(
        is_report_timestamp(status["lastDelivery"].as_str().unwrap_or_default()),
        "case {case:?}: expected lastDelivery stated as yyyymmddThhmmssZ, got {status:?}"
    );
    assert_eq!(
        status["lastStatus"],
        json!(last_status),
        "case {case:?}: expected lastStatus {last_status:?}, got {status:?}"
    );
}

#[tokio::test]
async fn a_report_states_no_delivery_until_its_first_one_falls_due() {
    // The dictionary is there from the creation on and only its VALUES wait for the
    // delivery: every row reports both keys empty while the span the first delivery is owed
    // after has not been crossed, however often it is read.
    for row in ROWS {
        let emulator = Emulator::new();
        emulator
            .bucket_with(row.case, row.bucket, Some(&delivery_grant(row.bucket)))
            .await;
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );

        for read in 1..=3 {
            let case = format!("{} / read {read} before the span", row.case);
            assert_eq!(
                emulator.report_status(&case, &row.report_name()).await,
                never_delivered(),
                "case {case:?}: a report whose first delivery is not due states both keys empty"
            );
        }
        // Nothing has been delivered, so the destination holds no manifest either.
        let (status, body) = emulator.object(row.bucket, &row.manifest_key()).await;
        assert!(
            (400..500).contains(&status),
            "case {}: no manifest may exist before a delivery falls due, got {status} with \
             {:?}",
            row.case,
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn a_delivery_into_a_granted_destination_succeeds_and_leaves_its_manifest_there() {
    // The outcome the destination gives the delivery is SUCCESS only when the report's
    // manifest really IS an object of the bucket, so each row reads that object back
    // through Amazon S3's own API and checks it states the report it was delivered for.
    for row in ROWS {
        let emulator = Emulator::new();
        emulator
            .bucket_with(row.case, row.bucket, Some(&delivery_grant(row.bucket)))
            .await;
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );

        emulator.cross_the_delivery_span();
        let status = emulator.report_status(row.case, &row.report_name()).await;
        assert_delivered(row.case, &status, "SUCCESS");

        // The delivery's artifact is in the destination, at the key the definition's prefix
        // and the report's name put it at, and it states the report it is the manifest of.
        let (http_status, body) = emulator.object(row.bucket, &row.manifest_key()).await;
        assert_eq!(
            http_status,
            200,
            "case {}: the manifest of a delivered report must be in {:?} at {:?}, got \
             {http_status} with {:?}",
            row.case,
            row.bucket,
            row.manifest_key(),
            String::from_utf8_lossy(&body)
        );
        let manifest: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        assert_eq!(
            (
                manifest["reportName"].clone(),
                manifest["bucket"].clone(),
                manifest["account"].clone(),
                manifest["compression"].clone(),
            ),
            (
                json!(row.report_name()),
                json!(row.bucket),
                json!(engine::emulator_account_id()),
                json!(row.compression),
            ),
            "case {}: the manifest must state the report it was delivered for, got {manifest:?}",
            row.case
        );
        // A report covering no cost and usage line item is delivered as its manifest alone,
        // so the manifest lists no data file.
        assert_eq!(
            manifest["reportKeys"],
            json!([]),
            "case {}: expected a manifest listing no data file, got {manifest:?}",
            row.case
        );
        // The period the delivery covers is a calendar month: both ends are instants in the
        // form this service states a report timestamp in, each the first day of a month at
        // midnight, and the period runs forwards.
        let period = (
            manifest["billingPeriod"]["start"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            manifest["billingPeriod"]["end"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        for (end, instant) in [("start", &period.0), ("end", &period.1)] {
            assert!(
                is_report_timestamp(instant) && instant.ends_with("01T000000Z"),
                "case {}: expected the billing period's {end} at the first instant of a \
                 month, got {manifest:?}",
                row.case
            );
        }
        assert!(
            period.0 < period.1,
            "case {}: expected a billing period that runs forwards, got {manifest:?}",
            row.case
        );

        // A second read inside the same span reports the same delivery: a read performs
        // what the clock owed, it does not deliver again.
        assert_eq!(
            emulator.report_status(row.case, &row.report_name()).await,
            status,
            "case {}: the delivery status must not move between reads inside one span",
            row.case
        );
    }
}

#[tokio::test]
async fn a_definition_pointed_at_a_bucket_nothing_holds_reports_the_missing_destination() {
    // The create is served for a bucket this emulator's object store does not hold — there
    // is no policy to ground a refusal in — and it is the DELIVERY that finds the
    // destination missing, which is what the report's status then states. The row that
    // creates the bucket afterwards pins that the status is computed from the destination as
    // it is at each delivery, not settled once: the same definition then delivers.
    for row in ROWS {
        let emulator = Emulator::new();
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: a definition naming a bucket nothing holds is accepted, got {status} \
             with {body:?}",
            row.case
        );

        emulator.cross_the_delivery_span();
        let status = emulator.report_status(row.case, &row.report_name()).await;
        assert_delivered(row.case, &status, "ERROR_NO_BUCKET");

        // The destination appears, carrying the grant: the next delivery the schedule owes
        // is the one that succeeds, and nothing else about the definition changed.
        emulator
            .bucket_with(row.case, row.bucket, Some(&delivery_grant(row.bucket)))
            .await;
        emulator.cross_the_delivery_span();
        let status = emulator.report_status(row.case, &row.report_name()).await;
        assert_delivered(row.case, &status, "SUCCESS");
        let (http_status, body) = emulator.object(row.bucket, &row.manifest_key()).await;
        assert_eq!(
            http_status,
            200,
            "case {}: the delivery into the bucket that appeared must have left its \
             manifest, got {http_status} with {:?}",
            row.case,
            String::from_utf8_lossy(&body)
        );
    }
}

#[tokio::test]
async fn a_destination_whose_policy_stops_granting_the_delivery_reports_the_permission_failure()
{
    // The grant is read again at every delivery, so a bucket whose policy stops granting it
    // after the definition was accepted reports the permission failure — and goes back to
    // delivering as soon as the grant is back. Rows span the destinations of the table.
    for row in ROWS {
        let emulator = Emulator::new();
        emulator
            .bucket_with(row.case, row.bucket, Some(&delivery_grant(row.bucket)))
            .await;
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );
        emulator.cross_the_delivery_span();
        assert_delivered(
            row.case,
            &emulator.report_status(row.case, &row.report_name()).await,
            "SUCCESS",
        );

        emulator
            .put_bucket_policy(row.case, row.bucket, &grant_to_nobody(row.bucket))
            .await;
        emulator.cross_the_delivery_span();
        assert_delivered(
            row.case,
            &emulator.report_status(row.case, &row.report_name()).await,
            "ERROR_PERMISSIONS",
        );

        emulator
            .put_bucket_policy(row.case, row.bucket, &delivery_grant(row.bucket))
            .await;
        emulator.cross_the_delivery_span();
        assert_delivered(
            row.case,
            &emulator.report_status(row.case, &row.report_name()).await,
            "SUCCESS",
        );
    }
}

#[tokio::test]
async fn an_update_moves_the_report_onto_the_destination_the_next_delivery_is_judged_against() {
    // A definition's destination is what its deliveries are judged against, so an update
    // that moves the report onto another bucket moves the outcome its next delivery
    // reports. Rows span the pairs of destinations the table's rows make.
    for row in ROWS {
        let emulator = Emulator::new();
        emulator
            .bucket_with(row.case, row.bucket, Some(&delivery_grant(row.bucket)))
            .await;
        let (status, body) = emulator
            .call(
                "PutReportDefinition",
                &json!({ "ReportDefinition": row.definition() }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the definition must be accepted, got {status} with {body:?}",
            row.case
        );
        emulator.cross_the_delivery_span();
        assert_delivered(
            row.case,
            &emulator.report_status(row.case, &row.report_name()).await,
            "SUCCESS",
        );

        // Onto a bucket this emulator's object store does not hold: the update is served
        // (there is no policy to refuse it with) and the next delivery finds no destination.
        let mut moved = row.definition();
        moved["S3Bucket"] = json!(format!("{}-moved", row.bucket));
        let (status, body) = emulator
            .call(
                "ModifyReportDefinition",
                &json!({ "ReportName": row.report_name(), "ReportDefinition": moved }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {}: the update must be served, got {status} with {body:?}",
            row.case
        );
        emulator.cross_the_delivery_span();
        assert_delivered(
            row.case,
            &emulator.report_status(row.case, &row.report_name()).await,
            "ERROR_NO_BUCKET",
        );
    }
}
