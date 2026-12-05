// SPDX-License-Identifier: CC0-1.0

//! A `command-runner.jar` step whose command is one of the HADOOP/MAPREDUCE tools an Amazon EMR
//! release installs on its nodes, end to end over the wire, with Amazon S3 mounted beside
//! Amazon EMR on one engine (the harness `tests/all/spark_step_application.rs` owns).
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation), so a step's arguments are a command line and the commands an Amazon EMR
//! release installs are commands of it: the command RUNS, its own side effects happen, and the
//! step ends in the status it exited with — zero is the step's completion, as `AddJobFlowSteps`
//! documents, and the terminal state carries no failure the command did not report.
//!
//! The rows span the tools and what each is asked for: the MapReduce examples driver over two
//! sample counts, and S3DistCp with one capture group, with several, with no grouping at all,
//! over a source holding nothing, and over a source the store refuses — which is the row that
//! shows a job that could not copy is the tool's own non-zero exit rather than a success for a
//! write nothing made.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::spark_step_application::{
    drained, emr_ok, emulator, keys_under, object, put_object, s3, BUCKET,
};

/// The roles a launch names, as the harness names them.
pub(crate) const INSTANCE_PROFILE: &str = "EMR_EC2_DefaultRole";
pub(crate) const SERVICE_ROLE: &str = "EMR_DefaultRole";

/// A kept-alive cluster that installs Hadoop, carrying one step with `args` — and the security
/// configuration `security` where a row names one.
pub(crate) async fn launch_command_step(
    router: &MultiServiceRouter,
    name: &str,
    args: &[String],
    security: Option<&str>,
) -> String {
    let mut launch = json!({
        "Name": name,
        "ReleaseLabel": "emr-6.15.0",
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Applications": [{ "Name": "Hadoop" }, { "Name": "Spark" }],
        "StepConcurrencyLevel": 1,
        "Steps": [{
            "Name": name,
            "ActionOnFailure": "CONTINUE",
            "HadoopJarStep": { "Jar": "command-runner.jar", "Args": args },
        }],
        "Instances": {
            "InstanceCount": 1,
            "MasterInstanceType": "m5.xlarge",
            "KeepJobFlowAliveWhenNoSteps": true,
        },
    });
    if let Some(named) = security {
        launch["SecurityConfiguration"] = Value::String(named.to_string());
    }
    let launched = emr_ok(router, "RunJobFlow", launch).await;
    launched["JobFlowId"]
        .as_str()
        .expect("RunJobFlow answers a JobFlowId")
        .to_string()
}

/// One row: the command a step submits, the state it must end in, and what the store must hold
/// under the row's own output prefix afterwards.
struct Row {
    case: &'static str,
    args: Vec<String>,
    state: &'static str,
    /// `(key, contents)` the command must have written, where it writes any.
    wrote: Vec<(String, String)>,
    /// The prefix whose whole contents the row names above, so an object the job must NOT have
    /// written is caught as well.
    under: Option<String>,
}

/// The lines one input shard holds, written by this suite so the aggregate's contents are its
/// own arithmetic rather than the emulator's.
fn shard_lines(shard: usize) -> String {
    format!("shard-{shard}-first\nshard-{shard}-second\n")
}

/// How many shards the grouping rows read.
const SHARDS: usize = 12;

/// The two days the several-groups row spreads its objects over, and the year they lie in:
/// the grouping expression captures the two apart, so the name of each aggregate is the
/// concatenation of both of its capture groups.
const DAYS: [&str; 2] = ["02-01", "02-02"];
const YEAR: &str = "2026";

/// The expression the several-groups row groups by, which captures the year and the day
/// separately: a group's name is "the concatenation of the capture groups".
const DAILY_GROUP_BY: &str = r"--groupBy=.*/access-([0-9]{4})-([0-9]{2}-[0-9]{2})-part-[0-9]+\.log";

fn rows() -> Vec<Row> {
    // The members of a group are concatenated in the order of their KEYS, which is the order
    // the store lists them in rather than the numeric order of the shards.
    let mut ordered: Vec<usize> = (0..SHARDS).collect();
    ordered.sort_by_key(|shard| format!("shard-{shard}.log"));
    let aggregate: String = ordered.into_iter().map(shard_lines).collect();
    vec![
        Row {
            case: "the examples driver over one sample",
            args: vec!["hadoop-mapreduce-examples", "pi", "1", "1"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            state: "COMPLETED",
            wrote: Vec::new(),
            under: None,
        },
        Row {
            case: "the examples driver over ten samples across two maps",
            args: vec!["hadoop-mapreduce-examples", "pi", "2", "5"]
                .into_iter()
                .map(str::to_string)
                .collect(),
            state: "COMPLETED",
            wrote: Vec::new(),
            under: None,
        },
        Row {
            case: "one capture group, so every matching object is one aggregate",
            args: vec![
                "s3-dist-cp".to_string(),
                format!("--src=s3://{BUCKET}/shards/"),
                format!("--dest=s3://{BUCKET}/grouped/"),
                r"--groupBy=.*/(shard)-[0-9]+\.log".to_string(),
                "--targetSize=128".to_string(),
            ],
            state: "COMPLETED",
            // The decoy under the same prefix matches no group, so nothing of it is copied.
            wrote: vec![("grouped/shard".to_string(), aggregate)],
            under: Some("grouped/".to_string()),
        },
        Row {
            case: "several capture groups, so each concatenation is its own aggregate",
            args: vec![
                "s3-dist-cp".to_string(),
                format!("--src=s3://{BUCKET}/daily/"),
                format!("--dest=s3://{BUCKET}/by-day/"),
                DAILY_GROUP_BY.to_string(),
            ],
            state: "COMPLETED",
            wrote: DAYS
                .iter()
                .map(|day| {
                    (
                        format!("by-day/{YEAR}{day}"),
                        format!("{YEAR}-{day} first\n{YEAR}-{day} second\n"),
                    )
                })
                .collect(),
            under: Some("by-day/".to_string()),
        },
        Row {
            case: "no grouping at all, so every object is copied where it lay",
            args: vec![
                "s3-dist-cp".to_string(),
                format!("--src=s3://{BUCKET}/shards/"),
                format!("--dest=s3://{BUCKET}/copied/"),
            ],
            state: "COMPLETED",
            wrote: (0..SHARDS)
                .map(|shard| (format!("copied/shard-{shard}.log"), shard_lines(shard)))
                .chain([("copied/shard-99999.txt".to_string(), "decoy\n".to_string())])
                .collect(),
            under: Some("copied/".to_string()),
        },
        Row {
            case: "a source holding nothing, which is a job over no object",
            args: vec![
                "s3-dist-cp".to_string(),
                format!("--src=s3://{BUCKET}/absent/"),
                format!("--dest=s3://{BUCKET}/from-absent/"),
                r"--groupBy=.*/(shard)-[0-9]+\.log".to_string(),
            ],
            state: "COMPLETED",
            wrote: Vec::new(),
            under: Some("from-absent/".to_string()),
        },
        Row {
            case: "a source the store holds no bucket for, which the tool cannot copy",
            args: vec![
                "s3-dist-cp".to_string(),
                "--src=s3://emr-tools-no-such-bucket/in/".to_string(),
                format!("--dest=s3://{BUCKET}/refused/"),
            ],
            state: "FAILED",
            wrote: Vec::new(),
            under: Some("refused/".to_string()),
        },
    ]
}

/// Every row: the tool runs, the objects its job covered are really there, the ones outside it
/// are not, and the step's terminal state is the status the tool exited with.
#[tokio::test]
async fn a_hadoop_tool_step_runs_its_command_and_its_job_lands_in_the_store() {
    let router = emulator();
    let (status, answered) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    for shard in 0..SHARDS {
        put_object(
            &router,
            "the shards",
            &format!("shards/shard-{shard}.log"),
            shard_lines(shard).as_bytes(),
        )
        .await;
    }
    // An object under the same source that matches no group: a grouping job leaves it alone.
    put_object(&router, "the decoy", "shards/shard-99999.txt", b"decoy\n").await;
    for day in DAYS {
        for (part, line) in ["first", "second"].into_iter().enumerate() {
            put_object(
                &router,
                "the daily parts",
                &format!("daily/access-{YEAR}-{day}-part-{part}.log"),
                format!("{YEAR}-{day} {line}\n").as_bytes(),
            )
            .await;
        }
    }

    let rows = rows();
    // Every cluster is launched before any is waited on, so the rows run beside each other.
    let mut launched: Vec<String> = Vec::new();
    for row in &rows {
        launched.push(launch_command_step(&router, row.case, &row.args, None).await);
    }

    for (row, cluster_id) in rows.iter().zip(&launched) {
        let case = row.case;
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some(row.state),
            "case {case:?}: expected the state the command exited with, got {step}"
        );
        if row.state == "COMPLETED" {
            assert!(
                step["Status"]["FailureDetails"].is_null(),
                "case {case:?}: a completed step carries no failure, got {step}"
            );
        }
        for (key, expected) in &row.wrote {
            let held = object(&router, key).await;
            assert_eq!(
                held.as_deref(),
                Some(expected.as_str()),
                "case {case:?}: expected {key} to hold {expected:?}, got {held:?}"
            );
        }
        if let Some(prefix) = row.under.as_deref() {
            let mut listed = keys_under(&router, case, prefix).await;
            listed.sort();
            let mut expected: Vec<String> =
                row.wrote.iter().map(|(key, _held)| key.clone()).collect();
            expected.sort();
            assert_eq!(
                listed, expected,
                "case {case:?}: expected exactly the objects the job covered under {prefix}"
            );
        }
    }
    // The tool COPIES: every source object is still where it was, the decoy included.
    let mut sources = keys_under(&router, "the sources", "shards/").await;
    sources.sort();
    let mut expected: Vec<String> = (0..SHARDS)
        .map(|shard| format!("shards/shard-{shard}.log"))
        .chain(["shards/shard-99999.txt".to_string()])
        .collect();
    expected.sort();
    assert_eq!(
        sources, expected,
        "every source object stays where it was: the tool copies"
    );
}
