// SPDX-License-Identifier: CC0-1.0

//! TWO RUNS OF ONE APPLICATION: every job run an application holds is executed and comes to
//! rest, whichever other run of that application is still in flight.
//!
//! RULE: a job run submitted while another run of the same application is still in flight is
//! not left in the state its submit returned — every submitted run of an application is
//! performed and settles terminally — and a run whose program RAISED rests in the modelled
//! failure state carrying that program's own exception type and message.
//!
//! The runs go in back-to-back over the real router, exactly as a client submits them, and each
//! is then polled for the CONDITION (a terminal `JobRunState`) rather than waited out.

use bytes::Bytes;
use serde_json::json;

use super::application_lifecycle::{
    create_application, emulator, given_spark_bucket, put_object, settled_job_run,
    start_job_run, started_application, EXECUTION_ROLE, SPARK_BUCKET,
};

/// A program that computes and ends, through the Spark runtime a submitted program runs on.
const COMPUTING_PROGRAM: &str = r#"
from pyspark.sql import SparkSession

spark = SparkSession.builder.appName("counts").getOrCreate()
total = spark.sparkContext.parallelize(range(1, 11), 2).map(lambda value: value * 2).sum()
if total != 110:
    raise AssertionError("the partitions did not add up: %s" % (total,))
spark.stop()
"#;

/// The exception the raising program ends on, and the message it carries — which is what the
/// run that ran it must report, because the failure is the PROGRAM's and not this emulator's.
const RAISED_TYPE: &str = "RuntimeError";
const RAISED_MESSAGE: &str = "the input partition is empty";

/// ... and that program, which raises it after its session has run a job.
const RAISING_PROGRAM: &str = r#"
from pyspark.sql import SparkSession

spark = SparkSession.builder.appName("raiser").getOrCreate()
rows = spark.sparkContext.parallelize([1, 2, 3], 1).map(lambda value: value + 1).collect()
raise RuntimeError("the input partition is empty")
"#;

/// The rule above, over a SET of submissions: the rows differ along what it generalises over —
/// how many runs are submitted back-to-back on one application, which of them is the one that
/// raises, and whether the application was already running or is started BY the submits
/// (`autoStartConfiguration`).
#[tokio::test]
async fn every_run_submitted_to_one_application_settles_terminally() {
    // (case, how many runs are submitted together, which of them raises, whether the
    //  application is started before the submits or by them)
    let rows: [(&str, usize, usize, bool); 3] = [
        ("two runs, the second raising", 2, 1, false),
        ("two runs, the first raising", 2, 0, false),
        ("three runs on an application the submits start", 3, 2, true),
    ];
    for (case, count, raising, started_by_the_submit) in rows {
        let router = emulator();
        given_spark_bucket(&router).await;
        let token = format!("tok-settle-{}", raising + count);
        // An application whose `autoStartConfiguration` starts it ON SUBMISSION is left at
        // `CREATED` for the submits to start; the other is brought up first.
        let application_id = if started_by_the_submit {
            let created = create_application(
                &router,
                json!({
                    "clientToken": token,
                    "releaseLabel": "emr-7.0.0",
                    "type": "SPARK",
                    "autoStartConfiguration": { "enabled": true },
                    "autoStopConfiguration": { "enabled": true, "idleTimeoutMinutes": 1 },
                    "maximumCapacity": { "cpu": "8vCPU", "memory": "32GB", "disk": "200GB" },
                }),
            )
            .await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: CreateApplication expected 200, got {} with {:?}",
                created.status, created.body
            );
            created
                .at("/applicationId")
                .as_str()
                .unwrap_or_default()
                .to_string()
        } else {
            started_application(&router, &token).await
        };

        let mut runs: Vec<String> = Vec::new();
        for ordinal in 0..count {
            let key = format!("settle/{ordinal}/program.py");
            let program = if ordinal == raising {
                RAISING_PROGRAM
            } else {
                COMPUTING_PROGRAM
            };
            put_object(&router, &key, Bytes::from(program.to_string())).await;
            let answer = start_job_run(
                &router,
                &application_id,
                json!({
                    "clientToken": format!("job-settle-{ordinal}"),
                    "executionRoleArn": EXECUTION_ROLE,
                    "jobDriver": {
                        "sparkSubmit": { "entryPoint": format!("s3://{SPARK_BUCKET}/{key}") }
                    },
                }),
            )
            .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: StartJobRun expected 200, got {} with {:?}",
                answer.status, answer.body
            );
            runs.push(
                answer
                    .at("/jobRunId")
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }

        for (ordinal, job_run_id) in runs.iter().enumerate() {
            let settled = settled_job_run(&router, &application_id, job_run_id).await;
            let state = settled.at("/jobRun/state");
            let details = settled
                .at("/jobRun/stateDetails")
                .as_str()
                .unwrap_or_default()
                .to_string();
            if ordinal == raising {
                assert_eq!(
                    state,
                    json!("FAILED"),
                    "case {case:?}: run {ordinal} raised, so it must rest in FAILED, got \
                     {state:?} with {details:?}"
                );
                for carried in [RAISED_TYPE, RAISED_MESSAGE] {
                    assert!(
                        details.contains(carried),
                        "case {case:?}: run {ordinal} must report the program's own \
                         {carried:?}, got {details:?}"
                    );
                }
            } else {
                assert_eq!(
                    state,
                    json!("SUCCESS"),
                    "case {case:?}: run {ordinal} ran to its end, so it must rest in \
                     SUCCESS, got {state:?} with {details:?}"
                );
            }
        }
    }
}
