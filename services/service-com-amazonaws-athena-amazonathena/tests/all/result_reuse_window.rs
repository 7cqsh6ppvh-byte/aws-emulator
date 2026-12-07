// SPDX-License-Identifier: CC0-1.0

//! The WINDOW a submission asks a previous query result to be considered inside, end to end.
//!
//! THE RULE UNDER TEST: `ResultReuseByAgeConfiguration$MaxAgeInMinutes` "specifies, in
//! minutes, the maximum age of a previous query result that Athena should consider for
//! reuse", so what the window is measured against is the age of the RESULT — and a result is
//! as old as the RUN that produced it. An execution answered out of an earlier result
//! computed nothing of its own, so serving those rows again does not make them any younger:
//! a result leaves the window a given age states once that age has passed since the run that
//! produced it, however many submissions were answered out of it in between, and the
//! submission that then finds nothing inside the window runs the statement and reports
//! `ResultReuseInformation$ReusedPreviousResult` false over the data as it is now.
//!
//! The cases span what the rule generalises over: a result inside the window asked for, the
//! same result served again and again inside it, the same result once the age has passed
//! since the run that produced it, and a window of no length at all, which no previous
//! result is ever inside.
//!
//! Athena, Glue and Amazon S3 are mounted on ONE shared engine and driven over the wire the
//! production front door uses, so every assertion is about what an SDK client observes. The
//! window itself is the only span this suite waits out, and it is waited out by LOOKING
//! AGAIN until the submission is answered fresh rather than by sleeping a fixed time;
//! nothing here asserts on the wall clock.
//!
//! Why it is waited out at all: the shortest window `MaxAgeInMinutes` admits beside zero is
//! ONE MINUTE (`@range` 0 to 10080), and a window of zero admits no previous result at any
//! instant — so the END of a window is not observable over the wire in less than a minute.
//! Both EDGES of the rule are pinned deterministically, with no clock to wait for, by the
//! table in `src/state/result_reuse.rs`; this suite is the one end-to-end case that a client
//! really stops being answered out of a result it had been answered out of.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the table's data and the queries' results live in.
pub(crate) const BUCKET: &str = "athena-reuse-window";

/// Where every query here writes its results.
const OUTPUT_LOCATION: &str = "s3://athena-reuse-window/results/";

/// The database Athena's own `CREATE DATABASE` registers.
pub(crate) const DATABASE: &str = "reuse_window_lake";

/// The table Athena's own `CREATE EXTERNAL TABLE` registers over the object below.
pub(crate) const SOURCE: &str = "sales";

/// The rows the source table holds when the result under test is produced.
pub(crate) const FIRST_CSV: &str = "1,north\n2,south\n";

/// The rows it holds afterwards, so a run that really READ the data is observably different
/// from one answered out of the earlier result.
pub(crate) const CHANGED_CSV: &str = "3,east\n4,west\n5,up\n";

/// The window the submissions under test ask for: the shortest age the model admits beside
/// zero, so the span this suite waits out is the shortest one it can be.
const WINDOW_MINUTES: i32 = 1;

/// How long the loop below looks for the submission to be answered fresh again.
///
/// Generous: the window under test is one minute, and what is asserted is THAT the
/// submission is eventually answered fresh, never how fast the host got there.
const FRESH_AGAIN_DEADLINE: Duration = Duration::from_secs(100);

/// How long that loop waits before looking again.
const LOOK_AGAIN_INTERVAL: Duration = Duration::from_secs(2);

/// How many times a poll looks for a terminal execution before giving up, and how long it
/// sleeps between looks. Generous for the same reason.
const SETTLE_ATTEMPTS: usize = 1200;

/// How long one settle poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The rows a result set reports, each row a row of values.
pub(crate) type Rows = Vec<Vec<String>>;

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key
/// the router claims a request by. Nothing is verified: this harness turns request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// Athena, Glue and Amazon S3 mounted on ONE shared engine, the way the router mounts every
/// service.
pub(crate) fn emulator() -> MultiServiceRouter {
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
        engine,
    ));
    router
}

/// One Athena call over this service's own `restJson1` routes, which must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request =
        crate::harness::athena_request(crate::harness::ACCOUNT_ACCESS_KEY_ID, operation, body);
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One path-style request to the emulator's Amazon S3 front door.
pub(crate) async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body.as_bytes().to_vec()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert!(
        (200..300).contains(&status),
        "case {case:?}: writing s3:/{path} must succeed, got {status} with {:?}",
        String::from_utf8_lossy(response.body())
    );
}

/// The submission body for `sql` in [`DATABASE`], asking for NO result reuse at all.
pub(crate) fn plain(sql: &str) -> Value {
    json!({
        "QueryString": sql,
        "QueryExecutionContext": { "Database": DATABASE, "Catalog": "AwsDataCatalog" },
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    })
}

/// The same submission ASKING for reuse: inside the window `max_age` minutes where it names
/// one, else inside the window its configuration names by default ("the default is 60").
pub(crate) fn reusing(sql: &str, max_age: Option<i32>) -> Value {
    let mut by_age = json!({ "Enabled": true });
    if let Some(minutes) = max_age {
        by_age["MaxAgeInMinutes"] = json!(minutes);
    }
    let mut body = plain(sql);
    body["ResultReuseConfiguration"] = json!({ "ResultReuseByAgeConfiguration": by_age });
    body
}

/// What one submission reported: whether it was answered out of a previous result, what it
/// scanned, and the rows it serves.
pub(crate) struct Answered {
    /// `ResultReuseInformation$ReusedPreviousResult`.
    pub(crate) reused: bool,
    /// `QueryExecutionStatistics$DataScannedInBytes`.
    pub(crate) scanned: i64,
    /// The data rows, without the label row a DML result set opens with.
    pub(crate) rows: Rows,
}

/// Submit `body`, wait for the execution to be TERMINAL, and report what it answered.
///
/// The CONDITION is what is waited on: every look asks the service what state the execution
/// is in, and the number of looks is far above the span a completion is owed after.
pub(crate) async fn answered(router: &MultiServiceRouter, case: &str, body: &Value) -> Answered {
    let started = athena_ok(router, case, "StartQueryExecution", body).await;
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
        .to_string();
    for _ in 0..SETTLE_ATTEMPTS {
        let read = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let execution = read["QueryExecution"].clone();
        let state = execution["Status"]["State"].as_str().unwrap_or_default();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            assert_eq!(
                state, QUERY_STATE_SUCCEEDED,
                "case {case:?}: the statement must succeed, got {}",
                execution["Status"]
            );
            let statistics = execution["Statistics"].clone();
            let reused = statistics["ResultReuseInformation"]["ReusedPreviousResult"]
                .as_bool()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a reuse report, got {statistics}")
                });
            let scanned = statistics["DataScannedInBytes"].as_i64().unwrap_or_else(|| {
                panic!("case {case:?}: expected a scanned byte count, got {statistics}")
            });
            return Answered {
                reused,
                scanned,
                rows: rows_of(router, case, &id).await,
            };
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the execution {id} never reached a terminal state");
}

/// The data rows `id` answered with, without the label row.
async fn rows_of(router: &MultiServiceRouter, case: &str, id: &str) -> Rows {
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    body["ResultSet"]["Rows"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .collect()
}

/// The rows the table holds at first, as a read of `id, name` reports them.
pub(crate) fn first_rows() -> Rows {
    vec![
        vec!["1".to_string(), "north".to_string()],
        vec!["2".to_string(), "south".to_string()],
    ]
}

/// The rows it holds after the change, as the same read reports them.
pub(crate) fn changed_rows() -> Rows {
    vec![
        vec!["3".to_string(), "east".to_string()],
        vec!["4".to_string(), "west".to_string()],
        vec!["5".to_string(), "up".to_string()],
    ]
}

/// The bucket, the object, and the database and table Athena's own DDL registers over it.
pub(crate) async fn given_a_table_registered_by_ddl(router: &MultiServiceRouter) {
    s3_put(router, "setup", &format!("/{BUCKET}"), "").await;
    s3_put(
        router,
        "setup",
        &format!("/{BUCKET}/{SOURCE}/rows.csv"),
        FIRST_CSV,
    )
    .await;
    for ddl in [
        format!("CREATE DATABASE `{DATABASE}`"),
        format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{SOURCE}` (`id` int, `name` string) ROW \
             FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE LOCATION \
             's3://{BUCKET}/{SOURCE}/'"
        ),
    ] {
        let reported = answered(router, "setup", &plain(&ddl)).await;
        assert!(
            reported.rows.is_empty(),
            "case \"setup\": a catalog statement answers no rows, got {:?}",
            reported.rows
        );
    }
}

/// A previous result answers a submission only while the age the submission asks for has not
/// passed since the RUN that produced that result — however many submissions were answered
/// out of it in between — and the first submission past it runs the statement again.
#[tokio::test]
async fn a_previous_result_leaves_the_window_measured_from_the_run_that_produced_it() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;
    let sql = format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id");
    let inside = reusing(&sql, Some(WINDOW_MINUTES));

    // The run that PRODUCES the result every submission below is considered against.
    let produced = answered(&router, "the run that produced the result", &inside).await;
    assert!(
        !produced.reused,
        "case \"the run that produced the result\": the first run of a statement reuses \
         nothing, got a reuse of {:?} rows",
        produced.rows
    );
    assert_eq!(
        produced.rows,
        first_rows(),
        "case \"the run that produced the result\": expected {:?}, got {:?}",
        first_rows(),
        produced.rows
    );
    assert!(
        produced.scanned > 0,
        "case \"the run that produced the result\": a run that read the data scanned some of \
         it, got {}",
        produced.scanned
    );

    // The same submission inside the window is answered out of that result.
    let served = answered(&router, "the same submission inside the window", &inside).await;
    assert!(
        served.reused,
        "case \"the same submission inside the window\": expected the previous result to \
         answer it, got a fresh run of {:?} rows",
        served.rows
    );
    assert_eq!(
        served.scanned, 0,
        "case \"the same submission inside the window\": a reused answer scanned nothing, got \
         {}",
        served.scanned
    );

    // A window of NO length at all is one no previous result is inside, so this submission
    // runs the statement rather than being answered out of what the runs above produced.
    let zero = answered(&router, "a window of no length at all", &reusing(&sql, Some(0))).await;
    assert!(
        !zero.reused,
        "case \"a window of no length at all\": no previous result is inside it, got a reuse \
         of {:?} rows",
        zero.rows
    );
    assert_eq!(
        zero.rows,
        first_rows(),
        "case \"a window of no length at all\": expected the data as it is now {:?}, got {:?}",
        first_rows(),
        zero.rows
    );

    // The data UNDER the query changes, so from here on a submission that really ran the
    // statement is observably different from one answered out of an earlier result.
    s3_put(
        &router,
        "the changed data",
        &format!("/{BUCKET}/{SOURCE}/rows.csv"),
        CHANGED_CSV,
    )
    .await;

    // And the result those runs produced leaves the window once the age it states has
    // passed since the run that produced it, however many submissions are answered out of it
    // meanwhile. The loop looks again until that happens: every look that is still answered
    // out of an earlier result serves the rows that result holds, and the first one that is
    // not reads the data as it is now.
    let looking_from = Instant::now();
    let mut looks = 0_u32;
    loop {
        let case = "the same submission once the age has passed since the run";
        let again = answered(&router, case, &inside).await;
        looks += 1;
        if !again.reused {
            assert_eq!(
                again.rows,
                changed_rows(),
                "case {case:?}: a submission the window no longer admits reads the data as it \
                 is now, expected {:?}, got {:?}",
                changed_rows(),
                again.rows
            );
            assert!(
                again.scanned > 0,
                "case {case:?}: such a run read the data, so it scanned some of it, got {}",
                again.scanned
            );
            break;
        }
        assert_eq!(
            again.rows,
            first_rows(),
            "case {case:?}: an answer out of the earlier result serves that result's rows, \
             expected {:?}, got {:?}",
            first_rows(),
            again.rows
        );
        assert!(
            looking_from.elapsed() < FRESH_AGAIN_DEADLINE,
            "case {case:?}: after {looks} submissions the window still admitted a result the \
             runs before the change produced, so the age is being measured against the \
             answers served out of it rather than against the run that produced it"
        );
        ::tokio::time::sleep(LOOK_AGAIN_INTERVAL).await;
    }
}
