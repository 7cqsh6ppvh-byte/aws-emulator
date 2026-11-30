// SPDX-License-Identifier: CC0-1.0

//! A Resilience Hub metrics export WRITES the account's metrics into an Amazon S3
//! bucket, where a client lists and reads them.
//!
//! RULE: `StartMetricsExport` "initiates the export task of metrics"
//! (`smithy_query(query="operation",operation="StartMetricsExport")`), so the export
//! IS the write: the metrics this service holds at the call are stored as an object
//! in the destination bucket — the one `bucketName` names, and one of the service's
//! own for a request that names none ("(Optional) Specifies the name of the Amazon
//! Simple Storage Service bucket where the exported metrics will be stored") — and
//! `DescribeMetricsExport` reports that destination as the task's `exportLocation`
//! ("Specifies the name of the Amazon S3 bucket where the exported metrics is
//! stored"). Exporting takes time, so the start answers the non-terminal status and
//! the terminal one is what a read finds once the task has finished: `Success` for
//! an export the object store took, and `Failed` — with the reason in `errorMessage`
//! and no location at all — for a destination it would not take.
//!
//! The write goes through the in-process callback into this emulator's own object
//! store, so a single-service router has no Amazon S3 to write into: that is why
//! this suite lives here rather than in the service's own crate.
//!
//! The rows span what the rule generalises over: whether the request names a bucket
//! or leaves the destination to the service, which bucket it names, how many
//! assessed applications the store holds when the export runs (so the exported
//! document is read out of state rather than canned), and whether the destination
//! exists at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for — the Region the buckets are created in
/// and the one the export addresses the object store in.
const REGION: &str = "us-west-2";

/// The account id every ARN this emulator mints carries, and the one the service's
/// own export bucket is named for.
const ACCOUNT: &str = "000000000000";

/// The bucket this service exports into when the request names none, spelled out
/// here rather than taken from the service's own helper, so a change to it is a
/// failing assertion rather than a silently agreeing one.
fn service_managed_bucket() -> String {
    format!("aws-resilience-hub-metrics-{ACCOUNT}-{REGION}")
}

/// The header row of the exported document: one column per metric field the export
/// publishes, spelled out for the same reason.
const EXPORTED_HEADER: &str = "appArn,appName,appVersion,assessmentArn,assessmentName,\
                               assessmentStatus,complianceStatus,resiliencyScore,driftStatus";

/// The `AssessmentStatus` values an exported row may carry for an assessment that
/// was started during this suite: the non-terminal status it starts in and the
/// terminal one it reaches (`smithy_query query="shape" shape="AssessmentStatus"`).
const REACHABLE_ASSESSMENT_STATUSES: &[&str] = &["Pending", "InProgress", "Success"];

/// How long a case polls a metrics export before it concludes the task is stuck:
/// generous next to the span the service publishes for it, room for a slow machine
/// rather than a bound on how fast the host runs.
const POLL_BUDGET: Duration = Duration::from_secs(60);

/// How long a case waits between two reads of a task while it polls it.
const POLL_STEP: Duration = Duration::from_millis(50);

/// Resilience Hub and Amazon S3 over ONE shared engine, as `router/src/lib.rs`
/// mounts them — so the export's in-process callback reaches this very object store.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is not the subject here, so requests are unauthenticated; the
    // credential scope is still carried, because it is what names the Region and
    // routes the request.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_resiliencehub_awsresiliencehub::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header scoped to `signing_name` in [`REGION`], which is
/// what routes the request and what a service reads the caller's Region from.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=00"
    )
}

/// What a dispatched request answered.
struct Answer {
    status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype`; empty on a success.
    code: String,
    body: Value,
}

impl Answer {
    /// The body, asserting the call succeeded.
    fn ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?} {:?}",
            self.status, self.code, self.body
        );
        &self.body
    }

    /// The `message` the answer carried.
    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or_default().to_string()
    }
}

/// One Resilience Hub restJson1 call: `POST <path>` with a JSON body.
async fn resiliencehub(router: &MultiServiceRouter, path: &str, body: &Value) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://resiliencehub.{REGION}.amazonaws.com{path}"))
        .header("host", format!("resiliencehub.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("resiliencehub"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    Answer { status, code, body }
}

/// One raw request to the emulator's Amazon S3 front door: path-style, so the
/// bucket and key live in the URI.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &[u8]) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .header("content-type", "application/xml")
        .body(Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(response.into_body().as_ref()).to_string(),
    )
}

/// `PUT /<bucket>` with the location constraint a bucket outside `us-east-1`
/// carries.
async fn given_bucket(router: &MultiServiceRouter, bucket: &str) {
    let configuration = format!(
        "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
         <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
    );
    let (status, body) = s3(
        router,
        "PUT",
        &format!("/{bucket}"),
        configuration.as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the bucket {bucket:?} must be created, got {status} with {body:?}"
    );
}

/// Every key `bucket` holds under `prefix`, as `ListObjectsV2` reports them — the
/// call a client makes to find a finished export's objects.
async fn listed_keys(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let (status, body) = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        &[],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the destination bucket must be listable, got {status} with {body:?}"
    );
    body.split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split("</Key>").next())
        .map(str::to_string)
        .collect()
}

/// One assessed application: what the metrics of this account are ABOUT, and so
/// what an export of them has to carry.
struct AssessedApp {
    app_arn: String,
    name: String,
    assessment_arn: String,
}

/// Create an application, map a resource into its draft, publish it and assess the
/// release — the sequence that leaves one assessment in this service's state.
async fn given_an_assessed_app(router: &MultiServiceRouter, name: &str) -> AssessedApp {
    let objectives = json!({
        "Software": {"rtoInSecs": 60, "rpoInSecs": 60},
        "Hardware": {"rtoInSecs": 60, "rpoInSecs": 60},
        "AZ": {"rtoInSecs": 60, "rpoInSecs": 60},
    });
    let policy = resiliencehub(
        router,
        "/create-resiliency-policy",
        &json!({
            "policyName": format!("{name}-policy"),
            "tier": "Important",
            "policy": objectives,
        }),
    )
    .await;
    let policy_arn = policy.ok(name)["policy"]["policyArn"]
        .as_str()
        .expect("a minted policyArn")
        .to_string();

    let created = resiliencehub(
        router,
        "/create-app",
        &json!({"name": name, "policyArn": policy_arn}),
    )
    .await;
    let app_arn = created.ok(name)["app"]["appArn"]
        .as_str()
        .expect("a minted appArn")
        .to_string();

    resiliencehub(
        router,
        "/create-app-version-app-component",
        &json!({
            "appArn": app_arn,
            "id": "frontend",
            "name": "frontend",
            "type": "AWS::ResilienceHub::ComputeAppComponent",
        }),
    )
    .await
    .ok(name);
    resiliencehub(
        router,
        "/create-app-version-resource",
        &json!({
            "appArn": app_arn,
            "resourceName": format!("{name}-record"),
            "logicalResourceId": {"identifier": format!("{name}-record")},
            "physicalResourceId": format!("{name}-record"),
            // A resource class no owner in this emulator is asked about, so the
            // mapping stands on its own and this suite needs no resource of another
            // service to assess.
            "resourceType": "AWS::Route53::RecordSet",
            "appComponents": ["frontend"],
        }),
    )
    .await
    .ok(name);
    resiliencehub(router, "/publish-app-version", &json!({"appArn": app_arn}))
        .await
        .ok(name);

    let started = resiliencehub(
        router,
        "/start-app-assessment",
        &json!({
            "appArn": app_arn,
            "appVersion": "release",
            "assessmentName": format!("{name}-assessment"),
        }),
    )
    .await;
    let assessment_arn = started.ok(name)["assessment"]["assessmentArn"]
        .as_str()
        .expect("a minted assessmentArn")
        .to_string();

    AssessedApp {
        app_arn,
        name: name.to_string(),
        assessment_arn,
    }
}

/// Poll `DescribeMetricsExport` the way a client does until the task reports a
/// terminal status, and hand back the document that first reported it.
async fn poll_until_terminal(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let started = Instant::now();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let answer = resiliencehub(
            router,
            "/describe-metrics-export",
            &json!({"metricsExportId": id}),
        )
        .await;
        let document = answer.ok(case).clone();
        let reported = document["status"].as_str().unwrap_or_default().to_string();
        if ["Success", "Failed"].contains(&reported.as_str()) {
            return document;
        }
        if seen.last() != Some(&reported) {
            seen.push(reported);
        }
        assert!(
            started.elapsed() < POLL_BUDGET,
            "case {case:?}: a client polling the metrics export must read a terminal status \
             inside {POLL_BUDGET:?}, saw {seen:?}"
        );
        ::tokio::time::sleep(POLL_STEP).await;
    }
}

/// The exported document as a table: the header row and then one row per record,
/// each split on the separator. No field this export writes carries a separator or
/// a quote, so the split is the whole of the parse.
fn exported_table(document: &str) -> Vec<Vec<String>> {
    document
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.split(',').map(str::to_string).collect())
        .collect()
}

/// One row of the table: what the store holds when the export runs, and where the
/// export is pointed.
struct Row {
    case: &'static str,
    /// The applications to assess before this export, each adding a metric record.
    assess: &'static [&'static str],
    /// `bucketName`, as the start names it — `None` names none at all.
    bucket_name: Option<&'static str>,
    /// Whether the destination is created before the export runs.
    created: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one assessed application, into the bucket the request names",
            assess: &["metrics-app-one"],
            bucket_name: Some("resiliencehub-metrics-one"),
            created: true,
        },
        Row {
            case: "two more assessed applications, into another named bucket",
            assess: &["metrics-app-two", "metrics-app-three"],
            bucket_name: Some("rh-metrics-2"),
            created: true,
        },
        Row {
            case: "no bucket named: the service's own destination",
            assess: &["metrics-app-four"],
            bucket_name: None,
            created: false,
        },
        Row {
            case: "a bucket the object store does not hold",
            assess: &[],
            bucket_name: Some("resiliencehub-metrics-absent"),
            created: false,
        },
    ]
}

#[tokio::test]
async fn a_metrics_export_writes_the_metrics_this_service_holds_into_its_destination() {
    let router = emulator();
    // Every record the store holds, accumulated across the rows: an export carries
    // the metrics as they stand at ITS call, so each row expects one record more
    // than the row before it.
    let mut assessed: Vec<AssessedApp> = Vec::new();
    let mut minted: Vec<String> = Vec::new();

    for row in rows() {
        let case = row.case;
        if let Some(bucket) = row.bucket_name.filter(|_| row.created) {
            given_bucket(&router, bucket).await;
        }
        for name in row.assess {
            assessed.push(given_an_assessed_app(&router, name).await);
        }

        let mut start = json!({});
        if let Some(bucket) = row.bucket_name {
            start["bucketName"] = json!(bucket);
        }
        let accepted = resiliencehub(&router, "/start-metrics-export", &start).await;
        let accepted = accepted.ok(case).clone();
        let id = accepted["metricsExportId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !id.is_empty(),
            "case {case:?}: the start answers the task's metricsExportId, got {accepted:?}"
        );
        assert!(
            !minted.contains(&id),
            "case {case:?}: each task gets a handle of its own, got {id:?} after {minted:?}"
        );
        minted.push(id.clone());
        // Exporting takes time, so the call answers the status it STARTED the task
        // in, never a terminal one.
        assert_eq!(
            accepted["status"],
            json!("Pending"),
            "case {case:?}: the start answers the non-terminal status, got {accepted:?}"
        );

        let settled = poll_until_terminal(&router, case, &id).await;
        let destination = row
            .bucket_name
            .map_or_else(service_managed_bucket, str::to_string);

        if !row.created && row.bucket_name.is_some() {
            // A destination the object store would not take the export into: the
            // task ran and produced nothing, which is what its terminal `Failed`
            // and its `errorMessage` say — and it points nowhere.
            assert_eq!(
                settled["status"],
                json!("Failed"),
                "case {case:?}: an export the object store did not take reaches Failed, got \
                 {settled:?}"
            );
            assert!(
                settled["errorMessage"]
                    .as_str()
                    .is_some_and(|message| message.contains(&destination)),
                "case {case:?}: the failure names the bucket it is about ({destination:?}), got \
                 {settled:?}"
            );
            assert!(
                settled["exportLocation"].is_null(),
                "case {case:?}: an export that wrote nothing reports no location, got {settled:?}"
            );
            continue;
        }

        assert_eq!(
            settled["status"],
            json!("Success"),
            "case {case:?}: an export the object store took reaches Success, got {settled:?}"
        );
        assert!(
            settled["errorMessage"].is_null(),
            "case {case:?}: a task that produced an export reports no error, got {settled:?}"
        );
        assert_eq!(
            settled["metricsExportId"],
            json!(id),
            "case {case:?}: the read answers the handle it was asked about, got {settled:?}"
        );
        assert_eq!(
            settled["exportLocation"]["bucket"],
            json!(destination),
            "case {case:?}: the export location names the destination bucket, got {settled:?}"
        );
        let prefix = settled["exportLocation"]["prefix"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            prefix.contains(&id),
            "case {case:?}: the location's prefix addresses this task's own metrics, got \
             {settled:?}"
        );

        // What the client does next: list the prefix the task reported, and read the
        // metrics out of the object it finds there.
        let keys = listed_keys(&router, case, &destination, &prefix).await;
        assert!(
            !keys.is_empty(),
            "case {case:?}: the export leaves an object under {prefix:?}, got {keys:?}"
        );
        let mut records: Vec<Vec<String>> = Vec::new();
        for key in &keys {
            let (status, document) =
                s3(&router, "GET", &format!("/{destination}/{key}"), &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the exported object {key:?} must be readable, got {status} with \
                 {document:?}"
            );
            let table = exported_table(&document);
            assert_eq!(
                table.first().map(|header| header.join(",")),
                Some(EXPORTED_HEADER.to_string()),
                "case {case:?}: the exported document opens with the metric fields, got \
                 {document:?}"
            );
            records.extend(table.into_iter().skip(1));
        }

        assert_eq!(
            records.len(),
            assessed.len(),
            "case {case:?}: the export carries one record per assessment this service holds \
             ({}), got {records:?}",
            assessed.len()
        );
        for app in &assessed {
            let record = records
                .iter()
                .find(|record| record.get(3) == Some(&app.assessment_arn))
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the assessment {:?} of {:?} must be exported, got \
                         {records:?}",
                        app.assessment_arn, app.name
                    )
                });
            assert_eq!(
                record.len(),
                EXPORTED_HEADER.split(',').count(),
                "case {case:?}: every record carries one value per field, got {record:?}"
            );
            assert_eq!(
                record.first(),
                Some(&app.app_arn),
                "case {case:?}: the record names the application it measures, got {record:?}"
            );
            assert_eq!(
                record.get(1),
                Some(&app.name),
                "case {case:?}: the record carries the application's own name, got {record:?}"
            );
            assert!(
                record
                    .get(5)
                    .is_some_and(|status| REACHABLE_ASSESSMENT_STATUSES.contains(&status.as_str())),
                "case {case:?}: the record carries the assessment's status as the store has it, \
                 got {record:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_replayed_client_token_answers_the_task_its_first_call_started() {
    let router = emulator();
    let bucket = "resiliencehub-metrics-idempotent";
    given_bucket(&router, bucket).await;
    let token = "metrics-export-token-1";

    let first = resiliencehub(
        &router,
        "/start-metrics-export",
        &json!({"bucketName": bucket, "clientToken": token}),
    )
    .await;
    let first_id = first.ok("the first call")["metricsExportId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let replayed = resiliencehub(
        &router,
        "/start-metrics-export",
        &json!({"bucketName": bucket, "clientToken": token}),
    )
    .await;
    assert_eq!(
        replayed.ok("the replay")["metricsExportId"],
        json!(first_id),
        "case \"the replay\": a replayed token answers the first task, got {:?}",
        replayed.body
    );

    // ... and the same token for a different destination is a conflict, not a
    // second task behind the first one's handle.
    let other = "resiliencehub-metrics-idempotent-other";
    given_bucket(&router, other).await;
    let conflicting = resiliencehub(
        &router,
        "/start-metrics-export",
        &json!({"bucketName": other, "clientToken": token}),
    )
    .await;
    assert_eq!(
        (conflicting.status, conflicting.code.as_str()),
        (409, "ConflictException"),
        "case \"a token replayed for another destination\": expected HTTP 409 \
         ConflictException, got {} {:?} {:?}",
        conflicting.status,
        conflicting.code,
        conflicting.body
    );
    assert!(
        conflicting.message().contains(&first_id) && conflicting.message().contains(token),
        "case \"a token replayed for another destination\": the refusal names the token and \
         the task that holds it, got {:?}",
        conflicting.body
    );
}

#[tokio::test]
async fn describing_a_handle_nothing_minted_is_refused() {
    let router = emulator();
    for handle in ["00000000-0000-4000-8000-000000000000", "not-a-task"] {
        let answer = resiliencehub(
            &router,
            "/describe-metrics-export",
            &json!({"metricsExportId": handle}),
        )
        .await;
        assert_eq!(
            (answer.status, answer.code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {handle:?}: expected HTTP 404 ResourceNotFoundException, got {} {:?} {:?}",
            answer.status,
            answer.code,
            answer.body
        );
        assert_eq!(
            answer.message(),
            format!("Invalid metricsExportId {handle}"),
            "case {handle:?}: the refusal states the handle is not one of this service's and \
             names it, got {:?}",
            answer.body
        );
    }
}
