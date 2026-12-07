// SPDX-License-Identifier: CC0-1.0

//! What a submission into a workgroup that ENFORCES its own configuration runs under, and
//! where it settles, when the request carries no `ResultConfiguration` of its own.
//!
//! THE RULE UNDER TEST, stated over the class and not over one query: the result
//! configuration one query runs under is resolved AT SUBMIT TIME out of the request's own
//! `ResultConfiguration` and the named workgroup's — the workgroup's replacing the request's
//! wherever that workgroup enforces its configuration, and standing behind a request that
//! names none ("If set to \"true\", the settings for the workgroup override client-side
//! settings. If set to \"false\", client-side settings are used",
//! `com.amazonaws.athena#WorkGroupConfiguration$EnforceWorkGroupConfiguration`; "To run the
//! query, you must specify the query results location using one of the ways: either for
//! individual queries using either this setting (client-side), or in the workgroup",
//! `ResultConfiguration$OutputLocation`). So a request carrying NO `ResultConfiguration` is
//! a COMPLETE submission into such a workgroup — that is the only permitted way to run a
//! query in one — and what decides the state it settles in is the statement's own run:
//! `QueryExecutionStatus$State` documents "SUCCEEDED indicates that the query completed
//! without errors. FAILED indicates that the query experienced an error and did not complete
//! processing", so a statement valid over the catalog and the data it addresses reaches
//! SUCCEEDED with its results saved under the workgroup's own location and NO
//! `Status.AthenaError`, and only a statement whose own run errored settles FAILED carrying
//! that error.
//!
//! The rows span what the rule generalises over: the CLASS of statement submitted (a database
//! defined, an external text table registered, an ordered projection of that table, an
//! aggregate over it, a statement that asks the engine about the catalog), whether the
//! request names a results location at all, whether the workgroup enforces its configuration,
//! and whether the statement is one the run can perform. The recorded case — an ordered
//! projection of an external TEXTFILE table submitted into an enforcing workgroup with no
//! `ResultConfiguration` — is one row among them.
//!
//! The second suite is what a client that keys off the events observes of the same
//! differential: the `Athena Query State Change` envelope of such a submission reaches an SQS
//! target carrying `athenaError` ONLY where the state it reports is FAILED, and the error it
//! carries is compared against the one the same execution's own `GetQueryExecution` reports,
//! so neither side can be a literal this file holds.
//!
//! Every service here is mounted on ONE shared engine and driven over the wire the production
//! front door uses. Nothing waits on the wall clock: a started execution and a delivered
//! envelope are POLLED for until the condition holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::query_engine::{
    STATEMENT_TYPE_DDL, STATEMENT_TYPE_DML, STATEMENT_TYPE_UTILITY,
};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_QUEUED, QUERY_STATE_RUNNING, QUERY_STATE_SUCCEEDED,
    RESULT_OBJECT_ROWS_SUFFIX, RESULT_OBJECT_TEXT_SUFFIX,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The `source` Athena publishes its events under, spelled out here rather than imported, so
/// a wrong constant in the implementation cannot make a test pass.
const EVENT_SOURCE: &str = "aws.athena";

/// The `detail-type` a query execution's state change is published under; see
/// [`EVENT_SOURCE`].
const QUERY_STATE_CHANGE_DETAIL_TYPE: &str = "Athena Query State Change";

/// The bucket the workgroups below keep their own results in: the governed destination an
/// enforcing workgroup confines its queries' results to.
const RESULTS_BUCKET: &str = "athena-enforced-submission-results";

/// A bucket a REQUEST names a results location in, which an enforcing workgroup's own
/// configuration replaces: nothing of an enforced submission may land here.
const CLIENT_BUCKET: &str = "athena-enforced-submission-client";

/// The bucket holding the data the external table below is registered over.
const DATA_BUCKET: &str = "athena-enforced-submission-data";

/// The prefix under [`DATA_BUCKET`] that table's location names.
const DATA_PREFIX: &str = "src";

/// The records the object under that location holds, as the table's declared columns.
const DATA_RECORDS: &str = "1,evt-alpha\n2,evt-beta\n";

/// The database every statement below addresses.
const DATABASE: &str = "enforced_lake";

/// The external table it holds.
const TABLE: &str = "landed_events";

/// A table name the Data Catalog never holds, which the failing row addresses.
const ABSENT_TABLE: &str = "never_landed";

/// The results location the ENFORCING workgroup's own configuration names.
const ENFORCED_LOCATION: &str = "s3://athena-enforced-submission-results/enforced/";

/// The results location the workgroup that enforces NOTHING names, which stands behind a
/// request that names none of its own.
const UNENFORCED_LOCATION: &str = "s3://athena-enforced-submission-results/unenforced/";

/// The results location a request names, which enforcement replaces.
const REQUESTED_LOCATION: &str = "s3://athena-enforced-submission-client/requested/";

/// The workgroup that overrides its members' client-side settings.
const ENFORCING_WORK_GROUP: &str = "enforced-results-wg";

/// The workgroup carrying the same results configuration with the override turned OFF.
const PERMISSIVE_WORK_GROUP: &str = "client-results-wg";

/// How long a poll keeps asking before it gives up.
///
/// Generous: what every case asserts is the state a query reaches and the envelope that
/// reports it, never how fast the host gets there, so the deadline is only here to fail a
/// wait that would never end.
const BUDGET: Duration = Duration::from_secs(60);

/// How long one poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many `ReceiveMessage` rounds ONE drain makes: a receive answers at most ten messages,
/// well above the rounds this suite's events need.
const MAX_RECEIVE_ROUNDS: usize = 16;

/// A SigV4 `Authorization` header whose credential scope names `service`, which is the
/// routing key the router claims a request by. Neither the key id nor the signature is a
/// credential: this harness turns request authentication off, so nothing is verified.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// Athena, Amazon S3, EventBridge and Amazon SQS mounted on ONE shared engine, the way the
/// router mounts every service: the object store Athena saves results into is the one S3's
/// own operations read, and the bus a query's transitions are published onto is EventBridge's
/// own.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_eventbridge_awsevents::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// One Athena call, as a client makes it, and its HTTP status and parsed body.
async fn athena(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let response = router
        .dispatch(crate::harness::athena_request(
            crate::harness::ACCOUNT_ACCESS_KEY_ID,
            operation,
            body,
        ))
        .await;
    parsed(response)
}

/// One awsJson RPC call against the service whose signing name is `signing_name`.
async fn rpc(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    json_version: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(signing_name))
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    parsed(router.dispatch(request).await)
}

/// The status and parsed body of one answer.
fn parsed(response: http::Response<bytes::Bytes>) -> (u16, Value) {
    let status = response.status().as_u16();
    let body = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, body)
}

/// One EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, answer) = rpc(router, "events", "AWSEvents", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "setup: {operation}({body}) must answer 200, got {status} with {answer}"
    );
    answer
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, answer) = rpc(router, "sqs", "AmazonSQS", "1.0", operation, body).await;
    assert_eq!(
        status, 200,
        "setup: {operation}({body}) must answer 200, got {status} with {answer}"
    );
    answer
}

/// One path-style request to the emulator's Amazon S3 front door, and its status and body.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Vec<u8>,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// `PUT` one Amazon S3 path, which must succeed.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
    let (status, answer) = s3(router, "PUT", path, body.as_bytes().to_vec()).await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: PUT {path} must succeed, got {status} with {answer}"
    );
}

/// The keys `ListObjectsV2` reports under `prefix`.
async fn listed_keys(router: &MultiServiceRouter, bucket: &str, prefix: &str) -> Vec<String> {
    let (status, body) = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListObjectsV2(s3://{bucket}/{prefix}) must answer 200, got {status} with {body}"
    );
    body.split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split_once("</Key>"))
        .map(|(key, _)| key.to_string())
        .collect()
}

/// The bucket and key an `s3://` URI names.
fn addressed(case: &str, uri: &str) -> (String, String) {
    let rest = uri
        .strip_prefix("s3://")
        .unwrap_or_else(|| panic!("case {case:?}: expected an s3:// location, got {uri:?}"));
    let (bucket, key) = rest
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case:?}: expected the location to name a key, got {uri:?}"));
    (bucket.to_string(), key.to_string())
}

/// Create the workgroup `name` carrying `location` as its own results location, with the
/// client-side override `enforce`.
async fn create_work_group(
    router: &MultiServiceRouter,
    name: &str,
    location: &str,
    enforce: bool,
) {
    let (status, created) = athena(
        router,
        "CreateWorkGroup",
        &json!({
            "Name": name,
            "Configuration": {
                "ResultConfiguration": { "OutputLocation": location },
                "EnforceWorkGroupConfiguration": enforce,
            },
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: the workgroup {name} must be created, got {status} with {created}"
    );
}

/// Start one submission and answer the `QueryExecutionId` it minted.
async fn start(router: &MultiServiceRouter, case: &str, request: &Value) -> String {
    let (status, answer) = athena(router, "StartQueryExecution", request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: StartQueryExecution({request}) must be accepted, got {status} with \
         {answer}"
    );
    answer["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueryExecutionId, got {answer}"))
        .to_string()
}

/// Poll `GetQueryExecution` until `id` reports a terminal state, answering the execution as
/// it settled.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        let (status, body) = athena(
            router,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetQueryExecution({id}) must answer 200, got {status} with {body}"
        );
        let found = body["QueryExecution"].clone();
        let state = found["Status"]["State"].as_str().unwrap_or_default().to_string();
        if state != QUERY_STATE_QUEUED && state != QUERY_STATE_RUNNING {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the query {id} must reach a terminal state, last saw {state:?} in \
             {found}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The submission one row of the table below makes: the workgroup it names and, where the row
/// has one, the results location the request itself carries.
fn submission(
    sql: &str,
    work_group: &str,
    requested_location: Option<&str>,
    database: Option<&str>,
) -> Value {
    let mut request = json!({ "QueryString": sql, "WorkGroup": work_group });
    if let Some(location) = requested_location {
        request["ResultConfiguration"] = json!({ "OutputLocation": location });
    }
    if let Some(database) = database {
        request["QueryExecutionContext"] = json!({ "Database": database });
    }
    request
}

/// The buckets and the stored object every row below is started against.
async fn seed(router: &MultiServiceRouter) {
    for bucket in [RESULTS_BUCKET, CLIENT_BUCKET, DATA_BUCKET] {
        s3_put(router, "the buckets", &format!("/{bucket}"), "").await;
    }
    s3_put(
        router,
        "the table's data",
        &format!("/{DATA_BUCKET}/{DATA_PREFIX}/rows.csv"),
        DATA_RECORDS,
    )
    .await;
    create_work_group(router, ENFORCING_WORK_GROUP, ENFORCED_LOCATION, true).await;
    create_work_group(router, PERMISSIVE_WORK_GROUP, UNENFORCED_LOCATION, false).await;
}

/// The statement that registers the external TEXTFILE table these rows read.
fn create_external_table() -> String {
    format!(
        "CREATE EXTERNAL TABLE `{DATABASE}`.`{TABLE}` (`id` int, `name` string) ROW FORMAT \
         DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION \
         's3://{DATA_BUCKET}/{DATA_PREFIX}/'"
    )
}

/// One row of the submission table.
struct Submitted {
    /// What the row is, named in every assertion it makes.
    case: &'static str,
    /// The workgroup the submission names.
    work_group: &'static str,
    /// The results location THAT workgroup's own configuration carries.
    work_group_location: &'static str,
    /// The results location the REQUEST carries, or `None` for a request that names none —
    /// which is the submission this suite is here for.
    requested_location: Option<&'static str>,
    /// The database an unqualified name in the statement resolves against, where the row
    /// names one.
    database: Option<&'static str>,
    /// The statement submitted.
    sql: String,
    /// The class its form puts it in, which decides the extension of the object it saves.
    statement_type: &'static str,
    /// The terminal state its own run has to reach.
    state: &'static str,
    /// The bytes the results object holds, for a row whose results are rows.
    csv: Option<&'static str>,
}

/// A submission carrying NO `ResultConfiguration` into a workgroup that enforces its own runs
/// under that workgroup's results configuration and settles on its statement's own run —
/// SUCCEEDED with no `AthenaError` for a statement the run can perform, FAILED carrying one
/// for a statement it cannot.
///
/// The rows are started IN ORDER and each is waited out before the next, because the later
/// ones read what the earlier ones defined.
#[tokio::test]
async fn an_enforced_submission_carrying_no_result_configuration_settles_on_its_own_run() {
    let router = emulator();
    seed(&router).await;

    let cases: Vec<Submitted> = vec![
        Submitted {
            case: "a database defined with no result configuration of the request's",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: None,
            sql: format!("CREATE DATABASE `{DATABASE}`"),
            statement_type: STATEMENT_TYPE_DDL,
            state: QUERY_STATE_SUCCEEDED,
            csv: None,
        },
        Submitted {
            case: "an external text table registered the same way",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: None,
            sql: create_external_table(),
            statement_type: STATEMENT_TYPE_DDL,
            state: QUERY_STATE_SUCCEEDED,
            csv: None,
        },
        Submitted {
            // The recorded case: the submission the client of an enforcing workgroup makes.
            case: "an ordered projection of that table, qualified, with no request location",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: format!("SELECT name FROM \"{DATABASE}\".\"{TABLE}\" ORDER BY name"),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_SUCCEEDED,
            csv: Some("\"name\"\n\"evt-alpha\"\n\"evt-beta\"\n"),
        },
        Submitted {
            case: "the same projection unqualified, resolved against the context database",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: format!("SELECT name FROM {TABLE} ORDER BY name DESC"),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_SUCCEEDED,
            csv: Some("\"name\"\n\"evt-beta\"\n\"evt-alpha\"\n"),
        },
        Submitted {
            case: "an aggregate over that table",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: format!("SELECT count(*) AS landed FROM \"{DATABASE}\".\"{TABLE}\""),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_SUCCEEDED,
            csv: Some("\"landed\"\n\"2\"\n"),
        },
        Submitted {
            case: "a statement that asks the engine about the catalog",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: "SHOW TABLES".to_string(),
            statement_type: STATEMENT_TYPE_UTILITY,
            state: QUERY_STATE_SUCCEEDED,
            csv: None,
        },
        Submitted {
            // The enforcement REPLACES the location the request named: the results land in
            // the governed bucket all the same, and the query still runs.
            case: "the ordered projection with a request location the enforcement replaces",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: Some(REQUESTED_LOCATION),
            database: Some(DATABASE),
            sql: format!("SELECT name FROM \"{DATABASE}\".\"{TABLE}\" ORDER BY name"),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_SUCCEEDED,
            csv: Some("\"name\"\n\"evt-alpha\"\n\"evt-beta\"\n"),
        },
        Submitted {
            // The other half of the same resolution: a workgroup that enforces nothing still
            // stands BEHIND a request that names no location of its own.
            case: "the ordered projection into a workgroup that enforces nothing",
            work_group: PERMISSIVE_WORK_GROUP,
            work_group_location: UNENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: format!("SELECT name FROM \"{DATABASE}\".\"{TABLE}\" ORDER BY name"),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_SUCCEEDED,
            csv: Some("\"name\"\n\"evt-alpha\"\n\"evt-beta\"\n"),
        },
        Submitted {
            // What a SUCCEEDED state is told apart from: the same submission over a relation
            // the Data Catalog does not hold is the one that settles FAILED.
            case: "a projection of a relation the data catalog does not hold",
            work_group: ENFORCING_WORK_GROUP,
            work_group_location: ENFORCED_LOCATION,
            requested_location: None,
            database: Some(DATABASE),
            sql: format!("SELECT name FROM \"{DATABASE}\".\"{ABSENT_TABLE}\" ORDER BY name"),
            statement_type: STATEMENT_TYPE_DML,
            state: QUERY_STATE_FAILED,
            csv: None,
        },
    ];

    for case in &cases {
        let name = case.case;
        let id = start(
            &router,
            name,
            &submission(
                &case.sql,
                case.work_group,
                case.requested_location,
                case.database,
            ),
        )
        .await;
        let found = settled(&router, name, &id).await;

        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(case.state),
            "case {name:?}: expected {:?} for {:?}, got {found}",
            case.state,
            case.sql
        );
        assert_eq!(
            found["WorkGroup"].as_str(),
            Some(case.work_group),
            "case {name:?}: expected the execution to belong to {:?}, got {found}",
            case.work_group
        );
        assert_eq!(
            found["StatementType"].as_str(),
            Some(case.statement_type),
            "case {name:?}: expected the statement type {:?}, got {found}",
            case.statement_type
        );

        // The results object this submission resolved: the workgroup's own location with the
        // execution's id under it, whatever the request named and whichever state the run
        // settled in.
        let suffix = if case.statement_type == STATEMENT_TYPE_DML {
            RESULT_OBJECT_ROWS_SUFFIX
        } else {
            RESULT_OBJECT_TEXT_SUFFIX
        };
        let expected = format!(
            "{}/{id}{suffix}",
            case.work_group_location.trim_end_matches('/')
        );
        let reported = found["ResultConfiguration"]["OutputLocation"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            reported, expected,
            "case {name:?}: expected the results object {expected:?}, got {found}"
        );
        if case.state == QUERY_STATE_FAILED {
            let error = found["Status"]["AthenaError"].clone();
            assert!(
                error["ErrorCategory"].as_i64().is_some()
                    && error["ErrorType"].as_i64().is_some()
                    && error["ErrorMessage"]
                        .as_str()
                        .is_some_and(|message| !message.is_empty()),
                "case {name:?}: a FAILED execution reports the error it experienced, got {found}"
            );
            assert!(
                found["Status"]["StateChangeReason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains(ABSENT_TABLE)),
                "case {name:?}: expected the reason to name {ABSENT_TABLE:?}, got {found}"
            );
            continue;
        }

        // A query that completed without errors reports NO error at all.
        assert!(
            found["Status"]["AthenaError"].is_null(),
            "case {name:?}: a SUCCEEDED execution reports no AthenaError, got {found}"
        );
        assert!(
            found["Status"]["StateChangeReason"].is_null(),
            "case {name:?}: a SUCCEEDED execution reports no StateChangeReason, got {found}"
        );

        // The location the control plane NAMES is the object the data plane HOLDS.
        let (bucket, key) = addressed(name, &reported);
        let (status, body) = s3(&router, "GET", &format!("/{bucket}/{key}"), Vec::new()).await;
        assert_eq!(
            status, 200,
            "case {name:?}: GetObject(s3://{bucket}/{key}) must answer 200, got {status} with \
             {body}"
        );
        if let Some(csv) = case.csv {
            assert_eq!(
                body, csv,
                "case {name:?}: expected the rows the run produced ({csv:?}), got {body:?}"
            );
        }
    }

    // The bucket the enforcement passed over took nothing at all, which is what tells the two
    // halves of the resolution apart.
    let passed_over = listed_keys(&router, CLIENT_BUCKET, "requested/").await;
    assert!(
        passed_over.is_empty(),
        "expected {REQUESTED_LOCATION} to stay empty under enforcement, got {passed_over:?}"
    );
}

/// A queue carrying the grant a rule's target needs, and a default-bus rule delivering this
/// workgroup's state changes to it; answers the queue's url.
async fn targeted_queue(router: &MultiServiceRouter, name: &str, work_group: &str) -> String {
    let created = sqs(router, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateQueue must answer a QueueUrl, got {created}"))
        .to_string();
    let attributes = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a QueueArn, got {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    sqs(
        router,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;
    events(
        router,
        "PutRule",
        &json!({
            "Name": format!("{name}-rule"),
            "State": "ENABLED",
            "EventPattern": json!({
                "source": [EVENT_SOURCE],
                "detail-type": [QUERY_STATE_CHANGE_DETAIL_TYPE],
                "detail": { "workgroupName": [work_group] },
            })
            .to_string(),
        }),
    )
    .await;
    events(
        router,
        "PutTargets",
        &json!({
            "Rule": format!("{name}-rule"),
            "Targets": [{ "Id": "t1", "Arn": arn }],
        }),
    )
    .await;
    url
}

/// Every envelope waiting on the queue at `url` right now, each deleted as it is read.
async fn drain(router: &MultiServiceRouter, url: &str) -> Vec<Value> {
    let mut collected: Vec<Value> = Vec::new();
    for _ in 0..MAX_RECEIVE_ROUNDS {
        let received = sqs(
            router,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = received["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        for message in messages {
            if let Some(handle) = message["ReceiptHandle"].as_str() {
                sqs(
                    router,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
                )
                .await;
            }
            collected.push(
                message["Body"]
                    .as_str()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .unwrap_or(Value::Null),
            );
        }
    }
    collected
}

/// The `detail` of the envelope reporting `id` reaching `state`, looked for until it is on
/// the queue or the deadline passes.
///
/// Every envelope drained off the queue is KEPT in `seen`, because a drain deletes what it
/// read: two states of two executions arrive interleaved, so the one a caller is not looking
/// for yet has to survive the look for the other.
async fn delivered_detail(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    seen: &mut Vec<Value>,
    id: &str,
    state: &str,
) -> Value {
    let deadline = Instant::now() + BUDGET;
    loop {
        seen.extend(drain(router, url).await);
        let found = seen.iter().find(|envelope| {
            envelope["detail"]["queryExecutionId"].as_str() == Some(id)
                && envelope["detail"]["currentState"].as_str() == Some(state)
        });
        if let Some(envelope) = found {
            assert_eq!(
                envelope["source"].as_str(),
                Some(EVENT_SOURCE),
                "case {case:?}: expected the source {EVENT_SOURCE}, got {envelope}"
            );
            assert_eq!(
                envelope["detail-type"].as_str(),
                Some(QUERY_STATE_CHANGE_DETAIL_TYPE),
                "case {case:?}: expected the detail-type {QUERY_STATE_CHANGE_DETAIL_TYPE}, got \
                 {envelope}"
            );
            return envelope["detail"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the {state} envelope of {id} on {url}, got {seen:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `Athena Query State Change` envelope of a submission into an enforcing workgroup
/// reaches its rule's queue for BOTH terminal states, and carries `athenaError` only where
/// the state it reports is FAILED — the error it then carries being the one the execution's
/// own read reports.
#[tokio::test]
async fn the_published_state_change_of_an_enforced_submission_carries_an_error_only_when_failed() {
    let router = emulator();
    seed(&router).await;
    let queue = targeted_queue(&router, "enforced-state-changes", ENFORCING_WORK_GROUP).await;

    // The catalog the differential is observed over, defined through the same enforcing
    // workgroup and with no result configuration of its own.
    for (case, sql) in [
        ("the database", format!("CREATE DATABASE `{DATABASE}`")),
        ("the external table", create_external_table()),
    ] {
        let id = start(
            &router,
            case,
            &submission(&sql, ENFORCING_WORK_GROUP, None, None),
        )
        .await;
        let found = settled(&router, case, &id).await;
        assert_eq!(
            found["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: {sql:?} must succeed, got {found}"
        );
    }
    // Everything those definitions published is read off the queue and discarded, so what the
    // differential below reads is its own two executions' envelopes.
    drain(&router, &queue).await;

    let ok_case = "a valid projection of the registered table";
    let ok_id = start(
        &router,
        ok_case,
        &submission(
            &format!("SELECT name FROM \"{DATABASE}\".\"{TABLE}\" ORDER BY name"),
            ENFORCING_WORK_GROUP,
            None,
            Some(DATABASE),
        ),
    )
    .await;
    let failing_case = "a projection of a relation the data catalog does not hold";
    let failing_id = start(
        &router,
        failing_case,
        &submission(
            &format!("SELECT name FROM \"{DATABASE}\".\"{ABSENT_TABLE}\""),
            ENFORCING_WORK_GROUP,
            None,
            Some(DATABASE),
        ),
    )
    .await;

    let ok = settled(&router, ok_case, &ok_id).await;
    assert_eq!(
        ok["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {ok_case:?}: the valid projection must succeed, got {ok}"
    );
    let failing = settled(&router, failing_case, &failing_id).await;
    assert_eq!(
        failing["Status"]["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case {failing_case:?}: the projection of an absent relation must fail, got {failing}"
    );

    // Every envelope read off the queue is kept, so looking for one state does not discard
    // the other's.
    let mut seen: Vec<Value> = Vec::new();
    let succeeded = delivered_detail(
        &router,
        ok_case,
        &queue,
        &mut seen,
        &ok_id,
        QUERY_STATE_SUCCEEDED,
    )
    .await;
    assert_eq!(
        succeeded["previousState"].as_str(),
        Some(QUERY_STATE_RUNNING),
        "case {ok_case:?}: a query settles out of its execution phase, got {succeeded}"
    );
    assert_eq!(
        succeeded["workgroupName"].as_str(),
        Some(ENFORCING_WORK_GROUP),
        "case {ok_case:?}: expected the workgroup the query ran in, got {succeeded}"
    );
    assert_eq!(
        succeeded["statementType"].as_str(),
        Some(STATEMENT_TYPE_DML),
        "case {ok_case:?}: expected the class of the submitted statement, got {succeeded}"
    );
    assert!(
        succeeded["sequenceNumber"]
            .as_str()
            .is_some_and(|number| number.parse::<u64>().is_ok()),
        "case {ok_case:?}: expected the decimal digits of the sequence number, got {succeeded}"
    );
    assert!(
        succeeded.get("athenaError").is_none(),
        "case {ok_case:?}: a SUCCEEDED state change carries no athenaError, got {succeeded}"
    );

    let failed = delivered_detail(
        &router,
        failing_case,
        &queue,
        &mut seen,
        &failing_id,
        QUERY_STATE_FAILED,
    )
    .await;
    let published = failed["athenaError"].clone();
    let read = failing["Status"]["AthenaError"].clone();
    assert_eq!(
        published["errorCategory"], read["ErrorCategory"],
        "case {failing_case:?}: the envelope and the read must agree on the category, got \
         {published} beside {read}"
    );
    assert_eq!(
        published["errorType"], read["ErrorType"],
        "case {failing_case:?}: the envelope and the read must agree on the type, got \
         {published} beside {read}"
    );
    assert_eq!(
        published["errorMessage"], read["ErrorMessage"],
        "case {failing_case:?}: the envelope and the read must agree on the message, got \
         {published} beside {read}"
    );
    assert_eq!(
        published["retryable"], read["Retryable"],
        "case {failing_case:?}: the envelope and the read must agree on retryability, got \
         {published} beside {read}"
    );
}
