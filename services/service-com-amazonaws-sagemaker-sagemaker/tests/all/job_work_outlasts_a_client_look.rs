// SPDX-License-Identifier: CC0-1.0

//! WHETHER A CLIENT THAT LOOKS AGAIN ON ITS OWN CADENCE SEES A JOB'S WORK AT ALL.
//!
//! RULE — while a job's primary status is the non-terminal one its create returns, the stages
//! the model documents under that status are laid out over a window WIDER than the interval a
//! client looks again on, so a poller reading on that cadence necessarily finds the job in one
//! of the stages that run its work, and the job's own report names every stage it was in. The
//! stages are the only way a client learns the work is under way — `DescribeTrainingJob`'s
//! `SecondaryStatus` groups `Starting`, the optional `Downloading`, `Training` and `Uploading`
//! under `InProgress` and `DescribeAutoMLJobV2`'s `AutoMLJobSecondaryStatus` groups
//! `AnalyzingData` through `CandidateDefinitionsGenerated` the same way — and a client learns
//! them only by POLLING, so a window narrower than one of its looks is gone between two of them
//! and the job is read accepted and then already terminal, with no observable phase of work in
//! between. A real job's phases take minutes, so a client that watches them sleeps between
//! reads rather than spinning: the floor on that window is what this suite is about, and it is
//! what tells a job that ran from one that was accepted and instantly marked done.
//!
//! The table's rows span what the rule generalises over: the KIND of walk (a training job's and
//! an AutoML job V2's — the two lifecycles of this service whose non-terminal status the model
//! documents as an ordered sequence of stages), how many stages the work has (a job with no
//! channel at all has the FEWEST of them, which is the binding case, then one channel and two),
//! and what the job's container states about its own work (nothing at all, a couple of seconds,
//! and far more than any client would wait for).
//!
//! Every poll below is a look for the CONDITION under a deadline far longer than any span this
//! state gives a job's work, nothing sleeps outside that loop, and no claim rests on how fast
//! this host ran: what a poller observed is weighed beside the window the JOB ITSELF reports,
//! out of its own instants.
//!
//! Driven over the emulator's own Amazon S3 and IAM mounted beside SageMaker on ONE shared
//! engine, through the real wire, on the harness [`crate::training_job_execution`] builds rather
//! than a second copy of it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::training_job_execution::{
    channel, csv_records, read_and_write, str_field, training_body, Emulator, BUCKET,
};

/// How coarsely a CLIENT of this emulator looks again while it waits for a job's work: the
/// interval a progress poller reads the job on.
///
/// Tens of seconds, the cadence a client gives a lifecycle whose phases take minutes on the real
/// service. It is stated HERE rather than read from the state's own constant, because a cadence
/// read from the constant the rule is about would hold whatever that constant said; and it is a
/// CADENCE, not a timeout — nothing below fails because a span elapsed, only because the service
/// answered the wrong thing.
const LOOKS_AGAIN_EVERY: Duration = Duration::from_secs(10);

/// How long the poll loop keeps looking before the suite calls the emulator broken. Far longer
/// than any walk this state lays out, so it bounds a lifecycle that never settles rather than the
/// condition a row waits for.
const SETTLE_DEADLINE: Duration = Duration::from_secs(300);

/// The `SecondaryStatus` members that mean a training job's ML instances are doing its work —
/// the stages a client polls for to learn that the container is running and that the artifact is
/// being written (`DescribeTrainingJob$SecondaryStatus`'s own doc, under the `InProgress` group:
/// smithy_query query=doc shape=DescribeTrainingJobResponse member=SecondaryStatus).
const TRAINING_WORK_STAGES: [&str; 4] = [
    "Downloading",
    "DownloadingTrainingImage",
    "Training",
    "Uploading",
];

/// The `AutoMLJobSecondaryStatus` members that mean an AutoML job's own work is under way
/// (smithy_query query=shape shape=AutoMLJobSecondaryStatus: the members between `Starting` and
/// the terminal ones).
const AUTO_ML_WORK_STAGES: [&str; 4] = [
    "AnalyzingData",
    "FeatureEngineering",
    "ModelTuning",
    "CandidateDefinitionsGenerated",
];

/// The status a job of either kind is accepted in (`TrainingJobStatus`, `AutoMLJobStatus`).
const IN_PROGRESS: &str = "InProgress";

/// The members of those two enums nothing leaves on its own, so a poll that reaches one is over.
const TERMINAL: [&str; 3] = ["Completed", "Failed", "Stopped"];

/// Which lifecycle a row drives.
#[derive(Clone, Copy, Debug)]
enum Kind {
    /// `CreateTrainingJob` → `DescribeTrainingJob`.
    TrainingJob,
    /// `CreateAutoMLJobV2` → `DescribeAutoMLJobV2`.
    AutoMlJob,
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The name the row's job is created under.
    name: &'static str,
    kind: Kind,
    /// The channels the row stages data for, as prefixes under [`BUCKET`]: how many stages the
    /// work has follows from this.
    channels: &'static [&'static str],
    /// How many seconds of work the job's container program states it did, or `None` for a row
    /// that declares no program of its own.
    works_for: Option<u64>,
}

/// The table of the RULE: whatever the walk is, however many stages its work has and whatever
/// its container states, the work is readable by a client that looks again on its own cadence.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a training job with no channel, so its work has no stage that downloads",
            name: "worklooknochannel",
            kind: Kind::TrainingJob,
            channels: &[],
            works_for: None,
        },
        Row {
            case: "a training job with one channel of records to bring down",
            name: "worklookonechannel",
            kind: Kind::TrainingJob,
            channels: &["train"],
            works_for: None,
        },
        Row {
            case: "a training job with a training channel beside a validation channel",
            name: "worklooktwochannels",
            kind: Kind::TrainingJob,
            channels: &["train", "validation"],
            works_for: None,
        },
        Row {
            case: "a training job whose container states a couple of seconds of work",
            name: "worklookshortwork",
            kind: Kind::TrainingJob,
            channels: &["train"],
            works_for: Some(2),
        },
        Row {
            case: "a training job whose container states more work than a client would wait for",
            name: "worklooklongwork",
            kind: Kind::TrainingJob,
            channels: &["train"],
            works_for: Some(1_800),
        },
        Row {
            case: "an AutoML job V2, whose work walks the candidate stages",
            name: "worklookautoml",
            kind: Kind::AutoMlJob,
            channels: &["train"],
            works_for: None,
        },
    ]
}

/// The stages of its work the row's kind groups under the non-terminal status.
fn work_stages(kind: Kind) -> &'static [&'static str] {
    match kind {
        Kind::TrainingJob => &TRAINING_WORK_STAGES,
        Kind::AutoMlJob => &AUTO_ML_WORK_STAGES,
    }
}

/// The key the row's channel data is staged under.
fn channel_key(row: &Row, channel_name: &str) -> String {
    format!("{}/{channel_name}/data.csv", row.name)
}

/// Where the row's run writes what it produced.
fn output_location(row: &Row) -> String {
    format!("s3://{BUCKET}/{}/out/", row.name)
}

/// The `CreateTrainingJob` body for a row: its channels, its output location and the program its
/// container runs when the row states one.
fn training_job_body(row: &Row, role_arn: &str) -> Value {
    let channels: Vec<Value> = row
        .channels
        .iter()
        .map(|name| {
            channel(
                name,
                &format!("s3://{BUCKET}/{}", channel_key(row, name)),
                "S3Prefix",
            )
        })
        .collect();
    let mut body = training_body(
        row.name,
        role_arn,
        Value::Array(channels.clone()),
        &output_location(row),
    );
    // `CreateTrainingJobRequest$InputDataConfig` is bounded at one channel or more
    // (smithy_query query=shape shape=InputDataConfig), so a job with no channel declares the
    // member not at all.
    if channels.is_empty() {
        body.as_object_mut()
            .expect("the request body is an object")
            .remove("InputDataConfig");
    }
    if let Some(seconds) = row.works_for {
        body["AlgorithmSpecification"]["ContainerEntrypoint"] = json!(["/bin/sh", "-c"]);
        body["AlgorithmSpecification"]["ContainerArguments"] = json!([format!("sleep {seconds}")]);
    }
    body
}

/// The `CreateAutoMLJobV2` body for a row: one tabular training channel over the records it
/// staged.
fn auto_ml_body(row: &Row, role_arn: &str) -> Value {
    let channel_name = row
        .channels
        .first()
        .expect("an AutoML row stages one channel");
    json!({
        "AutoMLJobName": row.name,
        "AutoMLJobInputDataConfig": [{
            "ChannelType": "training",
            "ContentType": "text/csv;header=present",
            "DataSource": { "S3DataSource": {
                "S3DataType": "S3Prefix",
                "S3Uri": format!("s3://{BUCKET}/{}", channel_key(row, channel_name)),
            } },
        }],
        "OutputDataConfig": { "S3OutputPath": output_location(row) },
        "AutoMLProblemTypeConfig": {
            "TabularJobConfig": { "TargetAttributeName": "y", "ProblemType": "Regression" },
        },
        "AutoMLJobObjective": { "MetricName": "MSE" },
        "RoleArn": role_arn,
    })
}

/// Start the row's lifecycle, the way a client does.
async fn start(emulator: &Emulator, row: &Row, role_arn: &str) {
    let (target, body) = match row.kind {
        Kind::TrainingJob => ("CreateTrainingJob", training_job_body(row, role_arn)),
        Kind::AutoMlJob => ("CreateAutoMLJobV2", auto_ml_body(row, role_arn)),
    };
    emulator.sagemaker_ok(target, &body).await;
}

/// Read the row's record back, the way a polling client does.
async fn describe(emulator: &Emulator, row: &Row) -> Value {
    match row.kind {
        Kind::TrainingJob => {
            emulator
                .sagemaker_ok(
                    "DescribeTrainingJob",
                    &json!({ "TrainingJobName": row.name }),
                )
                .await
        }
        Kind::AutoMlJob => {
            emulator
                .sagemaker_ok("DescribeAutoMLJobV2", &json!({ "AutoMLJobName": row.name }))
                .await
        }
    }
}

/// The primary status a read reports.
fn status(kind: Kind, read: &Value) -> String {
    match kind {
        Kind::TrainingJob => str_field(read, "TrainingJobStatus"),
        Kind::AutoMlJob => str_field(read, "AutoMLJobStatus"),
    }
}

/// The stage of the walk a read reports.
fn stage(kind: Kind, read: &Value) -> String {
    match kind {
        Kind::TrainingJob => str_field(read, "SecondaryStatus"),
        Kind::AutoMlJob => str_field(read, "AutoMLJobSecondaryStatus"),
    }
}

/// One timestamp a response reports, as the epoch seconds the wire carries it in.
fn seconds(read: &Value, member: &str, case: &str) -> f64 {
    read.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {member} in {read}"))
}

/// The window the job's OWN instants put the stages of its work in effect over: from the instant
/// the first stage of the work began to the instant its work ended.
///
/// A training job reports the stages themselves (`SecondaryStatusTransitions`), so the window is
/// read from the history: the entry after the stage the job was accepted in, up to the last entry
/// the history names. `DescribeAutoMLJobV2` reports no such history — the model gives it
/// `AutoMLJobSecondaryStatus` alone — so for that kind the window is the walk the job's own
/// `CreationTime` and `EndTime` bracket, which is the whole of it and the stage the job was
/// accepted in besides.
fn reported_work_window(kind: Kind, read: &Value, case: &str) -> f64 {
    match kind {
        Kind::TrainingJob => {
            let history = read
                .get("SecondaryStatusTransitions")
                .and_then(Value::as_array)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected SecondaryStatusTransitions in {read}")
                });
            let started = history
                .get(1)
                .map(|entry| seconds(entry, "StartTime", case))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a stage of the work in {read}")
                });
            let ended = history
                .last()
                .map(|entry| seconds(entry, "StartTime", case))
                .unwrap_or_default();
            ended - started
        }
        Kind::AutoMlJob => seconds(read, "EndTime", case) - seconds(read, "CreationTime", case),
    }
}

/// RULE: a client that looks again only every [`LOOKS_AGAIN_EVERY`] finds every one of these jobs
/// in a stage of its work while the job is still non-terminal, and the window the job itself
/// reports for those stages is wider than one of those looks.
#[tokio::test(flavor = "multi_thread")]
async fn a_client_polling_on_its_own_cadence_reads_the_work_in_progress() {
    let emulator = Emulator::new();
    emulator.given_bucket(BUCKET).await;
    let role_arn = emulator
        .given_role("work-look-role", Some(&read_and_write()))
        .await;

    let rows = rows();
    // Every job is accepted before anything is polled, so ONE poll loop at a client's cadence
    // walks all of them instead of each row paying a wait of its own.
    for row in &rows {
        for name in row.channels {
            emulator
                .given_object(BUCKET, &channel_key(row, name), &csv_records(24, 2))
                .await;
        }
        start(&emulator, row, &role_arn).await;
    }

    let mut seen: Vec<Vec<(String, String)>> = rows.iter().map(|_| Vec::new()).collect();
    let mut settled: Vec<Option<Value>> = rows.iter().map(|_| None).collect();
    let deadline = Instant::now() + SETTLE_DEADLINE;
    while settled.iter().any(Option::is_none) {
        for (index, row) in rows.iter().enumerate() {
            if settled[index].is_some() {
                continue;
            }
            let read = describe(&emulator, row).await;
            let reported = status(row.kind, &read);
            seen[index].push((reported.clone(), stage(row.kind, &read)));
            if TERMINAL.contains(&reported.as_str()) {
                settled[index] = Some(read);
            }
        }
        if settled.iter().all(Option::is_some) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case \"the poll loop\": every job must reach a terminal status, having seen {seen:?}"
        );
        // The CLIENT's own cadence: the rule is that the work is still readable to a poller that
        // looks this coarsely, so the loop looks exactly that coarsely.
        tokio::time::sleep(LOOKS_AGAIN_EVERY).await;
    }

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let reads = &seen[index];
        let read = settled[index]
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: the poll loop left no terminal read"));
        let stages = work_stages(row.kind);

        // End to end: a poller on a client's cadence looked WHILE the work was going on.
        let observed: Vec<&(String, String)> = reads
            .iter()
            .filter(|(reported, stage)| {
                reported == IN_PROGRESS && stages.contains(&stage.as_str())
            })
            .collect();
        assert!(
            !observed.is_empty(),
            "case {case:?}: a client looking again every {LOOKS_AGAIN_EVERY:?} must find the job \
             in one of {stages:?} while it is still {IN_PROGRESS}, got the reads {reads:?} and \
             the terminal read {read}"
        );

        // And the rule itself, out of the JOB's own instants rather than out of how fast this
        // host polled: the stages of the work are in effect over a window wider than one of a
        // client's looks, so what the poller observed was owed and not luck.
        let window = reported_work_window(row.kind, &read, case);
        assert!(
            window > LOOKS_AGAIN_EVERY.as_secs_f64(),
            "case {case:?}: the stages of the work must be in effect over a window wider than \
             the {LOOKS_AGAIN_EVERY:?} a client looks again on, got {window} seconds of them in \
             {read}"
        );

        // The job still ran itself to the status its work produced, so what was made observable
        // is a whole job and not a status held open.
        assert_eq!(
            status(row.kind, &read),
            "Completed",
            "case {case:?}: a job whose work succeeded ends Completed, got {read}"
        );
        // Every stage the poller reported is one the walk documents, and the terminal read's own
        // stage is the member that goes with the terminal status.
        for (_, stage) in reads {
            assert!(
                stages.contains(&stage.as_str())
                    || stage == "Starting"
                    || TERMINAL.contains(&stage.as_str()),
                "case {case:?}: the observed stage {stage:?} must be one the walk documents, got \
                 the reads {reads:?}"
            );
        }
        assert_eq!(
            stage(row.kind, &read),
            "Completed",
            "case {case:?}: the stage a completed job reports is the one that goes with its \
             status, got {read}"
        );
    }
}
