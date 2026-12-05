// SPDX-License-Identifier: CC0-1.0

//! The TYPE a result column reports for a column of a table whose data is SELF-DESCRIBING
//! columnar objects, after a later declaration changed that column's width.
//!
//! THE RULE UNDER TEST: a result column read from a Data Catalog table is typed by the
//! declaration the table's entry carries AT THE TIME OF THE READ — the list a
//! `ALTER TABLE … REPLACE COLUMNS` last put there — under Athena's own SQL name for that type,
//! with each exact-integer width reported under its own name (`tinyint`, `smallint`,
//! `integer`, `bigint`) and the decimal digits that width carries as `ColumnInfo$Precision`.
//! The type the stored FILE holds the values as decides only whether the declared type can be
//! read from those bytes, never what `ResultSet.ResultSetMetadata.ColumnInfo[*].Type` reports:
//! the same object read through a narrowed declaration reports the narrowed type, and read
//! through a widened one the wider type.
//!
//! The rows differ along what the rule generalises over: the width the column is declared at,
//! the direction the declaration moves it in, which column of the row is re-declared, and
//! whether the stored leaf is narrower or wider than the declaration reading it — including a
//! 64-bit stored leaf read through the narrowest integer width.
//!
//! Every object here is a REAL Parquet file, written by the Apache implementation of the
//! format through its own row-group and column writers, and every call goes over the wire
//! through the same `MultiServiceRouter` the emulator boots.

use std::sync::Arc;
use std::time::{Duration, Instant};

use parquet::basic::{Compression, ConvertedType, Repetition, Type as PhysicalType};
use parquet::data_type::{ByteArray, ByteArrayType, Int32Type, Int64Type};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::SerializedFileWriter;
use parquet::schema::types::Type as SchemaType;
use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    QUERY_STATE_QUEUED, QUERY_STATE_RUNNING, QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the table below keeps its objects in, and where the queries write results.
const BUCKET: &str = "athena-columnar-type-data";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-columnar-type-data/results/";

/// The database the table below is registered in.
const DATABASE: &str = "columnar_type_lake";

/// The table every row of the suite reads.
const TABLE: &str = "fits";

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host reached it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The decimal digits each of Athena's own type names carries, as `ColumnInfo$Precision`
/// reports it.
///
/// Source: Athena's data-types reference — `tinyint` is 8-bit (3 decimal digits), `smallint`
/// 16-bit (5), `integer` 32-bit (10) and `bigint` 64-bit (19), and the unbounded character
/// type reports its maximum length.
const TINYINT_DIGITS: i64 = 3;
/// See [`TINYINT_DIGITS`].
const SMALLINT_DIGITS: i64 = 5;
/// See [`TINYINT_DIGITS`].
const INTEGER_DIGITS: i64 = 10;
/// See [`TINYINT_DIGITS`].
const BIGINT_DIGITS: i64 = 19;
/// See [`TINYINT_DIGITS`].
const VARCHAR_LENGTH: i64 = 2_147_483_647;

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
/// service: the catalog Glue holds is the catalog Athena resolves against, and the objects S3
/// holds are the data Athena reads.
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

/// One Athena call that must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request =
        crate::harness::athena_request(crate::harness::ACCOUNT_ACCESS_KEY_ID, operation, body);
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answer = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {answer}"
    );
    answer
}

/// Write `body` at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: Vec<u8>) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "case {case:?}: writing {path} must succeed, got {}",
        response.status()
    );
}

/// Run `sql` to completion and answer with its execution id, failing the case unless the
/// statement SUCCEEDED.
///
/// The wait is on the CONDITION — a terminal state — looked at again until it holds, so how
/// fast the host runs never decides the outcome.
async fn ran(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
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
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
        .to_string();
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let found = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let status = found["QueryExecution"]["Status"].clone();
        let state = status["State"].as_str().unwrap_or_default().to_string();
        if state != QUERY_STATE_QUEUED && state != QUERY_STATE_RUNNING {
            assert_eq!(
                state, QUERY_STATE_SUCCEEDED,
                "case {case:?}: the statement {sql:?} must succeed, got {status}"
            );
            return id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the statement {sql:?} never settled, last state {state:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The whole result set of the execution `id`, as the one page it fits in.
async fn result_set(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    body["ResultSet"].clone()
}

/// The `(name, type, precision)` triple each column of a result set reports, in projection
/// order.
fn reported_columns(case: &str, result_set: &Value) -> Vec<(String, String, i64)> {
    result_set["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the column metadata must be a present list, got {result_set}")
        })
        .iter()
        .map(|column| {
            (
                column["Name"].as_str().unwrap_or_default().to_string(),
                column["Type"].as_str().unwrap_or_default().to_string(),
                column["Precision"].as_i64().unwrap_or_default(),
            )
        })
        .collect()
}

/// The values the first DATA row of a result set carries: a read of a DML statement's results
/// puts the column labels in front of them, so the values are in the SECOND row.
fn first_row(case: &str, result_set: &Value) -> Vec<Option<String>> {
    let rows = result_set["Rows"].as_array().cloned().unwrap_or_default();
    let row = rows
        .get(1)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a data row, got {result_set}"));
    row["Data"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
        .collect()
}

/// The leaf one column's values are written as in the file below.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaf {
    /// A byte array annotated as UTF-8 text.
    Utf8,
    /// A 32-bit integer.
    Int32,
    /// A 64-bit integer.
    Int64,
}

/// One value a record carries.
#[derive(Debug, Clone, PartialEq)]
enum Cell {
    /// Text, for a UTF-8 leaf.
    Text(String),
    /// A 32-bit number.
    Int(i32),
    /// A 64-bit number.
    Long(i64),
}

/// The leaves the file of the table carries: a 32-bit number, text, and a 64-bit number.
const STORED_LEAVES: &[(&str, Leaf)] = &[
    ("id", Leaf::Int32),
    ("name", Leaf::Utf8),
    ("size", Leaf::Int64),
];

/// One Parquet object holding `records`, whose leaves are `columns` as `(name, leaf)`.
fn parquet_object(columns: &[(&str, Leaf)], records: &[Vec<Cell>]) -> Vec<u8> {
    let fields: Vec<Arc<SchemaType>> = columns
        .iter()
        .map(|(name, leaf)| {
            let (physical, converted) = match leaf {
                Leaf::Utf8 => (PhysicalType::BYTE_ARRAY, ConvertedType::UTF8),
                Leaf::Int32 => (PhysicalType::INT32, ConvertedType::NONE),
                Leaf::Int64 => (PhysicalType::INT64, ConvertedType::NONE),
            };
            Arc::new(
                SchemaType::primitive_type_builder(name, physical)
                    .with_repetition(Repetition::OPTIONAL)
                    .with_converted_type(converted)
                    .build()
                    .expect("a well-formed leaf"),
            )
        })
        .collect();
    let schema = SchemaType::group_type_builder("record")
        .with_fields(fields)
        .build()
        .expect("a well-formed message type");
    let properties = WriterProperties::builder()
        .set_compression(Compression::UNCOMPRESSED)
        .build();
    let mut writer = SerializedFileWriter::new(Vec::new(), Arc::new(schema), Arc::new(properties))
        .expect("a writer over a buffer");
    {
        let mut group = writer.next_row_group().expect("a row group");
        for (index, (_, leaf)) in columns.iter().enumerate() {
            let mut column = group
                .next_column()
                .expect("the next column")
                .expect("one column per leaf");
            let cells: Vec<Cell> = records
                .iter()
                .map(|record| {
                    record
                        .get(index)
                        .cloned()
                        .unwrap_or(Cell::Text(String::new()))
                })
                .collect();
            // Every record carries a value for every leaf here, which an OPTIONAL leaf
            // records with the definition level that says so.
            let definitions: Vec<i16> = cells.iter().map(|_| 1).collect();
            let definitions = Some(definitions.as_slice());
            match leaf {
                Leaf::Utf8 => {
                    let values: Vec<ByteArray> = cells
                        .iter()
                        .filter_map(|cell| match cell {
                            Cell::Text(text) => Some(ByteArray::from(text.as_bytes().to_vec())),
                            _ => None,
                        })
                        .collect();
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&values, definitions, None)
                        .expect("the leaf takes its values");
                }
                Leaf::Int32 => {
                    let values: Vec<i32> = cells
                        .iter()
                        .filter_map(|cell| match cell {
                            Cell::Int(value) => Some(*value),
                            _ => None,
                        })
                        .collect();
                    column
                        .typed::<Int32Type>()
                        .write_batch(&values, definitions, None)
                        .expect("the leaf takes its values");
                }
                Leaf::Int64 => {
                    let values: Vec<i64> = cells
                        .iter()
                        .filter_map(|cell| match cell {
                            Cell::Long(value) => Some(*value),
                            _ => None,
                        })
                        .collect();
                    column
                        .typed::<Int64Type>()
                        .write_batch(&values, definitions, None)
                        .expect("the leaf takes its values");
                }
            }
            column.close().expect("the column closes");
        }
        group.close().expect("the row group closes");
    }
    writer.into_inner().expect("the file's footer")
}

/// The one record the stored object holds: a value every width below has room for.
fn stored_record() -> Vec<Vec<Cell>> {
    vec![vec![
        Cell::Int(7),
        Cell::Text("desk".to_string()),
        Cell::Long(100),
    ]]
}

/// One row of the table: what it is about, the declaration to put the column list under —
/// `None` for the read before any change — and the `(name, type, precision)` every column of
/// the following read must report.
struct DeclarationCase {
    /// What the row is about.
    case: &'static str,
    /// The statement that re-declares the column list, or `None` for the table as registered.
    change: Option<&'static str>,
    /// What the read must then report, in projection order.
    reported: &'static [(&'static str, &'static str, i64)],
}

/// A SELECT over a table of Parquet objects reports the type the catalog declares for each
/// column NOW — each exact-integer width under its own name — and the values the object holds
/// throughout.
#[tokio::test]
async fn a_columnar_table_reports_the_type_its_declaration_carries_now() {
    let case = "a columnar table's declared types";
    let router = emulator();
    s3_put(&router, case, &format!("/{BUCKET}"), Vec::new()).await;
    ran(&router, case, &format!("CREATE DATABASE {DATABASE}")).await;
    ran(
        &router,
        case,
        &format!(
            "CREATE EXTERNAL TABLE {TABLE} (`id` int, `name` string, `size` bigint) \
             STORED AS PARQUET LOCATION 's3://{BUCKET}/{TABLE}/'"
        ),
    )
    .await;
    s3_put(
        &router,
        case,
        &format!("/{BUCKET}/{TABLE}/part-0.parquet"),
        parquet_object(STORED_LEAVES, &stored_record()),
    )
    .await;

    let cases: Vec<DeclarationCase> = vec![
        DeclarationCase {
            case: "the declaration the table was registered with",
            change: None,
            reported: &[
                ("id", "integer", INTEGER_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "bigint", BIGINT_DIGITS),
            ],
        },
        DeclarationCase {
            // The recorded class: a column narrowed past the width the file stores it at,
            // whose stored value the narrowed type still has room for.
            case: "the 32-bit column narrowed to the 8-bit width",
            change: Some(
                "ALTER TABLE fits REPLACE COLUMNS (`id` tinyint, `name` string, `size` bigint)",
            ),
            reported: &[
                ("id", "tinyint", TINYINT_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "bigint", BIGINT_DIGITS),
            ],
        },
        DeclarationCase {
            case: "the same column narrowed to the 16-bit width instead",
            change: Some(
                "ALTER TABLE fits REPLACE COLUMNS (`id` smallint, `name` string, `size` bigint)",
            ),
            reported: &[
                ("id", "smallint", SMALLINT_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "bigint", BIGINT_DIGITS),
            ],
        },
        DeclarationCase {
            // The OTHER column, whose leaf the file stores at the widest integer width, read
            // through the narrowest declaration.
            case: "the 64-bit column narrowed to the 8-bit width",
            change: Some(
                "ALTER TABLE fits REPLACE COLUMNS (`id` int, `name` string, `size` tinyint)",
            ),
            reported: &[
                ("id", "integer", INTEGER_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "tinyint", TINYINT_DIGITS),
            ],
        },
        DeclarationCase {
            case: "the 64-bit column declared at the 32-bit width",
            change: Some(
                "ALTER TABLE fits REPLACE COLUMNS (`id` smallint, `name` string, `size` int)",
            ),
            reported: &[
                ("id", "smallint", SMALLINT_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "integer", INTEGER_DIGITS),
            ],
        },
        DeclarationCase {
            // And widened again, past every width either column was declared at before.
            case: "both numbers widened to the 64-bit width",
            change: Some(
                "ALTER TABLE fits REPLACE COLUMNS (`id` bigint, `name` string, `size` bigint)",
            ),
            reported: &[
                ("id", "bigint", BIGINT_DIGITS),
                ("name", "varchar", VARCHAR_LENGTH),
                ("size", "bigint", BIGINT_DIGITS),
            ],
        },
    ];

    for row in &cases {
        if let Some(change) = row.change {
            ran(&router, row.case, change).await;
        }
        let id = ran(
            &router,
            row.case,
            &format!("SELECT id, name, size FROM \"{DATABASE}\".\"{TABLE}\" ORDER BY id"),
        )
        .await;
        let answered = result_set(&router, row.case, &id).await;
        let reported = reported_columns(row.case, &answered);
        let expected: Vec<(String, String, i64)> = row
            .reported
            .iter()
            .map(|(name, column_type, precision)| {
                ((*name).to_string(), (*column_type).to_string(), *precision)
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected the columns {expected:?}, got {reported:?}",
            row.case
        );
        // The declaration decides how a value is TYPED, never what it is: the stored record
        // reads the same through every one of them.
        let values = first_row(row.case, &answered);
        let held: Vec<Option<String>> = ["7", "desk", "100"]
            .iter()
            .map(|value| Some((*value).to_string()))
            .collect();
        assert_eq!(
            values, held,
            "case {:?}: expected the stored record {held:?}, got {values:?}",
            row.case
        );
    }
}
