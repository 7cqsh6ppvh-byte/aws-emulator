// SPDX-License-Identifier: CC0-1.0

//! The NEGATIVE half of the write a step performs through the cluster's Hive metastore: a
//! statement that could not write reports no success and leaves the table's data as it was.
//!
//! THE RULE this suite asserts: the rows an insert writes are computed by the engine over the
//! relations the statement names and written under the location the catalog records for the
//! target, so a statement the catalog or the engine refuses FAILS its step carrying that
//! refusal — a target the metastore holds nothing under, a source it holds nothing under, a
//! row whose values do not fit the target's columns — and nothing is written at the target's
//! location. The POSITIVE half, and the layout of what is written, is
//! `crate::glue_catalog_table_writes`'s.
//!
//! Every case drives the real HTTP path through the router's `dispatch`, against one emulator
//! carrying Amazon EMR, the Glue Data Catalog and Amazon S3 over one shared engine
//! (`crate::glue_metastore_steps::Pairing`).

use serde_json::json;

use crate::glue_metastore_steps::{sql_step, Pairing};
use crate::job_flow_lifecycle::at;

/// The Glue database and the bucket these cases use.
const DATABASE: &str = "sim_refused_db";
const DATA_BUCKET: &str = "sim-refused-data";

/// The table the catalog holds, its data, and a name it holds nothing under.
const TARGET: &str = "ledger";
const SEEDED: &str = "1,alpha\n";
const ABSENT: &str = "ledger_absent";

/// THE RULE: a write the catalog or the engine refuses fails the step and writes nothing.
///
/// Rows differ along WHAT is refused: the target is a table the metastore holds nothing under,
/// the source is, and the row the statement writes carries more values than the target has
/// columns.
#[tokio::test]
async fn a_write_that_could_not_be_made_reports_no_success_and_writes_nothing() {
    let pairing = Pairing::new();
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
    pairing
        .glue(
            "CreateTable",
            json!({
                "DatabaseName": DATABASE,
                "TableInput": {
                    "Name": TARGET,
                    "StorageDescriptor": {
                        "Location": format!("s3://{DATA_BUCKET}/{TARGET}/"),
                        "Columns": [
                            { "Name": "id", "Type": "int" },
                            { "Name": "label", "Type": "string" },
                        ],
                        "SerdeInfo": { "Parameters": { "field.delim": "," } },
                    },
                },
            }),
        )
        .await;
    let (status, answered) = crate::spark_step_application::s3(
        pairing.router(),
        "PUT",
        &format!("/{DATA_BUCKET}/{TARGET}/000000_0"),
        SEEDED.as_bytes(),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "the table's data must be put, got {status} {}",
        String::from_utf8_lossy(&answered)
    );

    let cluster_id = pairing.glue_metastore_cluster("refused writes", 25).await;
    // (case, the statement, a fragment the step's failure must carry)
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "a target the metastore holds nothing under",
            format!("INSERT INTO {DATABASE}.{ABSENT} VALUES (2, 'beta')"),
            "Table or view not found",
        ),
        (
            "a source the metastore holds nothing under",
            format!(
                "INSERT INTO {DATABASE}.{TARGET} SELECT id, label FROM {DATABASE}.{ABSENT}"
            ),
            "Table or view not found",
        ),
        (
            "a row carrying more values than the target has columns",
            format!("INSERT INTO {DATABASE}.{TARGET} VALUES (2, 'beta', 'extra')"),
            "columns",
        ),
    ];
    let step_ids = pairing
        .add_steps(
            &cluster_id,
            cases
                .iter()
                .map(|(case, statement, _)| sql_step(case, "spark-sql", statement))
                .collect(),
        )
        .await;

    for ((case, _, fragment), step_id) in cases.iter().zip(&step_ids) {
        let step = pairing.await_terminal_step(case, &cluster_id, step_id).await;
        assert_eq!(
            at(&step, &["Status", "State"]).as_str(),
            Some("FAILED"),
            "case {case:?}: a write that could not be made is no success, got {step}"
        );
        let message = at(&step, &["Status", "FailureDetails", "Message"])
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            message.contains(fragment),
            "case {case:?}: the failure must carry {fragment:?}, got {message:?}"
        );
        // The target's data is exactly what it was: one object, holding the row it was
        // registered with.
        let (status, held) = crate::spark_step_application::s3(
            pairing.router(),
            "GET",
            &format!("/{DATA_BUCKET}?list-type=2&prefix={TARGET}/"),
            &[],
        )
        .await;
        let listing = String::from_utf8_lossy(&held).to_string();
        assert_eq!(
            status, 200,
            "case {case:?}: the listing must be served, got {status} with {listing}"
        );
        assert_eq!(
            listing.matches("<Key>").count(),
            1,
            "case {case:?}: nothing was written beside the table's own data, got {listing}"
        );
        let (status, body) = crate::spark_step_application::s3(
            pairing.router(),
            "GET",
            &format!("/{DATA_BUCKET}/{TARGET}/000000_0"),
            &[],
        )
        .await;
        let text = String::from_utf8_lossy(&body).to_string();
        assert_eq!(
            (status, text.as_str()),
            (200, SEEDED),
            "case {case:?}: the table's data is unchanged, got {status} with {text:?}"
        );
    }
}
