// SPDX-License-Identifier: CC0-1.0

//! A PROBE of what the step-command environment does NOT provide: a command line whose command
//! is outside the programs a cluster's nodes carry answers no success for work nothing ran.
//!
//! THE RULE: a step's terminal state IS the status of what it submitted — "for a step to be
//! considered complete, the main function must exit with a zero exit code" (`AddJobFlowSteps`)
//! — so a command the node has no program for leaves the step short of completion and leaves
//! the store untouched. The tools this emulator installs on a node answer for the invocations
//! they perform and for nothing else, and nothing a caller can write makes that list longer.
//!
//! The rows span the ways a command line can fall outside it: an example the MapReduce examples
//! driver does not carry, an S3DistCp option the tool is not asked for here, a filesystem-shell
//! command the distribution's shell does not perform, and a program no application installed —
//! beside the positive control, which is the same shape of command line that DOES run.

use serde_json::Value;

use crate::spark_step_application::{drained, emulator, keys_under, s3, BUCKET};
use crate::step_hadoop_mapreduce_tools::launch_command_step;

/// One row: the command a step submits, and whether the node has a program that performs it.
struct Row {
    case: &'static str,
    args: Vec<String>,
    /// Set for the one row whose command the node really performs.
    performed: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the positive control: an example the driver carries",
            args: vec!["hadoop-mapreduce-examples", "pi", "1", "2"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            performed: true,
        },
        Row {
            case: "an example the driver does not carry",
            args: vec!["hadoop-mapreduce-examples", "wordcount", "/in", "/out"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            performed: false,
        },
        Row {
            case: "an S3DistCp option this tool is not asked for",
            args: vec![
                "s3-dist-cp".to_string(),
                format!("--src=s3://{BUCKET}/probe/"),
                format!("--dest=s3://{BUCKET}/probed/"),
                "--deleteOnSuccess".to_string(),
            ],
            performed: false,
        },
        Row {
            case: "a filesystem-shell command the distribution's shell does not perform here",
            args: vec![
                "hadoop".to_string(),
                "fs".to_string(),
                "-chown".to_string(),
                "hadoop".to_string(),
                format!("s3://{BUCKET}/probe/body"),
            ],
            performed: false,
        },
        Row {
            case: "a program no application of the cluster installed",
            args: vec!["sqoop".to_string(), "version".to_string()],
            performed: false,
        },
    ]
}

/// Every row: only the command the node has a program for completes, and no row leaves an
/// object behind under the prefix its command named.
#[tokio::test]
async fn a_command_the_node_has_no_program_for_answers_no_success() {
    let router = emulator();
    let (status, answered) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );

    let rows = rows();
    // Every cluster is launched before any is waited on, so the rows run beside each other.
    let mut launched: Vec<String> = Vec::new();
    for row in &rows {
        launched.push(launch_command_step(&router, row.case, &row.args, None).await);
    }

    for (row, cluster_id) in rows.iter().zip(&launched) {
        let case = row.case;
        let steps: Vec<Value> = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        let state = step["Status"]["State"].as_str().unwrap_or_default();
        if row.performed {
            assert_eq!(
                state, "COMPLETED",
                "case {case:?}: expected the step its command completed, got {step}"
            );
        } else {
            assert_ne!(
                state, "COMPLETED",
                "case {case:?}: a command nothing performed is no completion, got {step}"
            );
        }
    }
    let probed = keys_under(&router, "the probed prefix", "probed/").await;
    assert!(
        probed.is_empty(),
        "no row writes an object for a command nothing performed, got {probed:?}"
    );
}
