// SPDX-License-Identifier: CC0-1.0

//! What Athena answers for an aggregate over a JOIN of Data Catalog tables, driven end to end
//! over the wire through the same router the emulator boots.
//!
//! THE RULE UNDER TEST: how many rows an inner equi-join has is decided by the join key alone —
//! a key value both sides hold contributes the PRODUCT of the rows each side holds for it, and a
//! value only one side holds (a NULL key among them, which is equal to nothing) contributes
//! none — so a `count` of the rows of such a join is the sum of those products, whatever the key
//! expression is and however large the relations are. A query whose answer is that count is
//! answered rather than left enumerating pairs, and every aggregate that is NOT the join's row
//! count — a count of one column's non-null values, a count under a predicate, a count over an
//! outer join — keeps its own value.
//!
//! Each suite asserts the rule over a TABLE of inputs: the rows differ along the shape of the
//! key (a bare column, a computed value), which side of the equality each relation is written
//! on, whether the relations are the same table or two, how the count is written, and what else
//! the statement carries. Every small case's expected count is computed in the test from the
//! stored rows themselves — the direct definition of the join — rather than written out, so what
//! is asserted is the join's own cardinality and not one recorded number.
//!
//! Athena, Glue and Amazon S3 are mounted on ONE shared engine and driven over the wire the
//! production front door uses, so what is asserted is what an SDK client observes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket every table here keeps its objects in.
const BUCKET: &str = "athena-join-data";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-join-data/results/";

/// The database every table here lives in.
const DATABASE: &str = "join_lake";

/// The table on the left of every two-table join below.
const LEFT: &str = "lhs";

/// The table on the right of it.
const RIGHT: &str = "rhs";

/// The table the large join reads, which both of its sides read.
const WIDE: &str = "wide";

/// How many rows [`WIDE`] holds.
///
/// Large enough that the PAIRS of its self-join are far more than an engine that builds them
/// one at a time gets through in the time one run is given, and small enough that grouping its
/// rows by the join key is one quick pass over each side: what the suite asserts is that the
/// count is answered at all, and with the right value.
const WIDE_ROWS: i64 = 40_000;

/// How many groups the large join's key has: the key is each row's id modulo this.
const WIDE_KEY_GROUPS: i64 = 8;

/// The rows [`LEFT`] holds: an id, the join key, and a note that is absent for two of them —
/// so a count of the notes a join answers for is not the count of its rows.
const LEFT_ROWS: &[(i64, &str, Option<&str>)] = &[
    (1, "alpha", Some("first")),
    (2, "alpha", None),
    (3, "beta", Some("third")),
    (4, "gamma", Some("fourth")),
    (5, "alpha", Some("fifth")),
    (6, "beta", None),
];

/// The rows [`RIGHT`] holds: the join key and a label. One row's key is absent, which is a key
/// equal to nothing, and one names a key the left table does not hold.
const RIGHT_ROWS: &[(Option<&str>, &str)] = &[
    (Some("alpha"), "x"),
    (Some("alpha"), "y"),
    (Some("beta"), "z"),
    (Some("delta"), "w"),
    (None, "n"),
];

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host got there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The value one case's join key is fixed to on one side, which reads no column of it: an id
/// [`LEFT_ROWS`] carries, so the join keeps rows rather than none.
const CONSTANT_KEY: i64 = 3;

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
/// service: the catalog Glue holds is the catalog Athena resolves against, and the objects
/// Amazon S3 holds are the data Athena reads.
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
        engine,
    ));
    router
}

/// One awsJson1_1 call to `service`, and its HTTP status and parsed body.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    target: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target}.{operation}"))
        .header("authorization", authorization(service))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Athena call that must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "athena", "AmazonAthena", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// One Glue call that must answer 200.
async fn glue_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answer) = call(router, "glue", "AWSGlue", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Glue {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// Write one object into [`BUCKET`], whose bytes are what a table's location then holds.
async fn put_object(router: &MultiServiceRouter, case: &str, key: &str, body: Vec<u8>) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("/{BUCKET}/{key}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: writing s3://{BUCKET}/{key} must succeed, got {}",
        response.status()
    );
}

/// Create the bucket and the database the tables below live in.
async fn given_bucket_and_database(router: &MultiServiceRouter, case: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("/{BUCKET}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: creating s3://{BUCKET} must succeed, got {}",
        response.status()
    );
    glue_ok(
        router,
        case,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
}

/// Register `table` over the delimited-text objects under its own prefix, declaring `columns`
/// as `(name, Hive type)`.
async fn given_text_table(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    columns: &[(&str, &str)],
) {
    glue_ok(
        router,
        case,
        "CreateTable",
        &json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": table,
                "TableType": "EXTERNAL_TABLE",
                "StorageDescriptor": {
                    "Location": format!("s3://{BUCKET}/{table}/"),
                    "Columns": columns
                        .iter()
                        .map(|(name, hive)| json!({ "Name": name, "Type": hive }))
                        .collect::<Vec<Value>>(),
                    "InputFormat": "org.apache.hadoop.mapred.TextInputFormat",
                    "OutputFormat":
                        "org.apache.hadoop.hive.ql.io.HiveIgnoreKeyTextOutputFormat",
                    "SerdeInfo": {
                        "SerializationLibrary":
                            "org.apache.hadoop.hive.serde2.lazy.LazySimpleSerDe",
                        "Parameters": { "field.delim": "," },
                    },
                },
            },
        }),
    )
    .await;
}

/// Hive's own text for a field that carries NO value, which is how a NULL is stored in a
/// delimited-text object.
const NULL_TEXT: &str = "\\N";

/// Start `sql` and answer the `QueryExecutionId` it minted.
async fn start(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let started = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE, "Catalog": "awsdatacatalog" },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {started}"))
        .to_string()
}

/// Poll `id` until it is terminal and answer its `QueryExecution`.
///
/// The CONDITION is what is waited on, not a span: every look asks the service what state the
/// execution is in, and the deadline is far above what a completion is due after, so a loaded
/// host cannot turn a slow run into a failure.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let body = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let execution = body["QueryExecution"].clone();
        let state = execution["Status"]["State"].as_str().unwrap_or_default();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            return execution;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the execution never reached a terminal state, last saw {execution}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The single number the execution `id` answered with: it must have SUCCEEDED, and its result
/// set must be the label row and one data row of one column.
async fn counted(router: &MultiServiceRouter, case: &str, execution: &Value, id: &str) -> i64 {
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: the count must be answered, got {}",
        execution["Status"]
    );
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 10 }),
    )
    .await;
    let rows = body["ResultSet"]["Rows"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let answered = rows
        .get(1)
        .and_then(|row| row["Data"][0]["VarCharValue"].as_str())
        .unwrap_or_else(|| panic!("case {case:?}: expected one data row, got {body}"));
    answered
        .parse()
        .unwrap_or_else(|_| panic!("case {case:?}: expected a number, got {answered:?}"))
}

/// How many rows the inner equi-join of two row sets has, by the definition of the join: the
/// pairs whose keys are both present and equal.
///
/// This is what the service's answer is compared against — the join built one pair at a time,
/// here in the test, over the same rows the tables hold.
fn joined_pairs<L, R>(
    left: &[L],
    right: &[R],
    key_left: impl Fn(&L) -> Option<String>,
    key_right: impl Fn(&R) -> Option<String>,
) -> i64 {
    let mut pairs = 0i64;
    for row in left {
        let Some(key) = key_left(row) else {
            continue;
        };
        for other in right {
            if key_right(other).as_deref() == Some(key.as_str()) {
                pairs += 1;
            }
        }
    }
    pairs
}

/// Create the bucket, the database and the two small tables, and answer how many BYTES each
/// one's single object holds — which is the data a read of it scans.
async fn given_the_small_tables(router: &MultiServiceRouter, case: &str) -> (i64, i64) {
    given_bucket_and_database(router, case).await;
    given_text_table(
        router,
        case,
        LEFT,
        &[("id", "int"), ("grp", "string"), ("note", "string")],
    )
    .await;
    given_text_table(router, case, RIGHT, &[("ref", "string"), ("label", "string")]).await;
    let left_csv: String = LEFT_ROWS
        .iter()
        .map(|(id, grp, note)| format!("{id},{grp},{}\n", note.unwrap_or(NULL_TEXT)))
        .collect();
    let right_csv: String = RIGHT_ROWS
        .iter()
        .map(|(reference, label)| format!("{},{label}\n", reference.unwrap_or(NULL_TEXT)))
        .collect();
    let sizes = (left_csv.len() as i64, right_csv.len() as i64);
    put_object(router, case, &format!("{LEFT}/rows.csv"), left_csv.into_bytes()).await;
    put_object(
        router,
        case,
        &format!("{RIGHT}/rows.csv"),
        right_csv.into_bytes(),
    )
    .await;
    sizes
}

/// RULE: a `count` of the rows of an inner equi-join is the sum over the key values both sides
/// hold of the product of the rows each holds for it, and an aggregate that is not that row
/// count keeps its own value.
///
/// The rows differ along the key's shape, the side each relation's key is written on, whether
/// the two sides are one table or two, how the count is written, and what else the statement
/// carries.
#[tokio::test]
async fn a_count_over_an_equi_join_is_the_joins_own_row_count() {
    let case = "a count over an equi-join";
    let router = emulator();
    given_the_small_tables(&router, case).await;

    // Each expectation is the join itself, built pair by pair over the rows the tables hold.
    let on_key = joined_pairs(
        LEFT_ROWS,
        RIGHT_ROWS,
        |(_, grp, _)| Some((*grp).to_string()),
        |(reference, _)| reference.map(str::to_string),
    );
    let self_on_key = joined_pairs(
        LEFT_ROWS,
        LEFT_ROWS,
        |(_, grp, _)| Some((*grp).to_string()),
        |(_, grp, _)| Some((*grp).to_string()),
    );
    let on_computed = joined_pairs(
        LEFT_ROWS,
        LEFT_ROWS,
        |(id, _, _)| Some((id % 3).to_string()),
        |(id, _, _)| Some((id % 3).to_string()),
    );
    let on_no_shared_value = joined_pairs(
        LEFT_ROWS,
        RIGHT_ROWS,
        |(_, grp, _)| Some((*grp).to_string()),
        |(_, label)| Some((*label).to_string()),
    );
    // The same join, narrowed by a predicate on one side: a count under a predicate is the
    // count of the pairs the predicate keeps.
    let on_key_above_three = joined_pairs(
        LEFT_ROWS,
        RIGHT_ROWS,
        |(id, grp, _)| (*id > 3).then(|| (*grp).to_string()),
        |(reference, _)| reference.map(str::to_string),
    );
    // A count of ONE COLUMN's values over the join counts the pairs whose value is there.
    let notes_over_the_join = joined_pairs(
        LEFT_ROWS,
        RIGHT_ROWS,
        |(_, grp, note)| note.map(|_| (*grp).to_string()),
        |(reference, _)| reference.map(str::to_string),
    );
    // A key side that reads no column is one group holding every row of its side, so the join
    // keeps the rows of the other side that equal that constant, paired with all of them.
    let on_a_constant = joined_pairs(
        LEFT_ROWS,
        RIGHT_ROWS,
        |(id, _, _)| Some(id.to_string()),
        |_| Some(CONSTANT_KEY.to_string()),
    );
    // An OUTER join keeps the rows that matched nothing, one row each.
    let unmatched_left = LEFT_ROWS
        .iter()
        .filter(|(_, grp, _)| {
            !RIGHT_ROWS
                .iter()
                .any(|(reference, _)| *reference == Some(*grp))
        })
        .count() as i64;

    // (case, the statement, the count it must answer)
    let cases: Vec<(&str, String, i64)> = vec![
        (
            "a bare column key, each side a table of its own",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            on_key,
        ),
        (
            "the right side's key written first",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON b.ref = a.grp"
            ),
            on_key,
        ),
        (
            "INNER JOIN written out, and the count aliased",
            format!(
                "SELECT count(*) AS pairs FROM \"{DATABASE}\".\"{LEFT}\" a \
                 INNER JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            on_key,
        ),
        (
            "the count written as a count of a literal",
            format!(
                "SELECT count(1) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            on_key,
        ),
        (
            "one table joined to itself on a bare column",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{LEFT}\" b ON a.grp = b.grp"
            ),
            self_on_key,
        ),
        (
            "a computed key on both sides",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{LEFT}\" b ON a.id % 3 = b.id % 3"
            ),
            on_computed,
        ),
        (
            "a key the two sides share no value of",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.label"
            ),
            on_no_shared_value,
        ),
        (
            "a key side that reads no column at all",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.id = {CONSTANT_KEY}"
            ),
            on_a_constant,
        ),
        (
            "a predicate beside the join",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref WHERE a.id > 3"
            ),
            on_key_above_three,
        ),
        (
            "a count of one column's values rather than of the rows",
            format!(
                "SELECT count(a.note) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            notes_over_the_join,
        ),
        (
            "a LEFT JOIN, whose unmatched rows are rows of the answer",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 LEFT JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            on_key + unmatched_left,
        ),
    ];

    // Every row's query is started before any of them is read back, so the span a completion
    // is owed after elapses once for the whole table instead of once per row.
    let mut started: Vec<(&str, String, i64)> = Vec::new();
    for (case, sql, expected) in &cases {
        started.push((case, start(&router, case, sql).await, *expected));
    }
    for (case, id, expected) in &started {
        let execution = settled(&router, case, id).await;
        let answered = counted(&router, case, &execution, id).await;
        assert_eq!(
            answered, *expected,
            "case {case:?}: expected the count {expected}, got {answered}"
        );
    }
}

/// RULE: the count of an inner equi-join follows from the key's group counts, so a join whose
/// PAIRS are far more numerous than one run could build is still answered — with the count the
/// key's groups give it, and with the data both of its sides read reported as scanned.
#[tokio::test]
async fn the_count_of_a_large_equi_join_is_answered_from_the_keys_groups() {
    let case = "the count of a large equi-join";
    let router = emulator();
    given_bucket_and_database(&router, case).await;
    given_text_table(&router, case, WIDE, &[("id", "int")]).await;
    let rows: String = (0..WIDE_ROWS).map(|id| format!("{id}\n")).collect();
    let object_bytes = rows.len() as i64;
    put_object(&router, case, &format!("{WIDE}/rows.csv"), rows.into_bytes()).await;

    // The key is each row's id modulo the group count, so every group holds the same number of
    // rows and the join's cardinality is the sum of the squares of those counts.
    let per_group = WIDE_ROWS / WIDE_KEY_GROUPS;
    let expected = WIDE_KEY_GROUPS * per_group * per_group;
    let sql = format!(
        "SELECT count(*) FROM \"{DATABASE}\".\"{WIDE}\" a JOIN \"{DATABASE}\".\"{WIDE}\" b \
         ON a.id % {WIDE_KEY_GROUPS} = b.id % {WIDE_KEY_GROUPS}"
    );
    let id = start(&router, case, &sql).await;
    let execution = settled(&router, case, &id).await;
    let answered = counted(&router, case, &execution, &id).await;
    assert_eq!(
        answered, expected,
        "case {case:?}: expected the count {expected}, got {answered}"
    );
    // Both sides of the join read the table, so the data the query scanned is its object twice
    // over.
    let scanned = execution["Statistics"]["DataScannedInBytes"]
        .as_i64()
        .unwrap_or_default();
    assert_eq!(
        scanned,
        2 * object_bytes,
        "case {case:?}: expected the join to scan {} bytes, got {scanned}",
        2 * object_bytes
    );
}

/// RULE: the data a query scanned is what every read in its plan went through, so a relation
/// the statement reads more than once is scanned once per read — and a statement reading two
/// relations scans the data of each.
///
/// The rows differ along how many times one relation is read and how many relations are read.
#[tokio::test]
async fn the_data_a_query_scanned_counts_every_read_of_a_relation() {
    let case = "the data a query scanned";
    let router = emulator();
    let (left_bytes, right_bytes) = given_the_small_tables(&router, case).await;

    // (case, the statement, the data it must report scanning)
    let cases: Vec<(&str, String, i64)> = vec![
        (
            "one read of one relation",
            format!("SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\""),
            left_bytes,
        ),
        (
            "one relation read on both sides of a join",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{LEFT}\" b ON a.grp = b.grp"
            ),
            2 * left_bytes,
        ),
        (
            "one relation read three times",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{LEFT}\" b ON a.grp = b.grp \
                 JOIN \"{DATABASE}\".\"{LEFT}\" c ON c.grp = a.grp"
            ),
            3 * left_bytes,
        ),
        (
            "two relations, one read each",
            format!(
                "SELECT count(*) FROM \"{DATABASE}\".\"{LEFT}\" a \
                 JOIN \"{DATABASE}\".\"{RIGHT}\" b ON a.grp = b.ref"
            ),
            left_bytes + right_bytes,
        ),
    ];

    let mut started: Vec<(&str, String, i64)> = Vec::new();
    for (case, sql, expected) in &cases {
        started.push((case, start(&router, case, sql).await, *expected));
    }
    for (case, id, expected) in &started {
        let execution = settled(&router, case, id).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "case {case:?}: the count must be answered, got {}",
            execution["Status"]
        );
        let scanned = execution["Statistics"]["DataScannedInBytes"]
            .as_i64()
            .unwrap_or_default();
        assert_eq!(
            scanned, *expected,
            "case {case:?}: expected {expected} bytes scanned, got {scanned}"
        );
    }
}
