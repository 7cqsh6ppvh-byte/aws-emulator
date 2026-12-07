// SPDX-License-Identifier: CC0-1.0

//! What a step WRITES through the cluster's Hive metastore, and which metastore the node it
//! runs on resolves against, end to end over the wire.
//!
//! THE TWO RULES every case below asserts:
//!
//! * a statement whose effect is ROWS written into the data of a table of the cluster's Hive
//!   metastore is performed against that data: the rows the statement's source answers are
//!   written as an object under the location the catalog records for the table
//!   (`StorageDescriptor$Location`), laid out the way the table's own SerDe says its objects
//!   are, so a later read of that table answers them — and an `INSERT OVERWRITE` replaces the
//!   data that was there rather than adding to it.
//! * the configuration an application on a node runs with is the cluster's own with the
//!   specification that node's instance group has had applied over it, so a reconfiguration of
//!   the primary group's metastore classification changes which metastore that node's SQL
//!   client resolves a table in — "a list of new or modified configurations to apply for an
//!   instance group" (`InstanceGroupModifyConfig$Configurations` doc), applied `MERGE` or
//!   `OVERWRITE`.
//!
//! Every case drives the real HTTP path — `POST /` with an `awsJson1_1` body, and Amazon S3's
//! own REST surface — through the router's `dispatch`, against one emulator carrying Amazon
//! EMR, the Glue Data Catalog and Amazon S3 over one shared engine
//! (`crate::glue_metastore_steps::Pairing`). Nothing reaches into any service's state struct:
//! the catalog is prepared through Glue's own operations, the data written and read through
//! Amazon S3's own, the group reconfigured through `ModifyInstanceGroups` and read back
//! through `ListInstanceGroups`, and a step only ever through
//! `AddJobFlowSteps`/`DescribeStep`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::glue_metastore_steps::{command_step, sql_step, Pairing, GLUE_FACTORY};
use crate::job_flow_lifecycle::at;

/// The Glue database these cases register their tables in.
pub(crate) const DATABASE: &str = "sim_write_db";

/// Where those tables keep their data: the bucket, and the `s3://` root a table's location and
/// a command line's output object sit under.
const DATA_BUCKET: &str = "sim-write-data";
const DATA_ROOT: &str = "s3://sim-write-data";

/// How the objects of every table below are laid out, as its SerDe records it: one record per
/// line with the fields separated by a comma, which is what the writer has to lay a new object
/// out as and the reader has to decode it back from.
const FIELD_DELIMITER: &str = ",";

/// The property and value that make a cluster's Hive metastore the Glue Data Catalog.
const METASTORE_PROPERTY: &str = "hive.metastore.client.factory.class";

/// How long a poll for a reconfigured group keeps asking. The clock owes the group its
/// reconfiguration one transition span (3 s) after the modification, so this is well over it:
/// the condition is POLLED, so a wait that is over costs nothing, and a loaded host has room.
const RECONFIGURE_BUDGET: Duration = Duration::from_secs(20);

/// How long a poll waits between asks.
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Register `DATABASE` and the bucket the tables' data lives in.
pub(crate) async fn register_database(pairing: &Pairing) {
    let (status, answered) = crate::spark_step_application::s3(
        pairing.router(),
        "PUT",
        &format!("/{DATA_BUCKET}"),
        &[],
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    pairing
        .glue(
            "CreateDatabase",
            json!({ "DatabaseInput": { "Name": DATABASE } }),
        )
        .await;
}

/// Register one unpartitioned table of `DATABASE` over its own prefix of the bucket, with the
/// columns given and the comma-separated layout above.
pub(crate) async fn register_table(pairing: &Pairing, table: &str, columns: &[(&str, &str)]) {
    let columns: Vec<Value> = columns
        .iter()
        .map(|(name, kind)| json!({ "Name": name, "Type": kind }))
        .collect();
    pairing
        .glue(
            "CreateTable",
            json!({
                "DatabaseName": DATABASE,
                "TableInput": {
                    "Name": table,
                    "TableType": "EXTERNAL_TABLE",
                    "StorageDescriptor": {
                        "Location": format!("{DATA_ROOT}/{table}/"),
                        "Columns": columns,
                        "SerdeInfo": {
                            "Parameters": { "field.delim": FIELD_DELIMITER },
                        },
                    },
                },
            }),
        )
        .await;
}

/// Put `body` at `key` of that bucket, the way a client lays a table's data out.
pub(crate) async fn put_object(pairing: &Pairing, key: &str, body: &str) {
    let (status, answered) = crate::spark_step_application::s3(
        pairing.router(),
        "PUT",
        &format!("/{DATA_BUCKET}/{key}"),
        body.as_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "PutObject {key} must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
}

/// The text of the object at `key`, or `None` when the store holds none.
async fn object_text(pairing: &Pairing, key: &str) -> Option<String> {
    let (status, answered) = crate::spark_step_application::s3(
        pairing.router(),
        "GET",
        &format!("/{DATA_BUCKET}/{key}"),
        &[],
    )
    .await;
    (200..300)
        .contains(&status)
        .then(|| String::from_utf8_lossy(&answered).to_string())
}

/// The keys the store holds under `prefix`, read through `ListObjectsV2`.
async fn keys_under(pairing: &Pairing, case: &str, prefix: &str) -> Vec<String> {
    let (status, listing) = crate::spark_step_application::s3(
        pairing.router(),
        "GET",
        &format!("/{DATA_BUCKET}?list-type=2&prefix={prefix}"),
        &[],
    )
    .await;
    let listing = String::from_utf8_lossy(&listing).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: listing s3://{DATA_BUCKET}/{prefix} must succeed, got {status} with \
         {listing}"
    );
    listing
        .split("<Key>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</Key>").map(|(key, _)| key.to_string()))
        .collect()
}

/// Every record the objects under one table's location hold, sorted so the comparison is about
/// the rows rather than about which object a writer put them in.
pub(crate) async fn rows_under(pairing: &Pairing, case: &str, table: &str) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for key in keys_under(pairing, case, &format!("{table}/")).await {
        let text = object_text(pairing, &key).await.unwrap_or_else(|| {
            panic!("case {case:?}: the store listed {key} and must serve it")
        });
        rows.extend(
            text.lines()
                .filter(|line| !line.trim().is_empty())
                .map(str::to_string),
        );
    }
    rows.sort();
    rows
}

/// One row of the write table: the table the statement writes into, what it already holds, the
/// statement a step submits and the rows the table must hold afterwards.
struct WriteCase {
    /// What this row is about.
    case: &'static str,
    /// The table the row registers and the statement writes into.
    table: &'static str,
    /// That table's columns, in declaration order.
    columns: &'static [(&'static str, &'static str)],
    /// The object the table's location already holds, where the row seeds one.
    seeded: Option<&'static str>,
    /// Another table the statement READS, with its own columns and data.
    source: Option<(&'static str, &'static str)>,
    /// The SQL client of the cluster the command names.
    client: &'static str,
    /// Whether the command arrives as a whole shell command line rather than as the step's own
    /// argument list.
    wrapped: bool,
    /// The statement the step submits.
    statement: String,
    /// The records the table's location must hold once the step has run, sorted.
    held: &'static [&'static str],
}

/// THE RULE, over the forms a statement writes a Data Catalog table's rows in: the step
/// settles `COMPLETED`, the rows the statement answered are objects under the table's
/// registered location laid out as its SerDe declares, and a later read of the same table
/// through the same metastore answers them.
///
/// Rows differ along: the source the rows come from (`VALUES`, a projection of literals, a
/// query over another table of the catalog), whether the statement names the target's columns
/// and in which order, whether the location already holds data, whether the statement appends
/// or OVERWRITES, which SQL client of the cluster the command names, and whether the command
/// arrives as the step's own argument list or as one whole shell command line.
#[tokio::test]
async fn the_rows_a_statement_writes_land_under_the_tables_registered_location() {
    let pairing = Pairing::new();
    register_database(&pairing).await;

    let pair: &[(&str, &str)] = &[("id", "int"), ("label", "string")];
    let cases: Vec<WriteCase> = vec![
        WriteCase {
            case: "a VALUES insert into a table whose location holds nothing",
            table: "w_values",
            columns: pair,
            seeded: None,
            source: None,
            client: "spark-sql",
            wrapped: false,
            statement: format!("INSERT INTO {DATABASE}.w_values VALUES (1, 'alpha')"),
            held: &["1,alpha"],
        },
        WriteCase {
            case: "a projection of literals, appended beside the rows already there",
            table: "w_select",
            columns: pair,
            seeded: Some("1,alpha\n"),
            source: None,
            client: "hive",
            wrapped: true,
            statement: format!("INSERT INTO {DATABASE}.w_select SELECT 2, 'beta'"),
            held: &["1,alpha", "2,beta"],
        },
        WriteCase {
            case: "an insert naming the target's columns in another order",
            table: "w_columns",
            columns: pair,
            seeded: None,
            source: None,
            client: "spark-sql",
            wrapped: false,
            statement: format!(
                "INSERT INTO {DATABASE}.w_columns (label, id) VALUES ('gamma', 3)"
            ),
            held: &["3,gamma"],
        },
        WriteCase {
            case: "a query over another table of the catalog",
            table: "w_from_table",
            columns: pair,
            seeded: None,
            source: Some(("w_source", "7,delta\n")),
            client: "spark-sql",
            wrapped: true,
            statement: format!(
                "INSERT INTO {DATABASE}.w_from_table SELECT id, label FROM {DATABASE}.w_source"
            ),
            held: &["7,delta"],
        },
        WriteCase {
            case: "an overwrite, which replaces the data that was there",
            table: "w_overwrite",
            columns: pair,
            seeded: Some("1,alpha\n2,beta\n"),
            source: None,
            client: "hive",
            wrapped: false,
            statement: format!(
                "INSERT OVERWRITE TABLE {DATABASE}.w_overwrite VALUES (9, 'omega')"
            ),
            held: &["9,omega"],
        },
        WriteCase {
            case: "a value the statement writes as no value at all",
            table: "w_null",
            columns: pair,
            seeded: None,
            source: None,
            client: "spark-sql",
            wrapped: false,
            // `\N` is the text Hive writes a NULL as when a table names no other
            // (`serialization.null.format`), which is what the reader takes as no value.
            statement: format!("INSERT INTO {DATABASE}.w_null VALUES (4, NULL)"),
            held: &["4,\\N"],
        },
    ];

    for case in &cases {
        register_table(&pairing, case.table, case.columns).await;
        if let Some(seeded) = case.seeded {
            put_object(&pairing, &format!("{}/000000_0", case.table), seeded).await;
        }
        if let Some((source, data)) = case.source {
            register_table(&pairing, source, case.columns).await;
            put_object(&pairing, &format!("{source}/000000_0"), data).await;
        }
    }

    // Every case writes its OWN table, so the steps run at once and each row's assertions are
    // about its own table's location.
    let cluster_id = pairing.glue_metastore_cluster("catalog writes", 25).await;
    let steps: Vec<Value> = cases
        .iter()
        .map(|case| {
            if case.wrapped {
                command_step(
                    case.case,
                    json!([
                        "bash",
                        "-c",
                        format!(
                            "set -eu; {} -e \"{};\" > /tmp/out.txt 2>&1; \
                             aws s3 cp /tmp/out.txt {DATA_ROOT}/results/{}.txt",
                            case.client, case.statement, case.table
                        )
                    ]),
                )
            } else {
                sql_step(case.case, case.client, &case.statement)
            }
        })
        .collect();
    let step_ids = pairing.add_steps(&cluster_id, steps).await;

    for (case, step_id) in cases.iter().zip(&step_ids) {
        let step = pairing
            .await_terminal_step(case.case, &cluster_id, step_id)
            .await;
        assert_eq!(
            at(&step, &["Status", "State"]).as_str(),
            Some("COMPLETED"),
            "case {:?}: the statement was performed, so the step completed, got {step}",
            case.case
        );
        let held = rows_under(&pairing, case.case, case.table).await;
        let expected: Vec<String> = {
            let mut expected: Vec<String> =
                case.held.iter().map(|row| (*row).to_string()).collect();
            expected.sort();
            expected
        };
        assert_eq!(
            held, expected,
            "case {:?}: expected the location to hold {expected:?}, got {held:?}",
            case.case
        );
    }

    // A LATER READ of each table answers the rows that were written: the same metastore, the
    // same objects, read back through a command line that carries what the client printed to
    // Amazon S3 — which is how a client reads a step's answer.
    let reads: Vec<Value> = cases
        .iter()
        .map(|case| {
            command_step(
                case.case,
                json!([
                    "bash",
                    "-c",
                    format!(
                        "set -eu; hive -S -e \"SELECT count(*) FROM {DATABASE}.{};\" \
                         > /tmp/count.txt 2>&1; \
                         aws s3 cp /tmp/count.txt {DATA_ROOT}/counts/{}.txt",
                        case.table, case.table
                    )
                ]),
            )
        })
        .collect();
    let read_ids = pairing.add_steps(&cluster_id, reads).await;
    for (case, step_id) in cases.iter().zip(&read_ids) {
        let step = pairing
            .await_terminal_step(case.case, &cluster_id, step_id)
            .await;
        assert_eq!(
            at(&step, &["Status", "State"]).as_str(),
            Some("COMPLETED"),
            "case {:?}: the read of the written table completed, got {step}",
            case.case
        );
        let counted = object_text(&pairing, &format!("counts/{}.txt", case.table))
            .await
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the command line must have carried its output to Amazon S3",
                    case.case
                )
            });
        assert_eq!(
            counted.trim(),
            case.held.len().to_string(),
            "case {:?}: the read must answer the rows that were written, got {counted:?}",
            case.case
        );
    }
}

/// THE RULE for a reconfiguration: the metastore a node's SQL client resolves a table in
/// follows from the configuration IN FORCE on that node's instance group, so the identical
/// Hive step answers nothing on a cluster whose configuration selects no Glue metastore and
/// answers the table's rows once the primary group has had that classification applied.
///
/// Rows differ along the classification that carries the metastore property (`hive-site`, the
/// Hive configuration file, and `spark-hive-site`, the one Spark SQL reads) and the
/// reconfiguration type the modification states (`OVERWRITE` and `MERGE`), both of which the
/// model names (`InstanceGroupModifyConfig$ReconfigurationType`).
#[tokio::test]
async fn a_reconfigured_primary_group_changes_which_metastore_a_step_resolves_against() {
    let pairing = Pairing::new();
    register_database(&pairing).await;
    register_table(&pairing, "takings", &[("id", "int"), ("label", "string")]).await;
    put_object(&pairing, "takings/000000_0", "1,alpha\n2,beta\n3,gamma\n").await;

    let cases: [(&str, &str, &str); 2] = [
        (
            "the Hive configuration file, overwritten",
            "hive-site",
            "OVERWRITE",
        ),
        (
            "the Spark SQL configuration file, merged",
            "spark-hive-site",
            "MERGE",
        ),
    ];

    for (index, (case, classification, reconfiguration)) in cases.iter().enumerate() {
        // A cluster of this case's own, launched with a classification that selects NO
        // metastore: what changes between the two halves below is only the group's
        // reconfiguration.
        let cluster_id = pairing
            .cluster(
                case,
                1,
                json!([{
                    "Classification": "hive-site",
                    "Properties": { "hive.metastore.schema.verification": "false" },
                }]),
            )
            .await;
        let group_id = primary_group(&pairing, &cluster_id).await;

        // The control: before the group carries a classification selecting the Glue Data
        // Catalog, the identical step does not answer the table's rows — there is no metastore
        // on that node for the name to resolve in.
        let before = counted_rows(&pairing, &cluster_id, case, &format!("before{index}")).await;
        assert_ne!(
            before.trim(),
            "3",
            "case {case:?}: no metastore of this node resolves the table yet, got {before:?}"
        );

        let version = configurations_version(&pairing, &cluster_id, &group_id).await;
        pairing
            .emr(
                "ModifyInstanceGroups",
                json!({
                    "ClusterId": &cluster_id,
                    "InstanceGroups": [{
                        "InstanceGroupId": &group_id,
                        "ReconfigurationType": reconfiguration,
                        "Configurations": [{
                            "Classification": classification,
                            "Properties": {
                                METASTORE_PROPERTY: GLUE_FACTORY,
                                "hive.metastore.schema.verification": "false",
                            },
                        }],
                    }],
                }),
            )
            .await;
        await_applied_reconfiguration(&pairing, &cluster_id, &group_id, case, version).await;

        let after = counted_rows(&pairing, &cluster_id, case, &format!("after{index}")).await;
        assert_eq!(
            after.trim(),
            "3",
            "case {case:?}: the reconfigured group's metastore resolves the table, so the \
             count is the rows it holds, got {after:?}"
        );
    }
}

/// The id of the instance group that runs the cluster's primary node — "valid values are
/// MASTER, CORE or TASK" (`InstanceGroupConfig$InstanceRole` doc) — read through
/// `ListInstanceGroups`.
async fn primary_group(pairing: &Pairing, cluster_id: &str) -> String {
    let out = pairing
        .emr("ListInstanceGroups", json!({ "ClusterId": cluster_id }))
        .await;
    out["InstanceGroups"]
        .as_array()
        .unwrap_or_else(|| panic!("ListInstanceGroups must answer the groups, got {out}"))
        .iter()
        .find(|group| group["InstanceGroupType"].as_str() == Some("MASTER"))
        .and_then(|group| group["Id"].as_str())
        .unwrap_or_else(|| panic!("the cluster runs a primary group, got {out}"))
        .to_string()
}

/// One group's `ConfigurationsVersion`, as `ListInstanceGroups` reports it.
async fn configurations_version(pairing: &Pairing, cluster_id: &str, group_id: &str) -> i64 {
    let out = pairing
        .emr("ListInstanceGroups", json!({ "ClusterId": cluster_id }))
        .await;
    out["InstanceGroups"]
        .as_array()
        .unwrap_or_else(|| panic!("ListInstanceGroups must answer the groups, got {out}"))
        .iter()
        .find(|group| group["Id"].as_str() == Some(group_id))
        .and_then(|group| group["ConfigurationsVersion"].as_i64())
        .unwrap_or_default()
}

/// Poll `ListInstanceGroups` until the group is back `RUNNING` with a version above `version`,
/// which is the group's own report that the reconfiguration has been applied.
async fn await_applied_reconfiguration(
    pairing: &Pairing,
    cluster_id: &str,
    group_id: &str,
    case: &str,
    version: i64,
) {
    let deadline = Instant::now() + RECONFIGURE_BUDGET;
    loop {
        let out = pairing
            .emr("ListInstanceGroups", json!({ "ClusterId": cluster_id }))
            .await;
        let group = out["InstanceGroups"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: the groups are reported, got {out}"))
            .iter()
            .find(|group| group["Id"].as_str() == Some(group_id))
            .cloned()
            .unwrap_or(Value::Null);
        let state = at(&group, &["Status", "State"])
            .as_str()
            .unwrap_or_default()
            .to_string();
        let now = group["ConfigurationsVersion"].as_i64().unwrap_or_default();
        let applied = group["LastSuccessfullyAppliedConfigurationsVersion"]
            .as_i64()
            .unwrap_or_default();
        if state == "RUNNING" && now > version && applied == now {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group must return to RUNNING with a version above {version}, \
             last saw {state:?} at {now} (applied {applied}) in {group}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Run the Hive count over the seeded table as a whole command line, carrying what the client
/// printed to Amazon S3, and answer the text that object holds — which is what a client reads
/// a step's answer out of.
async fn counted_rows(pairing: &Pairing, cluster_id: &str, case: &str, key: &str) -> String {
    let line = format!(
        "hive -S -e \"SELECT count(*) FROM {DATABASE}.takings;\" > /tmp/out.txt 2>&1; \
         aws s3 cp /tmp/out.txt {DATA_ROOT}/counts/{key}.txt"
    );
    let step_ids = pairing
        .add_steps(cluster_id, vec![command_step(case, json!(["bash", "-c", line]))])
        .await;
    pairing
        .await_terminal_step(case, cluster_id, &step_ids[0])
        .await;
    object_text(pairing, &format!("counts/{key}.txt"))
        .await
        .unwrap_or_default()
}
