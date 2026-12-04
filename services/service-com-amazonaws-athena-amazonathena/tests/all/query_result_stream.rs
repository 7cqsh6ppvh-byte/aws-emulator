// SPDX-License-Identifier: CC0-1.0

//! What a read of one query execution's RESULT STREAM answers.
//!
//! THE RULES UNDER TEST, from `GetQueryResultStream`: it "returns query results as a raw binary
//! stream for a single query execution", "stream[ing] the raw result data in Apache Arrow
//! Inter-Process Communication (IPC) Stream format without transformation" — so
//!
//! * the stream is a decodable Arrow IPC stream whose schema names the result set's own columns
//!   and whose rows are the values that result set holds, value for value, with a value that is
//!   absent carried as a null rather than as empty text;
//! * the stream and the PAGED read of the same execution (`GetQueryResults`) report one result
//!   set: the same columns, and the same data rows;
//! * a `Range` ("an optional byte range header. Format: bytes=N-M. When specified, returns HTTP
//!   206 with the requested byte slice") names a slice of those bytes, answered `206` with the
//!   `Content-Range` of the slice it carries, and a range naming no byte of the stream is
//!   refused `416` (`RangeNotSatisfiableException`);
//! * an id no execution was minted under, and an execution with no readable result, are refused
//!   exactly as the paged read refuses them.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: how many
//! columns the statement produces, how many rows, whether a value is absent, which class of
//! statement ran, and which form of byte range was asked for.
//!
//! Every call goes over the wire this service speaks (`restJson1`, the method and URI the model
//! binds each operation to) through the same router the emulator boots.

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::ops::get_query_result_stream::{
    ACCEPT_RANGES, RESULT_STREAM_CONTENT_TYPE,
};
use service_com_amazonaws_athena_amazonathena::state::{
    query_execution_not_found, results_not_readable, ERROR_CODE_INVALID_QUERY_EXECUTION_STATE,
    ERROR_CODE_QUERY_EXECUTION_NOT_FOUND, QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

use arrow_array::Array;

use crate::harness::{
    assert_refusal, call, call_bytes, error_code, message, router, settled, start,
};

/// Where these queries write their results: a bucket the shared harness holds, so a submission
/// has a location it can verify.
const OUTPUT_LOCATION: &str = "s3://athena-results/result-stream/";

/// The metadata key each Arrow field carries its column's Athena type under. Written out here
/// rather than read from the crate, so what is pinned is the key the wire carries.
const ATHENA_TYPE_METADATA: &str = "athena:type";

/// One submission of `sql`, writing its results where these suites write them.
fn query(sql: &str) -> Value {
    json!({
        "QueryString": sql,
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
    })
}

/// One column of a decoded stream: its name, whether the schema admits a null in it, and the
/// Athena type its field metadata names.
#[derive(Debug, PartialEq, Eq)]
struct Column {
    name: String,
    nullable: bool,
    athena_type: String,
}

/// One decoded Arrow IPC stream: its columns and its rows, each value the text that column held
/// or `None` for a value that was absent.
#[derive(Debug)]
struct Stream {
    columns: Vec<Column>,
    rows: Vec<Vec<Option<String>>>,
}

/// Decode `bytes` as an Arrow IPC stream, through the Arrow implementation of that format — so
/// what the assertions read is what any Arrow client reads.
fn decoded(case: &str, bytes: &[u8]) -> Stream {
    let mut reader =
        arrow_ipc::reader::StreamReader::try_new(std::io::Cursor::new(bytes.to_vec()), None)
            .unwrap_or_else(|error| {
                panic!("case {case:?}: the answer must be an Arrow IPC stream, got {error}")
            });
    let schema = reader.schema();
    let columns: Vec<Column> = schema
        .fields()
        .iter()
        .map(|field| Column {
            name: field.name().clone(),
            nullable: field.is_nullable(),
            athena_type: field
                .metadata()
                .get(ATHENA_TYPE_METADATA)
                .cloned()
                .unwrap_or_default(),
        })
        .collect();

    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    for batch in reader.by_ref() {
        let batch = batch.unwrap_or_else(|error| {
            panic!("case {case:?}: every record batch of the stream must decode, got {error}")
        });
        for index in 0..batch.num_rows() {
            let mut row: Vec<Option<String>> = Vec::with_capacity(batch.num_columns());
            for column in batch.columns() {
                let text = column
                    .as_any()
                    .downcast_ref::<arrow_array::StringArray>()
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: every column must be an Arrow UTF-8 column, got \
                             {:?}",
                            column.data_type()
                        )
                    });
                row.push((!text.is_null(index)).then(|| text.value(index).to_string()));
            }
            rows.push(row);
        }
    }
    Stream { columns, rows }
}

/// Read the whole stream of the execution `id`: its status, its headers and its bytes.
async fn stream_of(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
) -> (smithy_server_runtime::http::HeaderMap, Vec<u8>) {
    let (status, headers, body) = call_bytes(
        router,
        "GetQueryResultStream",
        &json!({ "QueryExecutionId": id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the whole stream must be served with HTTP 200, got {status}"
    );
    (headers, body)
}

/// One response header, or the empty string where the response carries none.
fn header(headers: &smithy_server_runtime::http::HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string()
}

/// Run `sql` to a terminal state and answer the execution id, asserting the state it reached.
async fn settled_query(router: &MultiServiceRouter, case: &str, sql: &str, state: &str) -> String {
    let id = start(router, &query(sql)).await;
    let found = settled(router, &id).await;
    assert_eq!(
        found["Status"]["State"].as_str(),
        Some(state),
        "case {case:?}: the statement must reach {state}, got {found}"
    );
    id
}

/// One row of the result-content table: a statement, and the columns and rows its stream must
/// carry.
struct ContentCase {
    case: &'static str,
    sql: &'static str,
    /// The column names, in order.
    columns: Vec<&'static str>,
    /// The rows, each value the text the column held or `None` for an absent one.
    rows: Vec<Vec<Option<&'static str>>>,
}

/// RULE: the stream carries the result set's own columns and rows — the names the result
/// metadata gives the columns, and each row's values in order, an absent value as a null.
#[tokio::test]
async fn the_result_stream_carries_the_columns_and_rows_of_the_result_set() {
    let router = router();

    // The rows differ along what the rule generalises over: how many columns the statement
    // produces, how many rows, and whether a value is there at all.
    let cases = vec![
        ContentCase {
            case: "one column and one row",
            sql: "SELECT 1 AS n",
            columns: vec!["n"],
            rows: vec![vec![Some("1")]],
        },
        ContentCase {
            case: "two columns and three rows",
            sql: "SELECT 1 AS id, 'desk' AS label UNION ALL SELECT 2, 'lamp' \
                  UNION ALL SELECT 3, 'rug' ORDER BY id",
            columns: vec!["id", "label"],
            rows: vec![
                vec![Some("1"), Some("desk")],
                vec![Some("2"), Some("lamp")],
                vec![Some("3"), Some("rug")],
            ],
        },
        ContentCase {
            case: "a row carrying no value in one of its columns",
            sql: "SELECT 1 AS id, NULL AS maybe",
            columns: vec!["id", "maybe"],
            rows: vec![vec![Some("1"), None]],
        },
        ContentCase {
            case: "one column and five rows",
            sql: "SELECT n FROM (SELECT 1 AS n UNION ALL SELECT 2 UNION ALL SELECT 3 \
                  UNION ALL SELECT 4 UNION ALL SELECT 5) ORDER BY n",
            columns: vec!["n"],
            rows: vec![
                vec![Some("1")],
                vec![Some("2")],
                vec![Some("3")],
                vec![Some("4")],
                vec![Some("5")],
            ],
        },
    ];

    let mut started: Vec<(&ContentCase, String)> = Vec::new();
    for case in &cases {
        started.push((
            case,
            settled_query(&router, case.case, case.sql, QUERY_STATE_SUCCEEDED).await,
        ));
    }

    for (case, id) in &started {
        let name = case.case;
        let (headers, bytes) = stream_of(&router, name, id).await;
        assert_eq!(
            header(&headers, "content-type"),
            RESULT_STREAM_CONTENT_TYPE,
            "case {name:?}: the stream must be served as the Arrow IPC stream type"
        );
        assert_eq!(
            header(&headers, "accept-ranges"),
            ACCEPT_RANGES,
            "case {name:?}: the whole-stream answer must say it accepts byte ranges"
        );
        assert_eq!(
            header(&headers, "content-range"),
            "",
            "case {name:?}: an answer carrying the whole stream reports no content range"
        );

        let stream = decoded(name, &bytes);
        let names: Vec<&str> = stream
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .collect();
        assert_eq!(
            names, case.columns,
            "case {name:?}: expected the columns {:?}, got {:?}",
            case.columns, stream.columns
        );
        let expected: Vec<Vec<Option<String>>> = case
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|value| value.map(ToString::to_string))
                    .collect()
            })
            .collect();
        assert_eq!(
            stream.rows, expected,
            "case {name:?}: expected the rows {expected:?}, got {:?}",
            stream.rows
        );

        // Each column's own Athena type travels with it, so a client reading the stream reads
        // the same type the result metadata reports.
        let (status, paged) = call(
            &router,
            "GetQueryResults",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {name:?}: the paged read must answer 200, got {status} with {paged}"
        );
        let reported = paged["ResultSet"]["ResultSetMetadata"]["ColumnInfo"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for (column, info) in stream.columns.iter().zip(&reported) {
            assert_eq!(
                column.athena_type.as_str(),
                info["Type"].as_str().unwrap_or_default(),
                "case {name:?}: the column {:?} must carry the Athena type the metadata \
                 reports, got {info}",
                column.name
            );
        }
    }
}

/// RULE: the stream and the paged read report ONE result set — the same columns in the same
/// order, and the same data rows — whatever class of statement ran.
#[tokio::test]
async fn the_result_stream_and_the_paged_read_report_the_same_result_set() {
    let router = router();

    // (case, the statement, the terminal state it reaches). The rows differ along the CLASS of
    // statement: one whose results are rows, one whose result is a count, and the two whose
    // result is the engine's text output — a statement that defines something and one that
    // describes it.
    let cases: Vec<(&str, &str, &str)> = vec![
        ("a projection", "SELECT 1 AS n, 'two' AS t", QUERY_STATE_SUCCEEDED),
        (
            "a projection of several rows",
            "SELECT n FROM (SELECT 2 AS n UNION ALL SELECT 1) ORDER BY n",
            QUERY_STATE_SUCCEEDED,
        ),
        (
            "a statement that defines a database",
            "CREATE DATABASE result_stream_db",
            QUERY_STATE_SUCCEEDED,
        ),
        (
            "a statement that lists the databases",
            "SHOW DATABASES",
            QUERY_STATE_SUCCEEDED,
        ),
    ];

    let mut started: Vec<(&str, String)> = Vec::new();
    for (case, sql, state) in &cases {
        started.push((case, settled_query(&router, case, sql, state).await));
    }

    for (case, id) in &started {
        let (_, bytes) = stream_of(&router, case, id).await;
        let stream = decoded(case, &bytes);

        let (status, paged) = call(
            &router,
            "GetQueryResults",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the paged read must answer 200, got {status} with {paged}"
        );
        let reported: Vec<String> = paged["ResultSet"]["ResultSetMetadata"]["ColumnInfo"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|info| info["Name"].as_str().unwrap_or_default().to_string())
            .collect();
        let names: Vec<String> = stream
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        assert_eq!(
            names, reported,
            "case {case:?}: the stream's columns must be the result set's own, got {names:?} \
             against {reported:?}"
        );

        let paged_rows: Vec<Vec<Option<String>>> = paged["ResultSet"]["Rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|row| {
                row["Data"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .map(|datum| datum["VarCharValue"].as_str().map(ToString::to_string))
                    .collect()
            })
            .collect();
        // The paged form of a row-producing statement PREPENDS one row of column labels; the
        // stream names the columns in its schema instead, so it carries the data rows alone.
        let dropped = paged_rows.len().saturating_sub(stream.rows.len());
        assert!(
            dropped <= 1,
            "case {case:?}: the stream must carry every data row the paged read reports, got \
             {} against {}",
            stream.rows.len(),
            paged_rows.len()
        );
        assert_eq!(
            stream.rows,
            paged_rows[dropped..].to_vec(),
            "case {case:?}: the stream's rows must be the result set's own"
        );
    }
}

/// RULE: a byte range names a slice of the stream, answered `206` with the `Content-Range` of
/// the bytes it carries; a last offset past the end is the last byte there is.
#[tokio::test]
async fn a_byte_range_names_a_slice_of_the_stream_and_is_answered_partial() {
    let router = router();
    let id = settled_query(
        &router,
        "the ranged stream",
        "SELECT 1 AS id, 'desk' AS label UNION ALL SELECT 2, 'lamp' ORDER BY id",
        QUERY_STATE_SUCCEEDED,
    )
    .await;
    let (_, whole) = stream_of(&router, "the ranged stream", &id).await;
    let total = whole.len();
    assert!(
        total > 16,
        "setup: an Arrow IPC stream of a two-column result set is more than 16 bytes, got \
         {total}"
    );

    // (case, the Range header, the first and last byte it names). The rows differ along the
    // FORM of the range: a single byte, a run from the start, a run to the end, a last offset
    // past the end, and the whole stream named explicitly.
    let cases: Vec<(&str, String, usize, usize)> = vec![
        ("the first byte alone", "bytes=0-0".to_string(), 0, 0),
        ("a run from the start", "bytes=0-7".to_string(), 0, 7),
        (
            "a run to the end, with no last offset",
            format!("bytes={}-", total / 2),
            total / 2,
            total - 1,
        ),
        (
            "the last byte alone",
            format!("bytes={}-{}", total - 1, total - 1),
            total - 1,
            total - 1,
        ),
        (
            "a last offset past the end, which is the last byte there is",
            format!("bytes=0-{}", total + 100),
            0,
            total - 1,
        ),
        (
            "the whole stream named explicitly",
            format!("bytes=0-{}", total - 1),
            0,
            total - 1,
        ),
    ];

    for (case, range, first, last) in &cases {
        let (status, headers, body) = call_bytes(
            &router,
            "GetQueryResultStream",
            &json!({ "QueryExecutionId": id, "Range": range }),
        )
        .await;
        assert_eq!(
            status, 206,
            "case {case:?}: a ranged read is a partial response, got {status}"
        );
        assert_eq!(
            header(&headers, "content-range"),
            format!("bytes {first}-{last}/{total}"),
            "case {case:?}: expected the content range of the slice it carries"
        );
        assert_eq!(
            header(&headers, "content-type"),
            RESULT_STREAM_CONTENT_TYPE,
            "case {case:?}: a slice is served under the type the whole stream is"
        );
        assert_eq!(
            body,
            whole[*first..=*last].to_vec(),
            "case {case:?}: expected the bytes {first}..={last} of the stream, got {} bytes",
            body.len()
        );
    }

    // Two complementary slices are the whole stream, which is what makes a ranged read a read
    // OF this stream rather than of something rendered per request.
    let split = total / 3;
    let mut joined: Vec<u8> = Vec::with_capacity(total);
    for range in [format!("bytes=0-{split}"), format!("bytes={}-", split + 1)] {
        let (status, _, body) = call_bytes(
            &router,
            "GetQueryResultStream",
            &json!({ "QueryExecutionId": id, "Range": range }),
        )
        .await;
        assert_eq!(
            status, 206,
            "the slice {range:?} must be a partial response, got {status}"
        );
        joined.extend_from_slice(&body);
    }
    assert_eq!(
        joined, whole,
        "two complementary slices must join into the whole stream, got {} bytes against {total}",
        joined.len()
    );
}

/// RULE: a range naming no byte of the stream is refused `416`, an id no execution was minted
/// under and an execution with no readable result are refused exactly as the paged read refuses
/// them, and none of it changes what a later read of the same stream sees.
#[tokio::test]
async fn a_range_outside_the_stream_and_an_unreadable_result_are_refused() {
    let router = router();
    let id = settled_query(
        &router,
        "the refused stream",
        "SELECT 1 AS n",
        QUERY_STATE_SUCCEEDED,
    )
    .await;
    let (_, whole) = stream_of(&router, "the refused stream", &id).await;
    let total = whole.len();

    // (case, the Range header). The rows differ along HOW the range falls outside the stream:
    // a first offset at the length, one past it, one far past it, and a last offset before the
    // first.
    let unsatisfiable: Vec<(&str, String)> = vec![
        ("a first offset at the length", format!("bytes={total}-")),
        (
            "a first offset one past the last byte",
            format!("bytes={}-{}", total, total + 1),
        ),
        (
            "a first offset far past the end",
            format!("bytes={}-", total * 4),
        ),
        ("a last offset before the first", "bytes=5-2".to_string()),
    ];

    for (case, range) in &unsatisfiable {
        let (status, _, body) = call_bytes(
            &router,
            "GetQueryResultStream",
            &json!({ "QueryExecutionId": id, "Range": range }),
        )
        .await;
        let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        assert_eq!(
            status, 416,
            "case {case:?}: a range naming no byte of the stream is refused 416, got {status} \
             with {parsed}"
        );
        assert_eq!(
            error_code(&parsed),
            "RangeNotSatisfiableException",
            "case {case:?}: expected the error the model binds for an unsatisfiable range, \
             got {parsed}"
        );
        assert_eq!(
            message(&parsed),
            format!(
                "The requested range '{range}' cannot be satisfied for a query result of \
                 {total} bytes."
            ),
            "case {case:?}: expected the range and the length it was measured against"
        );
    }

    // An id no execution answers to is refused the way every read of an unminted id is.
    let unminted = "11111111-2222-4333-8444-555555555555";
    let (status, body) = call(
        &router,
        "GetQueryResultStream",
        &json!({ "QueryExecutionId": unminted }),
    )
    .await;
    assert_refusal(
        "an id no execution was minted under",
        status,
        &body,
        ERROR_CODE_QUERY_EXECUTION_NOT_FOUND,
        &query_execution_not_found(unminted),
    );

    // A statement that ran to an unsuccessful end has no result to stream, and the refusal
    // names the STATE rather than anything the request got wrong.
    let failed = settled_query(
        &router,
        "a statement that failed",
        "SELECT * FROM nothing_holds_this_relation",
        QUERY_STATE_FAILED,
    )
    .await;
    let (status, body) = call(
        &router,
        "GetQueryResultStream",
        &json!({ "QueryExecutionId": failed }),
    )
    .await;
    assert_refusal(
        "a statement that failed",
        status,
        &body,
        ERROR_CODE_INVALID_QUERY_EXECUTION_STATE,
        &results_not_readable(QUERY_STATE_FAILED),
    );

    // None of the refusals changed the stream: a read is a read.
    let (_, again) = stream_of(&router, "the refused stream, read again", &id).await;
    assert_eq!(
        again, whole,
        "a refused read leaves the stream it did not serve alone"
    );
}
