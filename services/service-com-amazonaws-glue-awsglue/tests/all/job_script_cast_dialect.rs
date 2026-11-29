// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a Glue job run comes to when its script CASTS a value the type
//! it names cannot be read from.
//!
//! The rule under test: a cast in a job script is evaluated over the source the catalog table
//! the script reads really points at, and what it does with a value the target type cannot be
//! read from is decided by the Spark dialect the run is configured for — null in the default
//! dialect, and a FAILURE of the computation, naming the value and the type it could not be
//! read as, with `spark.sql.ansi.enabled` on. So the run of such a job comes to rest in the
//! `JobRunState` that execution came to: `SUCCEEDED` with the objects the write left and the
//! partitions the sink registered, or `FAILED` carrying the script's own cast failure with no
//! object under the sink's prefix and no partition on its target table — a run that produced
//! no data registers none.
//!
//! The property is set either way a run sets a Spark property: by the script, on the session
//! it holds, and by the run's own `--conf` job argument, which is what AWS Glue hands the
//! submit that starts the application.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness; the scripts, the
//! tables' data and everything a run writes are real objects, staged and read back through
//! Amazon S3's own API. Each run is read back until it has come to rest
//! ([`crate::job_runs::run_at_rest`]) with the span the clock owes it made due through the
//! store rather than slept out, so no outcome here depends on how fast the host runs.
//!
//! The rows span what the rule generalises over: which dialect is in force and how it was
//! asked for, which type the cast names, and what the offending cell holds — text no number
//! can be read from, text spelling neither truth value, empty text, and no value at all.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{JOB_RUN_STATE_FAILED, JOB_RUN_STATE_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

use crate::job_runs::run_at_rest;
use crate::job_script_catalog_read::{emulator_with_catalog_and_s3, job_role};
use crate::job_script_execution::{create_bucket, stage_script, BUCKET, SCRIPTS};
use crate::job_script_parquet_output::keys_under;
use crate::wire::ok;

/// The property that decides what a cast does with a value it cannot read, as the Spark SQL
/// configuration names it. Written here independently of the runtime, so this suite pins the
/// property and not the code.
const ANSI_PROPERTY: &str = "spark.sql.ansi.enabled";

/// The `GlueVersion` every job here runs under.
const GLUE_VERSION: &str = "4.0";

/// The database every table of this suite lives in.
const DATABASE: &str = "cast_dialect_db";

/// The `Timeout` every job carries, in minutes: the shortest the model admits, since the span
/// one script run may last is this emulator's own ceiling and far below it.
const TIMEOUT_MINUTES: i64 = 1;

/// The ETL script every row runs: it reads its source table through the catalog, casts the
/// `amount` column to the type its `--cast_to` argument names, and writes what it computed
/// through a catalog-enabled sink partitioned by `dt`.
///
/// `--set_ansi` is how the SCRIPT asks for a dialect — on the session it holds, which is where
/// a program sets a Spark property — and `no` leaves the property to whatever the run's own
/// configuration set.
const CASTS_A_COLUMN: &str = r#"
import sys

from awsglue.context import GlueContext
from awsglue.dynamicframe import DynamicFrame
from awsglue.job import Job
from awsglue.utils import getResolvedOptions
from pyspark.context import SparkContext
from pyspark.sql import functions as F

args = getResolvedOptions(
    sys.argv,
    ["JOB_NAME", "database", "table", "sink_table", "output", "cast_to", "set_ansi"],
)
glue_context = GlueContext(SparkContext.getOrCreate())
job = Job(glue_context)
job.init(args["JOB_NAME"], args)
if args["set_ansi"] != "no":
    glue_context.spark_session.conf.set("spark.sql.ansi.enabled", args["set_ansi"])
frame = glue_context.create_dynamic_frame.from_catalog(
    database=args["database"], table_name=args["table"]
)
converted = frame.toDF().withColumn("amount", F.col("amount").cast(args["cast_to"]))
sink = glue_context.getSink(
    path=args["output"],
    connection_type="s3",
    partitionKeys=["dt"],
    enableUpdateCatalog=True,
)
sink.setCatalogInfo(
    catalogDatabase=args["database"], catalogTableName=args["sink_table"]
)
sink.setFormat("json")
sink.writeFrame(DynamicFrame.fromDF(converted, glue_context, "converted"))
job.commit()
"#;

/// A source whose rows are all convertible: three rows over two days.
const CONVERTIBLE: &str = "1,10.5,2024-01-01\n2,20,2024-01-01\n3,0.25,2024-01-02\n";

/// The same source differing in exactly ONE cell: the third row's `amount` holds text no
/// number can be read from.
const ONE_UNCONVERTIBLE_CELL: &str = "1,10.5,2024-01-01\n2,20,2024-01-01\n3,not-a-number,2024-01-02\n";

/// The same shape of source whose offending cell holds EMPTY text, which is text a number
/// cannot be read from either.
const ONE_EMPTY_CELL: &str = "1,10.5,2024-01-01\n2,20,2024-01-01\n3,,2024-01-02\n";

/// The same shape of source whose offending cell holds NO VALUE: the Hive null format, which
/// is how a delimited-text table spells a cell that is not there.
const ONE_ABSENT_CELL: &str = "1,10.5,2024-01-01\n2,20,2024-01-01\n3,\\N,2024-01-02\n";

/// A source of WHOLE numbers with one such cell, for a cast that names a whole-number type:
/// a fraction is no whole number either, so the rows a cast to one must read are whole.
const WHOLE_NUMBERS_WITH_ONE_UNCONVERTIBLE_CELL: &str =
    "1,10,2024-01-01\n2,20,2024-01-01\n3,not-a-number,2024-01-02\n";

/// A source of TRUTH VALUES with one such cell, for a cast that names a truth value: the
/// words a truth value is spelled by, and one cell spelling neither.
const TRUTH_VALUES_WITH_ONE_UNCONVERTIBLE_CELL: &str =
    "1,true,2024-01-01\n2,false,2024-01-01\n3,not-a-number,2024-01-02\n";

/// How the run asks for the ANSI dialect.
#[derive(Debug, Clone, Copy)]
enum Dialect {
    /// Nothing asks for it, so the default dialect is in force.
    Default,
    /// The script sets the property on its own session, to the value given.
    InScript(&'static str),
    /// The RUN sets it, through the `--conf` job argument AWS Glue sets Spark properties
    /// with.
    ThroughTheRunsConf,
}

/// One row: a source, a cast over it, the dialect in force, and what the run must come to.
#[derive(Debug)]
struct Row {
    /// What every assertion of the row reports.
    case: &'static str,
    /// What the row's catalog tables, job, script and prefixes are named after.
    name: &'static str,
    /// The body of the one object behind the row's source table.
    source: &'static str,
    /// The type the script's cast names.
    cast_to: &'static str,
    /// Which dialect the run is configured for, and how.
    dialect: Dialect,
    /// For a row whose run must FAIL, the value the failure must name, spelled as Spark
    /// spells a value in a failure about it; `None` for a row whose run must succeed.
    names: Option<&'static str>,
}

impl Row {
    /// The prefix the row's source object sits under.
    fn data_prefix(&self) -> String {
        format!("data/{}/", self.name)
    }

    /// The prefix the row's sink writes under, which is also its target table's location.
    fn output_prefix(&self) -> String {
        format!("out/{}/", self.name)
    }

    /// The row's source table, target table and job.
    fn source_table(&self) -> String {
        format!("src_{}", self.name.replace('-', "_"))
    }
    fn target_table(&self) -> String {
        format!("tgt_{}", self.name.replace('-', "_"))
    }
    fn job_name(&self) -> String {
        format!("cast-{}", self.name)
    }
}

/// Create the database every table of the suite lives in.
async fn create_database(router: &MultiServiceRouter) {
    ok(
        router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
}

/// The columns a table of this suite declares: every one of them STRING, which is what a
/// catalog table over delimited text declares when its cells are text — so the conversion the
/// run performs is the script's own cast and not the read's.
fn string_columns() -> Value {
    json!([
        { "Name": "id", "Type": "string" },
        { "Name": "amount", "Type": "string" },
        { "Name": "dt", "Type": "string" },
    ])
}

/// Stage one row's source object and register the table over it, plus the partitioned table
/// its sink registers into.
async fn stage_row(router: &MultiServiceRouter, row: &Row) {
    stage_script(
        router,
        &format!("{}part-0.csv", row.data_prefix()),
        row.source,
    )
    .await;
    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": row.source_table(),
                "Parameters": { "classification": "csv" },
                "StorageDescriptor": {
                    "Location": format!("s3://{BUCKET}/{}", row.data_prefix()),
                    "Columns": string_columns(),
                    "InputFormat": "org.apache.hadoop.mapred.TextInputFormat",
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
    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": row.target_table(),
                "Parameters": { "classification": "json" },
                "PartitionKeys": [{ "Name": "dt", "Type": "string" }],
                "StorageDescriptor": {
                    "Location": format!("s3://{BUCKET}/{}", row.output_prefix()),
                    "Columns": [
                        { "Name": "id", "Type": "string" },
                        { "Name": "amount", "Type": "string" },
                    ],
                },
            },
        }),
    )
    .await;
}

/// Create the row's job: its script, and the arguments the script resolves — including the
/// `--conf` argument for a row whose RUN sets the property.
async fn create_job(router: &MultiServiceRouter, role: &str, row: &Row, location: &str) {
    let set_ansi = match row.dialect {
        Dialect::InScript(value) => value,
        Dialect::Default | Dialect::ThroughTheRunsConf => "no",
    };
    let mut arguments = json!({
        "--database": DATABASE,
        "--table": row.source_table(),
        "--sink_table": row.target_table(),
        "--output": format!("s3://{BUCKET}/{}", row.output_prefix()),
        "--cast_to": row.cast_to,
        "--set_ansi": set_ansi,
    });
    if matches!(row.dialect, Dialect::ThroughTheRunsConf) {
        arguments["--conf"] = Value::String(format!("{ANSI_PROPERTY}=true"));
    }
    ok(
        router,
        "CreateJob",
        &json!({
            "Name": row.job_name(),
            "Role": role,
            "GlueVersion": GLUE_VERSION,
            "WorkerType": "G.1X",
            "NumberOfWorkers": 2,
            "Timeout": TIMEOUT_MINUTES,
            "Command": {
                "Name": "glueetl",
                "PythonVersion": "3",
                "ScriptLocation": location,
            },
            "DefaultArguments": arguments,
        }),
    )
    .await;
}

/// Run one row's job once and answer the `JobRun` reported after it has come to rest.
async fn run_row(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    role: &str,
    row: &Row,
) -> Value {
    stage_row(router, row).await;
    let location = stage_script(
        router,
        &format!("{SCRIPTS}{}.py", row.name),
        CASTS_A_COLUMN,
    )
    .await;
    create_job(router, role, row, &location).await;
    let job_name = row.job_name();
    let started = ok(router, "StartJobRun", &json!({ "JobName": &job_name })).await;
    let run_id = started["JobRunId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {:?}: StartJobRun must answer a JobRunId", row.case))
        .to_string();
    run_at_rest(router, engine, row.case, &job_name, &run_id).await
}

/// The partition values the catalog holds for a table, one entry per registered partition.
async fn registered_partitions(router: &MultiServiceRouter, table: &str) -> Vec<String> {
    let read = ok(
        router,
        "GetPartitions",
        &json!({ "DatabaseName": DATABASE, "TableName": table }),
    )
    .await;
    let mut values: Vec<String> = read["Partitions"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|partition| {
            partition["Values"]
                .as_array()
                .unwrap_or(&Vec::new())
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect::<Vec<String>>()
                .join("/")
        })
        .collect();
    values.sort();
    values
}

/// The `ErrorMessage` a run reports, or the empty string for a run reporting none.
fn error_message(run: &Value) -> String {
    run.get("ErrorMessage")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The rows whose cast CANNOT read a cell and whose dialect therefore fails the run.
fn failing_rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cell no number can be read from, the dialect set in the script",
            name: "ansi-script",
            source: ONE_UNCONVERTIBLE_CELL,
            cast_to: "double",
            dialect: Dialect::InScript("true"),
            names: Some("'not-a-number'"),
        },
        Row {
            case: "the same source, the dialect set through the run's own --conf argument",
            name: "ansi-conf",
            source: ONE_UNCONVERTIBLE_CELL,
            cast_to: "double",
            dialect: Dialect::ThroughTheRunsConf,
            names: Some("'not-a-number'"),
        },
        Row {
            case: "a cast to a whole number instead",
            name: "ansi-bigint",
            source: WHOLE_NUMBERS_WITH_ONE_UNCONVERTIBLE_CELL,
            cast_to: "bigint",
            dialect: Dialect::InScript("true"),
            names: Some("'not-a-number'"),
        },
        Row {
            case: "a cast to a truth value of text spelling neither",
            name: "ansi-boolean",
            source: TRUTH_VALUES_WITH_ONE_UNCONVERTIBLE_CELL,
            cast_to: "boolean",
            dialect: Dialect::InScript("true"),
            names: Some("'not-a-number'"),
        },
        Row {
            case: "a cell holding empty text, which no number can be read from either",
            name: "ansi-empty",
            source: ONE_EMPTY_CELL,
            cast_to: "double",
            dialect: Dialect::InScript("true"),
            names: Some("''"),
        },
    ]
}

/// The rows whose run must be admitted, each for a reason of its own.
fn admitted_rows() -> Vec<Row> {
    vec![
        Row {
            case: "the same unconvertible cell under the default dialect",
            name: "default-dialect",
            source: ONE_UNCONVERTIBLE_CELL,
            cast_to: "double",
            dialect: Dialect::Default,
            names: None,
        },
        Row {
            case: "the same cell with the dialect explicitly off",
            name: "ansi-off",
            source: ONE_UNCONVERTIBLE_CELL,
            cast_to: "double",
            dialect: Dialect::InScript("false"),
            names: None,
        },
        Row {
            case: "a source every cell of which converts, the dialect on",
            name: "ansi-convertible",
            source: CONVERTIBLE,
            cast_to: "double",
            dialect: Dialect::InScript("true"),
            names: None,
        },
        Row {
            case: "a cell holding no value at all, the dialect on",
            name: "ansi-absent",
            source: ONE_ABSENT_CELL,
            cast_to: "double",
            dialect: Dialect::InScript("true"),
            names: None,
        },
    ]
}

/// A cast the ANSI dialect is in force for FAILS the run over a value it cannot read: the run
/// comes to rest `FAILED` carrying the script's own failure, which names the value and the
/// type it could not be read as — and the run's sink effects are not applied, so there is no
/// object under the output prefix and no partition on the target table.
#[tokio::test]
async fn a_cast_the_ansi_dialect_is_on_for_fails_the_run_over_a_value_it_cannot_read() {
    let (router, engine) = emulator_with_catalog_and_s3();
    create_bucket(&router).await;
    create_database(&router).await;
    let role = job_role(&engine, "cast-dialect-failing-role");

    for row in failing_rows() {
        let expected = row
            .names
            .unwrap_or_else(|| panic!("case {:?}: the row must name a value", row.case));
        let run = run_row(&router, &engine, &role, &row).await;
        assert_eq!(
            run.get("JobRunState").and_then(Value::as_str),
            Some(JOB_RUN_STATE_FAILED),
            "case {:?}: expected the run to come to rest {JOB_RUN_STATE_FAILED}, got {run}",
            row.case
        );
        let message = error_message(&run);
        assert!(
            message.contains(expected),
            "case {:?}: expected the failure to name the value {expected}, got {message:?}",
            row.case
        );
        assert!(
            message.contains(&row.cast_to.to_uppercase()),
            "case {:?}: expected the failure to name the type {}, got {message:?}",
            row.case,
            row.cast_to.to_uppercase()
        );
        assert!(
            message.contains(ANSI_PROPERTY),
            "case {:?}: expected the failure to name {ANSI_PROPERTY}, got {message:?}",
            row.case
        );

        let written = keys_under(&router, row.case, &row.output_prefix()).await;
        assert!(
            written.is_empty(),
            "case {:?}: a run that produced no data leaves no object, got {written:?}",
            row.case
        );
        let partitions = registered_partitions(&router, &row.target_table()).await;
        assert!(
            partitions.is_empty(),
            "case {:?}: a run that produced no data registers no partition, got {partitions:?}",
            row.case
        );
    }
}

/// A cast the dialect does not fail is admitted, and the run then does its work: it comes to
/// rest `SUCCEEDED` with no `ErrorMessage`, leaves the objects its write left and registers
/// one partition per value of the key it partitioned on.
#[tokio::test]
async fn a_cast_the_dialect_admits_lets_the_run_write_and_register_what_it_computed() {
    let (router, engine) = emulator_with_catalog_and_s3();
    create_bucket(&router).await;
    create_database(&router).await;
    let role = job_role(&engine, "cast-dialect-admitted-role");

    for row in admitted_rows() {
        let run = run_row(&router, &engine, &role, &row).await;
        assert_eq!(
            run.get("JobRunState").and_then(Value::as_str),
            Some(JOB_RUN_STATE_SUCCEEDED),
            "case {:?}: expected the run to come to rest {JOB_RUN_STATE_SUCCEEDED}, got {run}",
            row.case
        );
        assert_eq!(
            error_message(&run),
            "",
            "case {:?}: a run that failed at nothing reports no error, got {run}",
            row.case
        );

        let written = keys_under(&router, row.case, &row.output_prefix()).await;
        assert!(
            !written.is_empty(),
            "case {:?}: the write must leave its objects, got {written:?}",
            row.case
        );
        assert_eq!(
            registered_partitions(&router, &row.target_table()).await,
            vec!["2024-01-01".to_string(), "2024-01-02".to_string()],
            "case {:?}: the sink registers one partition per value of the key",
            row.case
        );
    }
}
