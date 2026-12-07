// SPDX-License-Identifier: CC0-1.0

//! The reuse decision with every neighbouring service MOUNTED beside Athena, the way the
//! emulator's own router mounts them.
//!
//! THE RULE UNDER TEST: whether a submission is answered out of a previous result is decided
//! by the submission and the age of that result alone — `ResultReuseByAgeConfiguration`
//! enables it for an age, and `ResultReuseInformation$ReusedPreviousResult` reports what was
//! decided. Everything a query sets off BESIDE its own answer is downstream of that answer:
//! the state changes it announces, the metrics its workgroup publishes, the permissions the
//! data lake resolves for it, the key its results are written under. So the same submission
//! reports the same reuse, the same rows and the same scan whether or not those services are
//! there to take part — which is what makes the suites that mount Athena with Glue and Amazon
//! S3 alone ([`crate::result_reuse_window`]) speak for the emulator as it really runs.
//!
//! The cases span what the rule generalises over: the workgroup the query runs in (the
//! account's default one, and one that enforces its own configuration, publishes CloudWatch
//! metrics and pins an engine version), and the window the submission asks for (the
//! documented default, and a window of no length at all).
//!
//! Nothing here asserts on the wall clock: every execution is polled until it is terminal.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::result_reuse_window::{answered, Answered, Rows};

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the table's data and the queries' results live in.
const BUCKET: &str = "athena-mounted-neighbours";

/// Where every query here writes its results.
const OUTPUT_LOCATION: &str = "s3://athena-mounted-neighbours/results/";

/// The database Athena's own `CREATE DATABASE` registers.
const DATABASE: &str = "neighbour_lake";

/// The table Athena's own `CREATE EXTERNAL TABLE` registers over the object below.
const SOURCE: &str = "sales";

/// The rows the source table holds.
const SOURCE_CSV: &str = "1,north\n2,south\n";

/// The workgroup that enforces its own configuration, publishes CloudWatch metrics and pins
/// the engine version its queries run on.
const CONFIGURED_WORK_GROUP: &str = "neighbour_wg";

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key
/// the router claims a request by. Nothing is verified: this harness turns request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// Athena and every service this crate can mount beside it, all on ONE shared engine: the
/// Data Catalog its DDL writes, the object store its data and results live in, the data lake
/// that governs its reads, the bus its state changes are announced on and the queue a rule
/// could deliver them to, the key store its results could be encrypted under, the metric
/// store its workgroup publishes to, and the identity services a caller is resolved through.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_lakeformation_awslakeformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_kms_trentservice::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// One Athena call over the awsJson front door an SDK client addresses this service in.
async fn athena(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let response = router
        .dispatch(crate::harness::aws_json_request(
            "athena",
            crate::harness::TARGET_PREFIX,
            operation,
            body,
        ))
        .await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Write one object into [`BUCKET`], which for the bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body.as_bytes().to_vec()))
        .expect("a well-formed request");
    let status = router.dispatch(request).await.status().as_u16();
    assert!(
        (200..300).contains(&status),
        "case {case:?}: writing s3:/{path} must succeed, got {status}"
    );
}

/// The submission body for `sql`, in `work_group` where one is named, asking for reuse inside
/// `max_age` minutes where it names one and inside the documented default where it does not.
fn submission(sql: &str, work_group: Option<&str>, max_age: Option<i32>) -> Value {
    let mut by_age = json!({ "Enabled": true });
    if let Some(minutes) = max_age {
        by_age["MaxAgeInMinutes"] = json!(minutes);
    }
    let mut body = json!({
        "QueryString": sql,
        "QueryExecutionContext": { "Database": DATABASE, "Catalog": "AwsDataCatalog" },
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        "ResultReuseConfiguration": { "ResultReuseByAgeConfiguration": by_age },
    });
    if let Some(work_group) = work_group {
        body["WorkGroup"] = json!(work_group);
    }
    body
}

/// The rows the table holds, as a read of `id, name` reports them.
fn source_rows() -> Rows {
    vec![
        vec!["1".to_string(), "north".to_string()],
        vec!["2".to_string(), "south".to_string()],
    ]
}

/// Assert what one submission answered.
fn reports(case: &str, answer: &Answered, reused: bool) {
    assert_eq!(
        answer.reused, reused,
        "case {case:?}: expected ReusedPreviousResult {reused}, got {} with the rows {:?}",
        answer.reused, answer.rows
    );
    assert_eq!(
        answer.rows,
        source_rows(),
        "case {case:?}: expected {:?}, got {:?}",
        source_rows(),
        answer.rows
    );
    if reused {
        assert_eq!(
            answer.scanned, 0,
            "case {case:?}: a reused answer read nothing, got {}",
            answer.scanned
        );
    } else {
        assert!(
            answer.scanned > 0,
            "case {case:?}: a run that read the data scanned some of it, got {}",
            answer.scanned
        );
    }
}

/// With every neighbour mounted, the reuse decision is still the submission's and the
/// result's: the first submission of a statement runs it, the next one inside the window is
/// answered out of that result, and a window of no length admits neither — in the account's
/// default workgroup and in one that enforces its own configuration, publishes metrics and
/// pins an engine version alike.
#[tokio::test]
async fn the_reuse_decision_is_the_same_with_every_neighbour_mounted() {
    let router = emulator();
    s3_put(&router, "setup", &format!("/{BUCKET}"), "").await;
    s3_put(
        &router,
        "setup",
        &format!("/{BUCKET}/{SOURCE}/rows.csv"),
        SOURCE_CSV,
    )
    .await;
    let (status, created) = athena(
        &router,
        "CreateWorkGroup",
        &json!({
            "Name": CONFIGURED_WORK_GROUP,
            "Configuration": {
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
                "EnforceWorkGroupConfiguration": true,
                "PublishCloudWatchMetricsEnabled": true,
                "EngineVersion": { "SelectedEngineVersion": "Athena engine version 3" },
            },
        }),
    )
    .await;
    assert_eq!(status, 200, "the workgroup must be created, got {created}");

    for ddl in [
        format!("CREATE DATABASE `{DATABASE}`"),
        format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{SOURCE}` (`id` int, `name` string) ROW \
             FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION \
             's3://{BUCKET}/{SOURCE}/'"
        ),
    ] {
        let defined = answered(
            &router,
            "setup",
            &json!({
                "QueryString": ddl,
                "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
            }),
        )
        .await;
        assert!(
            defined.rows.is_empty(),
            "case \"setup\": a catalog statement answers no rows, got {:?}",
            defined.rows
        );
    }

    // (case, the workgroup the submissions run in, the statement they submit). Each
    // workgroup holds a query history of its own, so each one's first submission has nothing
    // to be answered out of.
    let cases: Vec<(&str, Option<&str>, String)> = vec![
        (
            "the account's default workgroup",
            None,
            format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id"),
        ),
        (
            "a workgroup that enforces its configuration, publishes metrics and pins an engine",
            Some(CONFIGURED_WORK_GROUP),
            format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id LIMIT 2"),
        ),
    ];

    for (case, work_group, sql) in &cases {
        let first = format!("{case}: the first submission");
        reports(
            &first,
            &answered(&router, &first, &submission(sql, *work_group, None)).await,
            false,
        );
        let again = format!("{case}: the next submission inside the window");
        reports(
            &again,
            &answered(&router, &again, &submission(sql, *work_group, None)).await,
            true,
        );
        let zero = format!("{case}: a window of no length at all");
        reports(
            &zero,
            &answered(&router, &zero, &submission(sql, *work_group, Some(0))).await,
            false,
        );
    }
}
