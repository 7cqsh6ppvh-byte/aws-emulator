// SPDX-License-Identifier: CC0-1.0

//! The COLLECTION readings of Athena's SQL library over a column whose value is a structure:
//! what they answer, and the type each projected column reports.
//!
//! The rule under test: a function of Athena's array and map chapters is EVALUATED over the
//! collection the column holds — the size of an array or a map, an element by position, an
//! entry by key, whether a value is held, where it is held, the elements written out, the
//! extremes, the sorted elements and a map's keys and values — so a statement that calls one
//! settles SUCCEEDED and answers per row the value that collection holds, with the type each
//! call's own signature fixes (a count and a position are 64-bit integers, a test is a
//! boolean, the elements written out are character data) and the values deciding the rest.
//! None of them is passed through to the engine under the query layer, which carries no such
//! function.
//!
//! The rows of each table below differ along what the rule generalises over: which reading is
//! called, the kind of collection (an array, a map, a record), its size (one element, several,
//! an entry one record carries and the other does not), the element type (character data, a
//! whole number, a negative one), where the call sits in the statement (the select list, a
//! predicate, inside an aggregate) and the position or key addressed (the first, a later one,
//! one counted from the end, one outside the collection).
//!
//! Driven over the wire through the same router the emulator boots, with Athena, Glue and
//! Amazon S3 on ONE shared engine, so the table is registered through Athena's own DDL and
//! read from the objects Amazon S3 holds.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the table below keeps its data in.
const BUCKET: &str = "athena-nested-collections";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-nested-collections/results/";

/// The database the table below lives in.
const DATABASE: &str = "nested_collections";

/// The table every statement here reads.
const TABLE: &str = "documents";

/// Its one object: one JSON document per line, the two differing in the length of the array,
/// the sign of the record's number member and the entries the map holds.
const DATA: &str = concat!(
    r#"{"id":1,"tags":["red","green","blue"],"meta":{"k":"alpha","v":10},"#,
    r#""kv":{"a":1,"b":2}}"#,
    "\n",
    r#"{"id":2,"tags":["solo"],"meta":{"k":"beta","v":-3},"kv":{"a":7}}"#,
    "\n",
);

/// The serialization library the table is read by: one JSON document per line.
const JSON_SERDE: &str = "org.openx.data.jsonserde.JsonSerDe";

/// The columns the table declares, each with the type text the statement writes for it.
const COLUMNS: &[(&str, &str)] = &[
    ("id", "int"),
    ("tags", "array<string>"),
    ("meta", "struct<k:string,v:int>"),
    ("kv", "map<string,int>"),
];

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host reached it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// One row of the readings table: what the case is about, the statement, and the rows it must
/// answer, each cell as the value its `Datum` carries or `None` for a datum carrying none.
type ReadingCase<'c> = (&'c str, String, Vec<Vec<Option<&'c str>>>);

/// One row of the typing table: what the case is about, the statement, and the `(name, type)`
/// each column it projects must report.
type TypingCase<'c> = (&'c str, String, Vec<(&'c str, &'c str)>);

/// Each reading of Athena's collection chapters answers the value the column's own collection
/// holds, per row, for every row of the table.
#[tokio::test]
async fn a_collection_reading_answers_the_value_the_column_holds() {
    let router = emulator();
    seed(&router).await;

    // (case, the statement, the rows it must answer)
    let cases: Vec<ReadingCase<'_>> = vec![
        (
            "every kind of reading into the nested types at once",
            format!(
                "SELECT id, tags[1] AS first_tag, cardinality(tags) AS n_tags, \
                 meta.k AS meta_k, meta.v AS meta_v, kv['a'] AS kv_a \
                 FROM {TABLE} ORDER BY id"
            ),
            vec![
                vec![
                    Some("1"),
                    Some("red"),
                    Some("3"),
                    Some("alpha"),
                    Some("10"),
                    Some("1"),
                ],
                vec![
                    Some("2"),
                    Some("solo"),
                    Some("1"),
                    Some("beta"),
                    Some("-3"),
                    Some("7"),
                ],
            ],
        ),
        (
            "an array projected whole, which is one value",
            format!("SELECT id, tags FROM {TABLE} ORDER BY id"),
            vec![
                vec![Some("1"), Some("[red, green, blue]")],
                vec![Some("2"), Some("[solo]")],
            ],
        ),
        (
            "an array a reading answered, projected whole",
            format!("SELECT array_sort(tags) AS sorted FROM {TABLE} WHERE id = 1"),
            vec![vec![Some("[blue, green, red]")]],
        ),
        (
            "the size of a map",
            format!("SELECT cardinality(kv) AS n_kv FROM {TABLE} ORDER BY id"),
            vec![vec![Some("2")], vec![Some("1")]],
        ),
        (
            "an element counted from the end of the array",
            format!("SELECT element_at(tags, -1) AS last_tag FROM {TABLE} ORDER BY id"),
            vec![vec![Some("blue")], vec![Some("solo")]],
        ),
        (
            "a position outside the array",
            format!("SELECT element_at(tags, 9) AS beyond FROM {TABLE} ORDER BY id"),
            vec![vec![None], vec![None]],
        ),
        (
            "a map entry one document carries and the other does not",
            format!("SELECT element_at(kv, 'b') AS b FROM {TABLE} ORDER BY id"),
            vec![vec![Some("2")], vec![None]],
        ),
        (
            "whether the array holds a value",
            format!("SELECT contains(tags, 'green') AS has_green FROM {TABLE} ORDER BY id"),
            vec![vec![Some("true")], vec![Some("false")]],
        ),
        (
            "where the array holds a value",
            format!("SELECT array_position(tags, 'blue') AS at FROM {TABLE} ORDER BY id"),
            vec![vec![Some("3")], vec![Some("0")]],
        ),
        (
            "the elements written out with a delimiter",
            format!("SELECT array_join(tags, ',') AS joined FROM {TABLE} ORDER BY id"),
            vec![vec![Some("red,green,blue")], vec![Some("solo")]],
        ),
        (
            "the greatest and the least element",
            format!(
                "SELECT array_max(tags) AS greatest, array_min(tags) AS least \
                 FROM {TABLE} WHERE id = 1"
            ),
            vec![vec![Some("red"), Some("blue")]],
        ),
        (
            "the keys of a map",
            format!("SELECT map_keys(kv) AS keys FROM {TABLE} WHERE id = 2"),
            vec![vec![Some("[a]")]],
        ),
        (
            "the values of a map, sorted",
            format!("SELECT array_sort(map_values(kv)) AS sorted_values FROM {TABLE} WHERE id = 1"),
            vec![vec![Some("[1, 2]")]],
        ),
        (
            "a run of the array's elements",
            format!("SELECT slice(tags, 2, 2) AS middle FROM {TABLE} WHERE id = 1"),
            vec![vec![Some("[green, blue]")]],
        ),
        (
            "the repeats dropped from the elements",
            format!("SELECT array_distinct(tags) AS once FROM {TABLE} WHERE id = 2"),
            vec![vec![Some("[solo]")]],
        ),
        (
            "a reading inside an aggregate over every row",
            format!("SELECT sum(cardinality(tags)) AS tags_in_all FROM {TABLE}"),
            vec![vec![Some("4")]],
        ),
        (
            "a size in a predicate, which filters where the statement runs",
            format!("SELECT id FROM {TABLE} WHERE cardinality(tags) = 1"),
            vec![vec![Some("2")]],
        ),
        (
            "a map value in a predicate",
            format!("SELECT id FROM {TABLE} WHERE kv['a'] = 7"),
            vec![vec![Some("2")]],
        ),
        (
            "a test in a predicate",
            format!("SELECT id FROM {TABLE} WHERE contains(tags, 'red') ORDER BY id"),
            vec![vec![Some("1")]],
        ),
    ];

    // Started first, all of them, so the span a completion is owed after the submit is
    // waited out once rather than once per row.
    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (case, sql, _)) in cases.iter().enumerate() {
        started.push((index, start_query(&router, case, sql).await));
    }
    for (index, id) in &started {
        let (case, sql, expected) = &cases[*index];
        let rows = rows_of(&router, case, id).await;
        let expected: Vec<Vec<Option<String>>> = expected
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.map(ToString::to_string))
                    .collect()
            })
            .collect();
        assert_eq!(
            rows, expected,
            "case {case:?}: {sql} must answer {expected:?}, got {rows:?}"
        );
    }
}

/// Each projected column reports the type its own expression has: the type a call's signature
/// fixes whatever collection it was given, and the type of the values otherwise.
#[tokio::test]
async fn a_projected_reading_reports_the_type_its_expression_has() {
    let router = emulator();
    seed(&router).await;

    // (case, the statement, the `(name, type)` of each column it projects)
    let cases: Vec<TypingCase<'_>> = vec![
        (
            "a size, an element, a record's members and a map's entry",
            format!(
                "SELECT id, tags[1] AS first_tag, cardinality(tags) AS n_tags, \
                 meta.k AS meta_k, meta.v AS meta_v, kv['a'] AS kv_a \
                 FROM {TABLE} ORDER BY id"
            ),
            vec![
                ("id", "integer"),
                ("first_tag", "varchar"),
                ("n_tags", "bigint"),
                ("meta_k", "varchar"),
                ("meta_v", "integer"),
                ("kv_a", "integer"),
            ],
        ),
        (
            "a test, a position and the elements written out",
            format!(
                "SELECT contains(tags, 'red') AS has_red, \
                 array_position(tags, 'red') AS at_red, \
                 array_join(tags, '|') AS joined FROM {TABLE} WHERE id = 1"
            ),
            vec![
                ("has_red", "boolean"),
                ("at_red", "bigint"),
                ("joined", "varchar"),
            ],
        ),
        (
            "an array projected whole, typed by the collection it is",
            format!("SELECT id, tags FROM {TABLE} ORDER BY id"),
            vec![("id", "integer"), ("tags", "array")],
        ),
        (
            "a reading whose own result is an array",
            format!(
                "SELECT array_sort(tags) AS sorted, map_keys(kv) AS keys \
                 FROM {TABLE} WHERE id = 1"
            ),
            vec![("sorted", "array"), ("keys", "array")],
        ),
        (
            "the size of a map, which is a count like an array's",
            format!("SELECT cardinality(kv) AS n_kv FROM {TABLE} WHERE id = 1"),
            vec![("n_kv", "bigint")],
        ),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (case, sql, _)) in cases.iter().enumerate() {
        started.push((index, start_query(&router, case, sql).await));
    }
    for (index, id) in &started {
        let (case, sql, expected) = &cases[*index];
        let reported = column_info_of(&router, case, id).await;
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(name, named)| ((*name).to_string(), (*named).to_string()))
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: {sql} must type its columns {expected:?}, got {reported:?}"
        );
    }
}

/// A reading over something that is NO collection fails the query rather than answering a
/// value: the call is evaluated, so a value it cannot read is a failure of the statement.
#[tokio::test]
async fn a_reading_over_something_that_is_no_collection_fails_the_query() {
    let router = emulator();
    seed(&router).await;

    // (case, the statement). The rows differ along the reading called and what it was handed:
    // a character column, a whole-number column, and a map reading over an array.
    let cases: Vec<(&str, String)> = vec![
        (
            "the size of a record's character member",
            format!("SELECT cardinality(meta.k) AS bad FROM {TABLE} WHERE id = 1"),
        ),
        (
            "the size of a whole-number column",
            format!("SELECT cardinality(id) AS bad FROM {TABLE} WHERE id = 1"),
        ),
        (
            "the keys of an array",
            format!("SELECT map_keys(tags) AS bad FROM {TABLE} WHERE id = 1"),
        ),
    ];

    let mut started: Vec<(usize, String)> = Vec::new();
    for (index, (case, sql)) in cases.iter().enumerate() {
        started.push((index, start_query(&router, case, sql).await));
    }
    for (index, id) in &started {
        let (case, sql) = &cases[*index];
        let status = settled_status(&router, case, id).await;
        assert_eq!(
            status["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {case:?}: {sql} must fail, got {status}"
        );
    }
}

/// The data the statement SCANNED is the object data it read: a statement over this table
/// reads the one object whole, so what it reports scanning is that object's own bytes.
#[tokio::test]
async fn a_reading_reports_the_object_data_its_statement_scanned() {
    let router = emulator();
    seed(&router).await;

    let id = start_query(
        &router,
        "the scan",
        &format!("SELECT cardinality(tags) AS n_tags FROM {TABLE} ORDER BY id"),
    )
    .await;
    let status = settled_status(&router, "the scan", &id).await;
    assert_eq!(
        status["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case \"the scan\": the statement must succeed, got {status}"
    );
    let execution = athena_ok(
        &router,
        "the scan",
        "GetQueryExecution",
        &json!({ "QueryExecutionId": id }),
    )
    .await;
    let scanned = execution["QueryExecution"]["Statistics"]["DataScannedInBytes"].as_i64();
    assert_eq!(
        scanned,
        Some(i64::try_from(DATA.len()).unwrap_or(i64::MAX)),
        "case \"the scan\": the read must report the object's own bytes, got {execution}"
    );
}

/// Athena, Glue and Amazon S3 mounted on ONE shared engine, the way the router mounts every
/// service.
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

/// The bucket, the object and the catalog table every statement here reads — the table
/// through Athena's own DDL, so what is asserted is that the DDL performs it.
async fn seed(router: &MultiServiceRouter) {
    s3_put(router, &format!("/{BUCKET}"), "").await;
    s3_put(router, &format!("/{BUCKET}/{TABLE}/rows.json"), DATA).await;
    let columns = COLUMNS
        .iter()
        .map(|(name, data_type)| format!("{name} {data_type}"))
        .collect::<Vec<String>>()
        .join(", ");
    for sql in [
        format!("CREATE DATABASE {DATABASE}"),
        format!(
            "CREATE EXTERNAL TABLE {DATABASE}.{TABLE} ({columns}) \
             ROW FORMAT SERDE '{JSON_SERDE}' LOCATION 's3://{BUCKET}/{TABLE}/'"
        ),
    ] {
        let status = settled_status_of(router, "setup", &sql).await;
        assert_eq!(
            status["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "setup: {sql} must succeed, got {status}"
        );
    }
}

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key
/// the router claims a request by. Nothing is verified: this harness turns request
/// authentication off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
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

/// One Athena call that must succeed.
async fn athena_ok(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = call(router, "athena", "AmazonAthena", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// Write one object at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, path: &str, body: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "writing s3://{path} must succeed, got {}",
        response.status()
    );
}

/// Start `sql` and answer the `QueryExecutionId` it minted.
async fn start_query(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
    let answer = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    answer["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {answer}"))
        .to_string()
}

/// The `Status` the execution `id` settles in, polled until it is terminal — the condition
/// is what is waited on, never a fixed time.
async fn settled_status(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let started = Instant::now();
    loop {
        let body = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let reported = body["QueryExecution"]["Status"].clone();
        let state = reported["State"].as_str().unwrap_or_default().to_string();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            return reported;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the execution never reached a terminal state, last saw {reported}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Start `sql` and answer the `Status` it settles in, for a statement nothing else waits
/// beside.
async fn settled_status_of(router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
    let id = start_query(router, case, sql).await;
    settled_status(router, case, &id).await
}

/// Require the execution `id` SUCCEEDED, and answer its result set.
async fn result_set_of(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let status = settled_status(router, case, id).await;
    assert_eq!(
        status["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: the statement must succeed, got {status}"
    );
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    body["ResultSet"].clone()
}

/// The data rows of the execution `id` — the label row a DML result set opens with dropped,
/// and `None` for a datum carrying no value.
async fn rows_of(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
) -> Vec<Vec<Option<String>>> {
    result_set_of(router, case, id).await["Rows"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
                .collect()
        })
        .collect()
}

/// The `(name, type)` each column of the execution `id`'s result set reports.
async fn column_info_of(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
) -> Vec<(String, String)> {
    result_set_of(router, case, id).await["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|column| {
            (
                column["Name"].as_str().unwrap_or_default().to_string(),
                column["Type"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}
