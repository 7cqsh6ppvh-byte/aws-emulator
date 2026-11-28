// SPDX-License-Identifier: CC0-1.0

//! The Hive CATALOG statements Athena serves over a table the Data Catalog holds: the one
//! that REGISTERS a partition, the ones that REPORT what the catalog holds for the table, and
//! the one that asks for a statement's PLAN.
//!
//! The rules under test:
//!
//! * a statement of Athena's catalog language that names a table is performed against the
//!   Data Catalog rather than handed to the query engine as text — so
//!   `ALTER TABLE <table> ADD PARTITION (<key> = <value>) [LOCATION '<uri>']` writes the
//!   partition record that table's reads resolve their directories from, and `DESCRIBE`,
//!   `SHOW COLUMNS`, `SHOW TBLPROPERTIES` and `SHOW CREATE TABLE` each answer with the
//!   metadata the catalog holds for it;
//! * a statement that asks for the PLAN of another one answers it in exactly one column,
//!   named `Query Plan`, whose rows are the lines of the plan the engine that would run it
//!   computed.
//!
//! Every suite is a TABLE whose rows differ along what the rule generalises over: for the
//! registration, the form of the partition's values, whether it names a location, how many
//! partitions one statement states and whether the spec addresses a partition of the table at
//! all; for the reports, the table reported (partitioned and not, different column sets and
//! property sets); for the plan, what the explained statement reads.
//!
//! Every table and object is created over the real wire of the service that owns it, and
//! every call goes through the same `MultiServiceRouter` the emulator boots.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket the tables below keep their data in.
const BUCKET: &str = "athena-hive-metadata";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-hive-metadata/results/";

/// The database the tables below are registered in.
const DATABASE: &str = "hive_meta_db";

/// The partitioned table the registration suite writes partitions of.
const PARTITIONED_TABLE: &str = "sales";

/// A table that declares no partition key, so the reports cover both kinds.
const PLAIN_TABLE: &str = "regions";

/// How long a poll waits for a started query to settle. Generous: what is asserted is the
/// state the execution reaches, never how fast the host reached it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The one column a statement that asks for a plan answers with.
const QUERY_PLAN_COLUMN: &str = "Query Plan";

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

/// One awsJson1_1 call to `service`, and the status and body it answered.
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
    let (status, parsed) = call(router, "athena", "AmazonAthena", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// One Glue call, and the status and body it answered.
async fn glue(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    call(router, "glue", "AWSGlue", operation, body).await
}

/// Write one object at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, case: &str, path: &str, body: &str) {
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
        "case {case:?}: writing s3://{path} must succeed, got {}",
        response.status()
    );
}

/// Start one query and answer the `QueryExecutionId` it minted.
async fn start(router: &MultiServiceRouter, case: &str, sql: &str) -> String {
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

/// The `QueryExecution` of `id` once it is TERMINAL, polled until it is or
/// [`SETTLE_DEADLINE`] passes — the completion is owed a span after the submit, so what is
/// waited for is the condition and never a fixed time.
async fn settled(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let started = Instant::now();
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
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the execution never reached a terminal state, last saw {execution}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run `sql` to a terminal state and answer the execution it settled as.
async fn run(router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
    let id = start(router, case, sql).await;
    let mut execution = settled(router, case, &id).await;
    execution["QueryExecutionId"] = json!(id);
    execution
}

/// Run `sql`, require it SUCCEEDED, and answer the execution.
async fn run_ok(router: &MultiServiceRouter, case: &str, sql: &str) -> Value {
    let execution = run(router, case, sql).await;
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: {sql} must succeed, got {execution}"
    );
    execution
}

/// One row of a result set, as the text each of its values carries.
type ResultRow = Vec<Option<String>>;

/// One whole result set: the name of each column, and the rows under them.
type ResultSet = (Vec<String>, Vec<ResultRow>);

/// The result set of the execution `id`: the `ColumnInfo` names and the rows, each row the
/// text of each of its values.
async fn results(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    label_row: bool,
) -> ResultSet {
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 200 }),
    )
    .await;
    let columns = body["ResultSet"]["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|column| column["Name"].as_str().unwrap_or_default().to_string())
        .collect();
    let rows = body["ResultSet"]["Rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        // A statement whose results are ROWS reports the column labels in front of them; one
        // the catalog itself answered reports no such row.
        .skip(usize::from(label_row))
        .map(|row| {
            row["Data"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
                .collect()
        })
        .collect();
    (columns, rows)
}

/// The rows one statement the CATALOG answered reports, as the text of each value.
async fn catalog_rows(router: &MultiServiceRouter, case: &str, sql: &str) -> Vec<ResultRow> {
    let execution = run_ok(router, case, sql).await;
    let id = execution["QueryExecutionId"].as_str().unwrap_or_default();
    results(router, case, id, false).await.1
}

/// The DATA rows one read reports, as the text of each value.
async fn read_rows(router: &MultiServiceRouter, case: &str, sql: &str) -> Vec<ResultRow> {
    let execution = run_ok(router, case, sql).await;
    let id = execution["QueryExecutionId"].as_str().unwrap_or_default();
    results(router, case, id, true).await.1
}

/// The objects the suite's partitioned table holds, as the partition value its directory
/// names and the delimited text under it.
const PARTITION_OBJECTS: [(&str, &str); 4] = [
    ("2024-01-01", "1,desk,10.5\n"),
    ("2024-01-03", "2,lamp,20.5\n3,chair,30.0\n"),
    ("2024-01-04", "4,sofa,40.0\n"),
    ("20240105", "5,stool,5.5\n"),
];

/// Stand the suite's database, objects and tables up, each over the wire of the service that
/// owns it.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    s3_put(&router, "setup", &format!("/{BUCKET}"), "").await;
    for (value, body) in PARTITION_OBJECTS {
        s3_put(
            &router,
            "setup",
            &format!("/{BUCKET}/data/{PARTITIONED_TABLE}/dt={value}/rows.csv"),
            body,
        )
        .await;
    }
    s3_put(
        &router,
        "setup",
        &format!("/{BUCKET}/data/{PLAIN_TABLE}/rows.csv"),
        "north,1\nsouth,2\n",
    )
    .await;
    run_ok(
        &router,
        "setup",
        &format!("CREATE DATABASE `{DATABASE}` LOCATION 's3://{BUCKET}/db/'"),
    )
    .await;
    run_ok(
        &router,
        "setup",
        &format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{PARTITIONED_TABLE}` \
             (`id` int, `name` string, `amount` double) PARTITIONED BY (`dt` string) \
             ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/data/{PARTITIONED_TABLE}/' \
             TBLPROPERTIES ('classification' = 'csv', 'has_encrypted_data' = 'false')"
        ),
    )
    .await;
    run_ok(
        &router,
        "setup",
        &format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{PLAIN_TABLE}` (`region` string, `rank` int) \
             ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/data/{PLAIN_TABLE}/'"
        ),
    )
    .await;
    router
}

/// One row of the registration table: the statement, and what the catalog must hold once it
/// ran.
struct Registration {
    /// What the row is.
    case: &'static str,
    /// The `ADD PARTITION` clauses the statement states, written as the statement writes
    /// them.
    clauses: &'static str,
    /// The partitions the statement must leave registered, each as its value and the location
    /// its record must carry.
    registered: &'static [(&'static str, &'static str)],
}

/// RULE: `ALTER TABLE … ADD PARTITION` is performed against the Data Catalog: it registers
/// one record per partition it states — at the location that clause named, or at the
/// directory Hive's own layout puts the partition under — and a spec that addresses no
/// partition of the table is refused.
///
/// The rows differ along the form of the value, whether a location is named, how many
/// partitions one statement states, whether an existing partition is tolerated, and whether
/// the spec names the table's partition key at all.
#[tokio::test]
async fn a_statement_that_registers_a_partition_writes_the_catalog_record() {
    let router = seeded().await;

    let rows: Vec<Registration> = vec![
        Registration {
            case: "a partition at a location of its own",
            clauses: "PARTITION (dt = '2024-01-03') \
                      LOCATION 's3://athena-hive-metadata/data/sales/dt=2024-01-03/'",
            registered: &[(
                "2024-01-03",
                "s3://athena-hive-metadata/data/sales/dt=2024-01-03",
            )],
        },
        Registration {
            case: "a partition that names no location, under Hive's own layout",
            clauses: "PARTITION (dt = '2024-01-04')",
            registered: &[(
                "2024-01-04",
                "s3://athena-hive-metadata/data/sales/dt=2024-01-04",
            )],
        },
        Registration {
            case: "a value written as a number",
            clauses: "PARTITION (dt = 20240105)",
            registered: &[("20240105", "s3://athena-hive-metadata/data/sales/dt=20240105")],
        },
        Registration {
            case: "two partitions stated by one statement",
            clauses: "PARTITION (dt = '2024-02-01') PARTITION (dt = '2024-02-02') \
                      LOCATION 's3://athena-hive-metadata/data/sales/dt=2024-01-01/'",
            registered: &[
                (
                    "2024-02-01",
                    "s3://athena-hive-metadata/data/sales/dt=2024-02-01",
                ),
                (
                    "2024-02-02",
                    "s3://athena-hive-metadata/data/sales/dt=2024-01-01",
                ),
            ],
        },
    ];

    for row in &rows {
        let sql = format!(
            "ALTER TABLE `{DATABASE}`.`{PARTITIONED_TABLE}` ADD {}",
            row.clauses
        );
        let execution = run_ok(&router, row.case, &sql).await;
        // The statement DEFINES a catalog object, which is the class Athena puts its form in.
        assert_eq!(
            execution["StatementType"].as_str(),
            Some("DDL"),
            "case {:?}: expected a DDL statement, got {execution}",
            row.case
        );

        for (value, location) in row.registered {
            // The record is the CATALOG's own: Glue's own read reports it, which is where
            // every reader of a partitioned table resolves its directories from.
            let (status, held) = glue(
                &router,
                "GetPartition",
                &json!({
                    "DatabaseName": DATABASE,
                    "TableName": PARTITIONED_TABLE,
                    "PartitionValues": [value],
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: Glue must hold the partition dt={value}, got {status} with {held}",
                row.case
            );
            assert_eq!(
                held["Partition"]["StorageDescriptor"]["Location"].as_str(),
                Some(*location),
                "case {:?}: expected the partition dt={value} at {location}, got {held}",
                row.case
            );
        }
    }

    // Every registration is there to be listed, in the catalog's own order.
    let listed = catalog_rows(
        &router,
        "the partitions the catalog now holds",
        &format!("SHOW PARTITIONS `{DATABASE}`.`{PARTITIONED_TABLE}`"),
    )
    .await;
    let specs: Vec<Option<String>> = listed.iter().filter_map(|row| row.first().cloned()).collect();
    let expected: Vec<Option<String>> = vec![        Some("dt=2024-01-03".to_string()),
        Some("dt=2024-01-04".to_string()),
        Some("dt=2024-02-01".to_string()),
        Some("dt=2024-02-02".to_string()),
        Some("dt=20240105".to_string()),
    ];
    assert_eq!(
        specs, expected,
        "case the partition listing: expected {expected:?}, got {specs:?}"
    );

    // A partition the table already holds is tolerated where the statement said so.
    let tolerated = run(
        &router,
        "a partition the table already holds, tolerated",
        &format!(
            "ALTER TABLE `{DATABASE}`.`{PARTITIONED_TABLE}` ADD IF NOT EXISTS \
             PARTITION (dt = '2024-01-03')"
        ),
    )
    .await;
    assert_eq!(
        tolerated["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case a tolerated partition: the statement must succeed, got {tolerated}"
    );

    // And a spec that names a column the table does not partition by addresses no partition
    // of it.
    let refused = run(
        &router,
        "a spec naming a column that is not a partition key",
        &format!(
            "ALTER TABLE `{DATABASE}`.`{PARTITIONED_TABLE}` ADD PARTITION (name = 'desk')"
        ),
    )
    .await;
    assert_eq!(
        refused["Status"]["State"].as_str(),
        Some(QUERY_STATE_FAILED),
        "case a spec of no partition: the statement must fail, got {refused}"
    );

    // The data under a registered partition is READ through the table: the registration is
    // what makes it readable, and the partition key is a column of the table like any other.
    let read = read_rows(
        &router,
        "a read of the registered partition",
        &format!(
            "SELECT id, name, dt FROM `{DATABASE}`.`{PARTITIONED_TABLE}` \
             WHERE dt = '2024-01-03' ORDER BY id"
        ),
    )
    .await;
    assert_eq!(
        read,
        vec![
            vec![
                Some("2".to_string()),
                Some("lamp".to_string()),
                Some("2024-01-03".to_string()),
            ],
            vec![
                Some("3".to_string()),
                Some("chair".to_string()),
                Some("2024-01-03".to_string()),
            ],
        ],
        "case a read of the registered partition: got {read:?}"
    );
}

/// One field of a described table, laid out as the Hive DDL engine writes it.
fn described(field: &str) -> Option<String> {
    Some(format!("{field:<20}"))
}

/// One `(name, value)` pair of a table's metadata: a column and the type it is declared
/// with, or a property and the value the catalog holds for it.
type Pair = (&'static str, &'static str);

/// One row of the report table: what the row is, the table reported, the columns it holds and
/// the properties it declares.
type ReportedTable = (&'static str, &'static str, Vec<Pair>, Vec<Pair>);

/// RULE: a statement that REPORTS what the catalog holds for one table answers out of that
/// table's catalog entry: its columns and the type each is declared with, the names of those
/// columns, the properties it carries, and the statement it would be defined by.
///
/// The rows differ along the table reported: one partitioned, declaring properties and three
/// columns, and one declaring neither partition key nor property.
#[tokio::test]
async fn the_metadata_statements_report_what_the_catalog_holds_for_the_table() {
    let router = seeded().await;

    // (case, the table, the columns it holds as (name, type), the properties it declares)
    let tables: Vec<ReportedTable> = vec![
        (
            "a partitioned table declaring properties",
            PARTITIONED_TABLE,
            vec![
                ("id", "int"),
                ("name", "string"),
                ("amount", "double"),
                ("dt", "string"),
            ],
            vec![("classification", "csv"), ("has_encrypted_data", "false")],
        ),
        (
            "a table declaring no partition key and no property of its own",
            PLAIN_TABLE,
            vec![("region", "string"), ("rank", "int")],
            Vec::new(),
        ),
    ];

    for (case, table, columns, properties) in &tables {
        // DESCRIBE: one row per column, the name and the declared type.
        let describe = catalog_rows(
            &router,
            case,
            &format!("DESCRIBE `{DATABASE}`.`{table}`"),
        )
        .await;
        let expected: Vec<ResultRow> = columns
            .iter()
            .map(|(name, data_type)| {
                vec![described(name), described(data_type), Some(String::new())]
            })
            .collect();
        assert_eq!(
            describe, expected,
            "case {case:?}: expected the described columns {expected:?}, got {describe:?}"
        );

        // SHOW COLUMNS: the same columns, as their names alone.
        let listed = catalog_rows(
            &router,
            case,
            &format!("SHOW COLUMNS IN `{DATABASE}`.`{table}`"),
        )
        .await;
        let names: Vec<ResultRow> = columns
            .iter()
            .map(|(name, _)| vec![Some((*name).to_string())])
            .collect();
        assert_eq!(
            listed, names,
            "case {case:?}: expected the listed columns {names:?}, got {listed:?}"
        );

        // SHOW TBLPROPERTIES: every property the catalog holds for the table, and the value
        // of the one a narrowed statement names. A table that declared none still carries the
        // properties its registration materialised, so what is asserted is that each declared
        // property is among them.
        let held = catalog_rows(
            &router,
            case,
            &format!("SHOW TBLPROPERTIES `{DATABASE}`.`{table}`"),
        )
        .await;
        for (name, value) in properties {
            let pair = vec![
                Some((*name).to_string()),
                Some((*value).to_string()),
            ];
            assert!(
                held.contains(&pair),
                "case {case:?}: expected the property {pair:?} among {held:?}"
            );
            let one = catalog_rows(
                &router,
                case,
                &format!("SHOW TBLPROPERTIES `{DATABASE}`.`{table}` ('{name}')"),
            )
            .await;
            assert_eq!(
                one,
                vec![vec![Some((*value).to_string())]],
                "case {case:?}: expected the value of {name} alone, got {one:?}"
            );
        }
        // Every table a Hive registration defined carries the property that marks it
        // external, whether or not the statement declared a property of its own.
        let external = vec![Some("EXTERNAL".to_string()), Some("TRUE".to_string())];
        assert!(
            held.contains(&external),
            "case {case:?}: expected the property {external:?} among {held:?}"
        );

        // SHOW CREATE TABLE: the lines of the statement the entry would be defined by.
        let definition = catalog_rows(
            &router,
            case,
            &format!("SHOW CREATE TABLE `{DATABASE}`.`{table}`"),
        )
        .await;
        let lines: Vec<String> = definition
            .iter()
            .filter_map(|row| row.first().cloned().flatten())
            .collect();
        let text = lines.join("\n");
        let fragments: Vec<String> = [
            format!("CREATE EXTERNAL TABLE `{DATABASE}`.`{table}`("),
            "LOCATION".to_string(),
            format!("  's3://{BUCKET}/data/{table}'"),
        ]
        .into_iter()
        .chain(
            columns
                .iter()
                .filter(|(name, _)| *name != "dt")
                .map(|(name, data_type)| format!("  `{name}` {data_type}")),
        )
        .collect();
        for fragment in &fragments {
            assert!(
                text.contains(fragment.as_str()),
                "case {case:?}: expected the definition to carry {fragment:?}, got {text:?}"
            );
        }
    }

    // The partitioned table's definition states its partition key, and the plain table's
    // states no such clause.
    let partitioned = catalog_rows(
        &router,
        "the partition clause of a definition",
        &format!("SHOW CREATE TABLE `{DATABASE}`.`{PARTITIONED_TABLE}`"),
    )
    .await;
    let partitioned: String = partitioned
        .iter()
        .filter_map(|row| row.first().cloned().flatten())
        .collect::<Vec<String>>()
        .join("\n");
    assert!(
        partitioned.contains("PARTITIONED BY (\n  `dt` string)"),
        "case the partition clause: expected the key to be stated, got {partitioned:?}"
    );
    let plain = catalog_rows(
        &router,
        "a definition with no partition clause",
        &format!("SHOW CREATE TABLE `{DATABASE}`.`{PLAIN_TABLE}`"),
    )
    .await;
    let plain: String = plain
        .iter()
        .filter_map(|row| row.first().cloned().flatten())
        .collect::<Vec<String>>()
        .join("\n");
    assert!(
        !plain.contains("PARTITIONED BY"),
        "case no partition clause: a table with no partition key states none, got {plain:?}"
    );

    // A name the catalog holds nothing for is the not-found refusal, for every one of these
    // statements rather than for some of them.
    for sql in [
        format!("DESCRIBE `{DATABASE}`.`absent_table`"),
        format!("SHOW COLUMNS IN `{DATABASE}`.`absent_table`"),
        format!("SHOW TBLPROPERTIES `{DATABASE}`.`absent_table`"),
        format!("SHOW CREATE TABLE `{DATABASE}`.`absent_table`"),
    ] {
        let execution = run(&router, "a table the catalog does not hold", &sql).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {sql:?}: a table the catalog does not hold must fail, got {execution}"
        );
        let reported = execution["Status"]["AthenaError"]["ErrorMessage"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reported.contains("TABLE_NOT_FOUND"),
            "case {sql:?}: expected the catalog's not-found class, got {reported:?}"
        );
    }
}

/// RULE: a statement that asks for the PLAN of another one ends SUCCEEDED and answers it in
/// exactly one column, named `Query Plan`, whose rows are the lines of the plan computed for
/// that statement.
///
/// The rows differ along what the explained statement does: read a catalog table, aggregate
/// over one, join two, and project a constant.
#[tokio::test]
async fn a_statement_that_asks_for_a_plan_answers_one_query_plan_column() {
    let router = seeded().await;

    // (case, the statement explained, the text the plan must name)
    let rows: Vec<(&str, String, Option<String>)> = vec![
        (
            "a read of a catalog table",
            format!("SELECT region, rank FROM `{DATABASE}`.`{PLAIN_TABLE}`"),
            Some(format!("{DATABASE}.{PLAIN_TABLE}")),
        ),
        (
            "an aggregate over a catalog table",
            format!(
                "SELECT region, count(*) AS n FROM `{DATABASE}`.`{PLAIN_TABLE}` GROUP BY region"
            ),
            Some(format!("{DATABASE}.{PLAIN_TABLE}")),
        ),
        (
            "a join of two catalog tables",
            format!(
                "SELECT a.region FROM `{DATABASE}`.`{PLAIN_TABLE}` a, \
                 `{DATABASE}`.`{PLAIN_TABLE}` b WHERE a.rank = b.rank"
            ),
            None,
        ),
        ("a projection of a constant", "SELECT 1".to_string(), None),
    ];

    for (case, statement, named) in &rows {
        let execution = run_ok(&router, case, &format!("EXPLAIN {statement}")).await;
        // Asking the engine about a statement queries no data and defines nothing, which is
        // the class Athena names UTILITY.
        assert_eq!(
            execution["StatementType"].as_str(),
            Some("UTILITY"),
            "case {case:?}: expected a UTILITY statement, got {execution}"
        );
        let id = execution["QueryExecutionId"].as_str().unwrap_or_default();
        let (columns, rows) = results(&router, case, id, false).await;
        assert_eq!(
            columns,
            vec![QUERY_PLAN_COLUMN.to_string()],
            "case {case:?}: expected the one {QUERY_PLAN_COLUMN:?} column, got {columns:?}"
        );
        for row in &rows {
            assert_eq!(
                row.len(),
                1,
                "case {case:?}: every row of the plan carries one value, got {row:?}"
            );
        }
        let plan: String = rows
            .iter()
            .filter_map(|row| row.first().cloned().flatten())
            .collect::<Vec<String>>()
            .join("\n");
        if let Some(named) = named {
            assert!(
                plan.contains(named.as_str()),
                "case {case:?}: expected the plan to name {named:?}, got {plan:?}"
            );
        }
    }
}
