// SPDX-License-Identifier: CC0-1.0

//! What a query over a table ATHENA'S OWN DDL registered reports it scanned, and the metric a
//! workgroup publishes about that scan.
//!
//! THE RULE UNDER TEST, stated over the class and not over one query:
//!
//! > A relation a `CREATE DATABASE` / `CREATE EXTERNAL TABLE` that reached SUCCEEDED committed
//! > resolves for EVERY later statement naming it — in whatever workgroup that statement is
//! > submitted, and however the name is written, since the Data Catalog keys a database and a
//! > table name case-folded — and the statement runs: it scans the objects at the table's
//! > location and reports those bytes as `QueryExecutionStatistics$DataScannedInBytes`.
//! > `TABLE_NOT_FOUND` is reserved for a name the catalog does not hold. A workgroup whose
//! > `WorkGroupConfiguration$PublishCloudWatchMetricsEnabled` is true then publishes, for each
//! > query that reached a terminal state in it, one `AWS/Athena` `ProcessedBytes` datapoint
//! > under the `WorkGroup` dimension carrying exactly that measure in `Bytes`, while a
//! > workgroup the switch is off for publishes nothing at all.
//!
//! The rows span what the rule generalises over: how the DDL spells the names (back-quoted,
//! unquoted, in mixed case), how the reading statement writes the relation (double-quoted and
//! qualified, unquoted and qualified, unqualified under the execution context's database), how
//! many objects the location holds and how many rows they carry, and which workgroup the read
//! runs in (one with the metrics switch on, Athena's own default workgroup, and one with the
//! switch off). The recorded case — a back-quoted definition read back by a counting
//! projection whose scan a metrics-enabled workgroup publishes — is one row among them.
//!
//! Athena, AWS Glue, Amazon S3 and CloudWatch are mounted on ONE shared engine and driven over
//! the wire the production front door uses, so what is asserted is what an SDK client observes:
//! the catalog entries Glue's own reads report, the rows and statistics Athena answers with,
//! and the series CloudWatch's own `GetMetricStatistics` reports. Nothing asserts on the wall
//! clock: every wait waits for the CONDITION under a deadline far above the span a completion
//! is due after.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_QUEUED, QUERY_STATE_RUNNING};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for and addressed to.
const REGION: &str = "us-east-1";

/// The bucket holding the tables' data and the queries' results.
const BUCKET: &str = "athena-scan-metrics";

/// Where every query here writes its results.
const OUTPUT_LOCATION: &str = "s3://athena-scan-metrics/results/";

/// The namespace Athena publishes its query metrics in, the dimension a workgroup's series are
/// identified by, the metric that carries the bytes a query scanned, and the unit a size is
/// expressed in (`smithy_query(query="shape",shape="StandardUnit")` of the CloudWatch model) —
/// spelled out here rather than imported, so a wrong constant in the implementation cannot make
/// this suite pass.
const NAMESPACE: &str = "AWS/Athena";
const WORK_GROUP_DIMENSION: &str = "WorkGroup";
const PROCESSED_BYTES: &str = "ProcessedBytes";
const BYTES: &str = "Bytes";

/// How long a poll keeps asking before it gives up. Generous: what a case asserts is the state
/// a query reaches and the datapoint it publishes, never how fast the host gets there.
const BUDGET: Duration = Duration::from_secs(120);

/// How long a poll waits between asks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How many further looks the row that expects NO datapoint takes at the namespace AFTER its
/// query has settled, so the emptiness it asserts is one that HELD.
const QUIET_LOOKS: usize = 20;

/// How wide, each way from now, the window a statistics read asks about is: far wider than a
/// query's own span, so a published datapoint cannot fall outside it.
const WINDOW_SECONDS: f64 = 600.0;

/// The period a statistics read aggregates by, in seconds.
const PERIOD_SECONDS: i64 = 60;

/// One emulator carrying Athena, Glue, Amazon S3 and CloudWatch over one shared engine: the
/// catalog Athena's DDL writes is the one Glue reads and its queries resolve against, the
/// objects S3 holds are the data those queries scan, and the series a workgroup publishes land
/// in CloudWatch's own metric store.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Pinned off so these cases assert Athena's behaviour, not the emulator's SigV4 check.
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
            service_com_amazonaws_cloudwatch_graniteserviceversion20100801::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    /// The status and parsed body of one dispatched request.
    async fn answer(&self, request: http::Request<bytes::Bytes>) -> (u16, Value) {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let payload = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, payload)
    }

    /// One Athena call that must answer 200, over this service's own `restJson1` routes.
    async fn athena(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, payload) = self
            .answer(crate::harness::athena_request(
                crate::harness::ACCOUNT_ACCESS_KEY_ID,
                operation,
                body,
            ))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: Athena {operation} must answer 200, got {status} with {payload}"
        );
        payload
    }

    /// One Glue call that must answer 200, over the awsJson1_1 front door it speaks.
    async fn glue(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, payload) = self
            .answer(crate::harness::aws_json_request(
                "glue", "AWSGlue", operation, body,
            ))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: Glue {operation} must answer 200, got {status} with {payload}"
        );
        payload
    }

    /// One CloudWatch call that must answer 200: its own awsJson `1.0` front door, under the
    /// signing name a client addresses that service by.
    async fn cloudwatch(&self, case: &str, operation: &str, body: &Value) -> Value {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("monitoring.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.0")
            .header(
                "x-amz-target",
                format!("GraniteServiceVersion20100801.{operation}"),
            )
            .header("authorization", authorization("monitoring"))
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let (status, payload) = self.answer(request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CloudWatch {operation} must answer 200, got {status} with {payload}"
        );
        payload
    }

    /// One path-style request to the emulator's Amazon S3 front door.
    async fn s3(&self, method: &str, path: &str, body: Vec<u8>) -> (u16, String) {
        let request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        (
            response.status().as_u16(),
            String::from_utf8_lossy(response.body()).to_string(),
        )
    }

    /// Write one object into [`BUCKET`] — the bare bucket name creates the bucket.
    async fn s3_put(&self, case: &str, path: &str, body: &str) {
        let (status, answer) = self.s3("PUT", path, body.as_bytes().to_vec()).await;
        assert!(
            (200..300).contains(&status),
            "case {case:?}: writing s3:/{path} must succeed, got {status} with {answer}"
        );
    }

    /// Create the workgroup `name`, with the metrics switch set to `publish`.
    async fn create_work_group(&self, case: &str, name: &str, publish: bool) {
        self.athena(
            case,
            "CreateWorkGroup",
            &json!({
                "Name": name,
                "Configuration": {
                    "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
                    "PublishCloudWatchMetricsEnabled": publish,
                },
            }),
        )
        .await;
    }

    /// Start `sql` and answer the `QueryExecutionId` it minted.
    ///
    /// `work_group` is `None` for a submission that names none, which runs in Athena's own
    /// default workgroup; `database` is the execution context's database, where the row has one.
    async fn start(
        &self,
        case: &str,
        work_group: Option<&str>,
        database: Option<&str>,
        sql: &str,
    ) -> String {
        let mut body = json!({
            "QueryString": sql,
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        });
        if let Some(work_group) = work_group {
            body["WorkGroup"] = json!(work_group);
        }
        if let Some(database) = database {
            body["QueryExecutionContext"] = json!({ "Database": database });
        }
        let started = self.athena(case, "StartQueryExecution", &body).await;
        started["QueryExecutionId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an execution id, got {started}"))
            .to_string()
    }

    /// The `QueryExecution` of `id` once it is TERMINAL.
    ///
    /// The CONDITION is what is waited on: every look asks the service what state the execution
    /// is in, under a deadline far above the span a completion is due after.
    async fn settled(&self, case: &str, id: &str) -> Value {
        let deadline = Instant::now() + BUDGET;
        loop {
            let body = self
                .athena(case, "GetQueryExecution", &json!({ "QueryExecutionId": id }))
                .await;
            let execution = body["QueryExecution"].clone();
            let state = execution["Status"]["State"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if state != QUERY_STATE_QUEUED && state != QUERY_STATE_RUNNING {
                return execution;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the query {id} must reach a terminal state, last saw {state:?} \
                 in {execution}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Run `sql` to its terminal state and require it SUCCEEDED, answering the execution.
    ///
    /// The assertion names the reason a failure carried, which is where a relation the catalog
    /// would not resolve shows up.
    async fn run_ok(
        &self,
        case: &str,
        work_group: Option<&str>,
        database: Option<&str>,
        sql: &str,
    ) -> Value {
        let id = self.start(case, work_group, database, sql).await;
        let execution = self.settled(case, &id).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: {sql} must SUCCEED, got {}",
            execution["Status"]
        );
        execution
    }

    /// The data rows `id` answered with, without the label row a DML result set opens with.
    async fn rows_of(&self, case: &str, id: &str) -> Vec<Vec<Option<String>>> {
        let body = self
            .athena(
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
                    .map(|datum| datum["VarCharValue"].as_str().map(ToString::to_string))
                    .collect()
            })
            .collect()
    }

    /// Every datapoint CloudWatch holds for `metric` under `dimensions`, read the way a client
    /// reads a series.
    async fn datapoints(&self, case: &str, dimensions: &Value, metric: &str) -> Vec<Value> {
        let now = epoch_seconds();
        let answer = self
            .cloudwatch(
                case,
                "GetMetricStatistics",
                &json!({
                    "Namespace": NAMESPACE,
                    "MetricName": metric,
                    "Dimensions": dimensions,
                    "StartTime": now - WINDOW_SECONDS,
                    "EndTime": now + WINDOW_SECONDS,
                    "Period": PERIOD_SECONDS,
                    "Statistics": ["Sum", "SampleCount", "Maximum"],
                }),
            )
            .await;
        answer["Datapoints"].as_array().cloned().unwrap_or_default()
    }

    /// Poll `metric` under `dimensions` until its datapoints account for at least
    /// `observations` observations, answering them.
    async fn await_observations(
        &self,
        case: &str,
        dimensions: &Value,
        metric: &str,
        observations: f64,
    ) -> Vec<Value> {
        let deadline = Instant::now() + BUDGET;
        loop {
            let datapoints = self.datapoints(case, dimensions, metric).await;
            if sample_count(&datapoints) >= observations {
                return datapoints;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {observations} observation(s) of {NAMESPACE}/{metric} \
                 under {dimensions}, got {datapoints:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key the
/// router claims a request by. Nothing is verified: this harness turns request authentication
/// off, so the key id only names the principal the request speaks for.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// Epoch seconds, for the window a statistics read asks about.
fn epoch_seconds() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// How many observations a window of datapoints accounts for.
fn sample_count(datapoints: &[Value]) -> f64 {
    datapoints
        .iter()
        .filter_map(|point| point["SampleCount"].as_f64())
        .sum()
}

/// The largest value any datapoint of a window reports, and `None` for no datapoint at all.
fn maximum(datapoints: &[Value]) -> Option<f64> {
    datapoints
        .iter()
        .filter_map(|point| point["Maximum"].as_f64())
        .fold(None, |held: Option<f64>, value| {
            Some(held.map_or(value, |held| held.max(value)))
        })
}

/// The units the datapoints of a window carry, deduplicated and in order.
fn units(datapoints: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for point in datapoints {
        if let Some(unit) = point["Unit"].as_str() {
            if !found.iter().any(|held| held == unit) {
                found.push(unit.to_string());
            }
        }
    }
    found
}

/// The dimension set naming one workgroup alone, which is how a client watching that
/// workgroup's queries as a whole identifies the series.
fn work_group_dimensions(work_group: &str) -> Value {
    json!([{ "Name": WORK_GROUP_DIMENSION, "Value": work_group }])
}

/// The `DataScannedInBytes` an execution reports, which is the measure its `ProcessedBytes`
/// observation carries.
fn scanned_bytes(case: &str, execution: &Value) -> f64 {
    execution["Statistics"]["DataScannedInBytes"]
        .as_f64()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the execution to report its statistics, got {execution}")
        })
}

/// One row of the table: a database and a table registered by Athena's own DDL, the objects at
/// the table's location, and the counting projection that reads it back.
struct Row {
    /// What the row is.
    case: &'static str,
    /// The database as the CATALOG keys it — the folded name Glue's own read reports.
    database: &'static str,
    /// The table as the catalog keys it, which is also the prefix its objects live under.
    table: &'static str,
    /// The `CREATE DATABASE` submitted, as this row spells the name.
    database_sql: String,
    /// The `CREATE EXTERNAL TABLE` submitted, as this row spells the name.
    table_sql: String,
    /// The delimited text objects written under the table's location.
    objects: Vec<&'static str>,
    /// The counting projection submitted, as this row writes the relation.
    select_sql: &'static str,
    /// The execution context's database the read is submitted under, where the row has one.
    context: Option<&'static str>,
    /// The workgroup the read runs in, and `None` for a submission that names none.
    work_group: Option<&'static str>,
    /// How many rows the objects hold, which is what the count must report.
    rows: usize,
}

/// A `CREATE EXTERNAL TABLE` over `location`, with the two columns every row here declares.
fn table_definition(name: &str, location: &str) -> String {
    format!(
        "CREATE EXTERNAL TABLE {name} ({ID} int, {VAL} string) ROW FORMAT DELIMITED FIELDS \
         TERMINATED BY ',' STORED AS TEXTFILE LOCATION '{location}'"
    )
}

/// The columns every table here declares.
const ID: &str = "id";
const VAL: &str = "val";

/// The rows: the same rule read through differently spelled names, differently sized locations
/// and different workgroups.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a back-quoted definition read back by a double-quoted qualified name",
            database: "scan_lake",
            table: "scans",
            database_sql: format!("CREATE DATABASE `scan_lake` LOCATION 's3://{BUCKET}/db/'"),
            table_sql: table_definition(
                "`scan_lake`.`scans`",
                &format!("s3://{BUCKET}/scans/"),
            ),
            objects: vec!["1,north\n2,south\n3,east\n"],
            select_sql: "SELECT count(*) AS n FROM \"scan_lake\".\"scans\"",
            context: None,
            work_group: Some("scan-metrics-on"),
            rows: 3,
        },
        Row {
            case: "an unquoted definition over two objects, read back unquoted in the default \
                   workgroup",
            database: "scan_plain",
            table: "plain_rows",
            database_sql: "CREATE DATABASE scan_plain".to_string(),
            table_sql: table_definition(
                "scan_plain.plain_rows",
                &format!("s3://{BUCKET}/plain_rows/"),
            ),
            objects: vec!["10,a\n11,b\n", "12,c\n"],
            select_sql: "SELECT count(*) AS n FROM scan_plain.plain_rows",
            context: None,
            work_group: None,
            rows: 3,
        },
        Row {
            case: "a mixed-case definition read back folded, in a workgroup whose metrics are \
                   off",
            database: "scan_folded",
            table: "folded_rows",
            database_sql: "CREATE DATABASE Scan_Folded".to_string(),
            table_sql: table_definition(
                "Scan_Folded.Folded_Rows",
                &format!("s3://{BUCKET}/folded_rows/"),
            ),
            objects: vec!["7,only\n"],
            select_sql: "SELECT count(*) AS n FROM \"scan_folded\".\"folded_rows\"",
            context: None,
            work_group: Some("scan-metrics-off"),
            rows: 1,
        },
        Row {
            case: "a definition read back UNQUALIFIED under the execution context's database",
            database: "scan_ctx",
            table: "ctx_rows",
            database_sql: format!(
                "CREATE DATABASE IF NOT EXISTS `scan_ctx` COMMENT 'the context database' \
                 LOCATION 's3://{BUCKET}/ctx/'"
            ),
            table_sql: table_definition("`scan_ctx`.`ctx_rows`", &format!("s3://{BUCKET}/ctx_rows/")),
            objects: vec!["20,alpha\n21,beta\n22,gamma\n23,delta\n"],
            select_sql: "SELECT count(*) AS n FROM ctx_rows",
            context: Some("scan_ctx"),
            work_group: Some("scan-metrics-on"),
            rows: 4,
        },
    ]
}

/// RULE: a table a SUCCEEDED Athena DDL committed resolves for a later statement in ANY
/// workgroup and however the name is written, and that statement scans the objects at the
/// table's location and reports those bytes as `DataScannedInBytes`.
#[tokio::test]
async fn a_table_a_succeeded_ddl_committed_is_scanned_by_a_later_query_in_any_work_group() {
    let emulator = Emulator::new();
    emulator.s3_put("setup", &format!("/{BUCKET}"), "").await;
    for (work_group, publish) in [("scan-metrics-on", true), ("scan-metrics-off", false)] {
        emulator
            .create_work_group("setup", work_group, publish)
            .await;
    }

    for row in rows() {
        // The objects the table's location holds, and the bytes a read of the whole of them goes
        // through: a delimited-text object holds a whole row together, so a scan reads all of it.
        let mut expected_bytes = 0.0;
        for (index, body) in row.objects.iter().enumerate() {
            emulator
                .s3_put(
                    row.case,
                    &format!("/{BUCKET}/{}/part-{index}.csv", row.table),
                    body,
                )
                .await;
            expected_bytes += body.len() as f64;
        }

        emulator
            .run_ok(row.case, row.work_group, None, &row.database_sql)
            .await;
        emulator
            .run_ok(row.case, row.work_group, None, &row.table_sql)
            .await;

        // The ROUND TRIP: the catalog's OWN reads report what the DDL committed, which is what
        // makes the name resolvable to the statement that follows.
        let database = emulator
            .glue(row.case, "GetDatabase", &json!({ "Name": row.database }))
            .await;
        assert_eq!(
            database["Database"]["Name"].as_str(),
            Some(row.database),
            "case {:?}: the catalog must hold the database the DDL defined, got {database}",
            row.case
        );
        let table = emulator
            .glue(
                row.case,
                "GetTable",
                &json!({ "DatabaseName": row.database, "Name": row.table }),
            )
            .await;
        assert_eq!(
            table["Table"]["Name"].as_str(),
            Some(row.table),
            "case {:?}: the catalog must hold the table the DDL defined, got {table}",
            row.case
        );

        let id = emulator
            .start(row.case, row.work_group, row.context, row.select_sql)
            .await;
        let execution = emulator.settled(row.case, &id).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some("SUCCEEDED"),
            "case {:?}: the read of the registered table must SUCCEED, got {}",
            row.case,
            execution["Status"]
        );
        let counted = emulator.rows_of(row.case, &id).await;
        assert_eq!(
            counted,
            vec![vec![Some(row.rows.to_string())]],
            "case {:?}: the count must report the {} row(s) the location holds, got {counted:?}",
            row.case,
            row.rows
        );
        let scanned = scanned_bytes(row.case, &execution);
        assert!(
            (scanned - expected_bytes).abs() < f64::EPSILON,
            "case {:?}: expected the scan to report the {expected_bytes} bytes its objects \
             hold, got {scanned} in {execution}",
            row.case
        );
        assert!(
            scanned > 0.0,
            "case {:?}: a scan of a location holding objects reports bytes, got {scanned}",
            row.case
        );
    }
}

/// RULE: the metrics switch decides the publication alone — twin workgroups differing only in
/// `PublishCloudWatchMetricsEnabled` both RUN the same scan over the same registered table, and
/// the one it is on for publishes a `ProcessedBytes` datapoint carrying that execution's own
/// `DataScannedInBytes` in `Bytes`, while the one it is off for publishes nothing.
#[tokio::test]
async fn twin_work_groups_run_the_same_scan_and_only_the_metrics_enabled_one_publishes_it() {
    let case = "twin workgroups differing only in their metrics switch";
    let database = "twin_lake";
    let table = "twin_rows";
    let object = "1,north\n2,south\n3,east\n4,west\n";
    let enabled = "scan-twin-on";
    let disabled = "scan-twin-off";

    let emulator = Emulator::new();
    emulator.s3_put(case, &format!("/{BUCKET}"), "").await;
    emulator
        .s3_put(case, &format!("/{BUCKET}/{table}/rows.csv"), object)
        .await;
    emulator.create_work_group(case, enabled, true).await;
    emulator.create_work_group(case, disabled, false).await;

    // The DDL legs run in Athena's own default workgroup, so the only query either twin ran is
    // the scan below and the observations counted under its dimension are that scan's alone.
    emulator
        .run_ok(case, None, None, &format!("CREATE DATABASE `{database}`"))
        .await;
    emulator
        .run_ok(
            case,
            None,
            None,
            &table_definition(
                &format!("`{database}`.`{table}`"),
                &format!("s3://{BUCKET}/{table}/"),
            ),
        )
        .await;

    // The SAME statement in each twin: what differs between them is only the switch.
    let select = format!("SELECT count(*) AS n FROM \"{database}\".\"{table}\"");
    let mut scanned: Vec<(&str, f64)> = Vec::new();
    for work_group in [enabled, disabled] {
        let id = emulator.start(case, Some(work_group), None, &select).await;
        let execution = emulator.settled(case, &id).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some("SUCCEEDED"),
            "case {case:?}: the scan in workgroup {work_group:?} must SUCCEED so that both twins \
             really ran, got {}",
            execution["Status"]
        );
        let counted = emulator.rows_of(case, &id).await;
        assert_eq!(
            counted,
            vec![vec![Some("4".to_string())]],
            "case {case:?}: the scan in workgroup {work_group:?} must count the rows its table \
             holds, got {counted:?}"
        );
        let bytes = scanned_bytes(case, &execution);
        assert!(
            (bytes - object.len() as f64).abs() < f64::EPSILON,
            "case {case:?}: the scan in workgroup {work_group:?} must report the {} bytes its \
             object holds, got {bytes}",
            object.len()
        );
        scanned.push((work_group, bytes));
    }

    // The metrics-enabled twin publishes the scan it ran, carrying that execution's own measure.
    let expected = scanned
        .iter()
        .find(|(work_group, _)| *work_group == enabled)
        .map(|(_, bytes)| *bytes)
        .unwrap_or_default();
    let dimensions = work_group_dimensions(enabled);
    let datapoints = emulator
        .await_observations(case, &dimensions, PROCESSED_BYTES, 1.0)
        .await;
    assert!(
        (sample_count(&datapoints) - 1.0).abs() < f64::EPSILON,
        "case {case:?}: expected exactly one observation of {PROCESSED_BYTES} for the one scan \
         the metrics-enabled twin ran, got {datapoints:?}"
    );
    let highest = maximum(&datapoints);
    assert_eq!(
        highest,
        Some(expected),
        "case {case:?}: expected {PROCESSED_BYTES} to report the execution's own \
         DataScannedInBytes {expected}, got {highest:?} in {datapoints:?}"
    );
    assert_eq!(
        units(&datapoints),
        vec![BYTES.to_string()],
        "case {case:?}: expected {PROCESSED_BYTES} to be published in {BYTES}, got {datapoints:?}"
    );

    // Its twin publishes nothing at all. Its query has SETTLED, so a datapoint it owed would be
    // there by now: the looks below are what makes the emptiness one that HELD.
    let quiet = work_group_dimensions(disabled);
    for _ in 0..QUIET_LOOKS {
        let datapoints = emulator.datapoints(case, &quiet, PROCESSED_BYTES).await;
        assert!(
            datapoints.is_empty(),
            "case {case:?}: expected no {NAMESPACE}/{PROCESSED_BYTES} datapoint for the twin the \
             switch is off for, got {datapoints:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}
