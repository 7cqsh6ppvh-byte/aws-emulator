// SPDX-License-Identifier: CC0-1.0

//! `spark-submit` INSIDE the shell a step's command line runs, end to end over the wire.
//!
//! THE RULE: "command-runner.jar … lets you run commands on your cluster" (Amazon EMR
//! documentation) and "the Amazon EMR release … determines the version of the open-source
//! application packages installed on the cluster" (`RunJobFlow$ReleaseLabel` doc) — so a
//! cluster whose release installs Spark has Spark's own commands on its nodes, and
//! `spark-submit` is one of the commands the step's shell can run, exactly like `hadoop`,
//! `hdfs` and `aws`. A submission written anywhere in that shell's own script therefore RUNS
//! the application it names: the driver's output stands on the invoking command's standard
//! output and its diagnostics on standard error, the status the command exits with is the
//! driver's own, and what the application wrote is in the object store. The step around it
//! settles on the status its whole script exited with, so a script that swallows a failing
//! submission's status still completes.
//!
//! The rows span what the rule generalises over: WHERE the application's code comes from (a
//! file an earlier command of the same line staged on the node, and an object of the store
//! named by its address), and WHAT the run came to (an input the filesystem resolves, an input
//! it resolves no file at — whose driver log must name the path it could not resolve — and a
//! driver that exits with a status of its own after writing to both streams).
//!
//! Amazon S3 is mounted BESIDE Amazon EMR on one engine: every application is uploaded through
//! S3's own `PutObject`, every report the script publishes and every output the application
//! writes is read back through `GetObject` and `ListObjectsV2`, so what is asserted is what the
//! store really holds rather than anything this suite handed Amazon EMR.

use serde_json::{json, Value};

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emulator, launch, object, put_object, s3, shell, step_config, BUCKET,
    INSTANCE_PROFILE, RELEASE_LABEL, SERVICE_ROLE,
};

/// The input every reading row reads: the integers 1 to [`INPUT_COUNT`], one per line.
const INPUT_COUNT: u32 = 50;

/// Where this suite's own objects live, so the keys of a sibling suite's bucket are untouched.
const PREFIX: &str = "shell-submit";

/// The consumer application the rows submit: it reads the lines of its first argument, adds
/// them up, prints the tally and writes it under its second argument — the shape of job a
/// step's script stages and submits.
const CONSUMER: &str = r#"
import sys

from pyspark.sql import SparkSession

in_uri = sys.argv[1]
out_uri = sys.argv[2]
spark = SparkSession.builder.appName("emr-step-shell-submit").getOrCreate()
sc = spark.sparkContext
rows = sc.textFile(in_uri).map(lambda line: int(line.strip())).collect()
tally = "%d %d" % (len(rows), sum(rows))
print(tally)
sc.parallelize([tally], 1).saveAsTextFile(out_uri)
spark.stop()
"#;

/// The application the stream row submits: it writes one line on each of its streams and
/// exits with a status of its own.
const STREAMS: &str = r#"
import sys

sys.stdout.write("on the output stream\n")
sys.stderr.write("on the diagnostic stream\n")
sys.exit(7)
"#;

/// The status the stream row's driver exits with, which is what the shell must read.
const OWN_EXIT_STATUS: &str = "7";

/// The tally the consumer prints and writes for the input above, computed HERE so what is
/// asserted is this suite's own arithmetic rather than the emulator's.
fn tally() -> String {
    let total: u32 = (1..=INPUT_COUNT).sum();
    format!("{INPUT_COUNT} {total}")
}

/// The input object's own text.
fn input_text() -> String {
    (1..=INPUT_COUNT)
        .map(|value| format!("{value}\n"))
        .collect()
}

/// The fixed text Hadoop's input-format resolution carries for a source path it resolved no
/// file at, which the failing driver's own log must name the path with.
const MISSING_INPUT_TEXT: &str = "Input path does not exist: ";

/// What a shell reports for a command it could not find — the status and the wording this
/// suite must never see for the submitter.
const COULD_NOT_RUN_STATUS: &str = "127";
const COULD_NOT_RUN_TEXT: &str = "command not found";

/// What one row's submission must come to.
enum Ends {
    /// The driver exited with this status, its output carries this text, and the output
    /// directory holds the committer's marker beside one part file with this content.
    Wrote {
        status: &'static str,
        output: String,
    },
    /// The driver failed: this status is what it must NOT be, the log must name the path it
    /// could not resolve, and nothing stands under the output directory.
    Refused { names: String },
    /// The driver exited with a status of its own, and the two streams the script captured
    /// separately carry one line each.
    Exited {
        status: &'static str,
        on_output: &'static str,
        on_errors: &'static str,
    },
}

/// One row: the script the step submits and what its submission must come to.
struct Case {
    label: &'static str,
    /// The row's own key prefix, under which its reports and its output live.
    place: &'static str,
    script: String,
    ends: Ends,
}

/// The address of one object of this suite's bucket.
fn address(key: &str) -> String {
    format!("s3://{BUCKET}/{key}")
}

/// The script every reading row runs: the submission, its captured log, the status it exited
/// with, and the three reports published into the store.
///
/// `set -e` is deliberately NOT used and the status is swallowed with `|| rc=$?`, which is the
/// shape a step wraps a submission in when it means to branch on the outcome — and the reason
/// the step itself still completes.
fn reading_script(place: &str, application: &str, input: &str) -> String {
    format!(
        "rc=0\n\
         {application} {input} {out} > /tmp/log 2>&1 || rc=$?\n\
         printf %s \"$rc\" > /tmp/rc\n\
         grep -F '{input}' /tmp/log > /tmp/hits || true\n\
         aws s3 cp /tmp/rc {rc_report}\n\
         aws s3 cp /tmp/log {log_report}\n\
         aws s3 cp /tmp/hits {hits_report}\n",
        out = address(&format!("{place}/out")),
        rc_report = address(&format!("{place}/rc.txt")),
        log_report = address(&format!("{place}/log.txt")),
        hits_report = address(&format!("{place}/hits.txt")),
    )
}

fn cases() -> Vec<Case> {
    let consumer = address(&format!("{PREFIX}/applications/consumer.py"));
    let streams = address(&format!("{PREFIX}/applications/streams.py"));
    let held = address(&format!("{PREFIX}/data/kept.txt"));
    let absent = address(&format!("{PREFIX}/data/absent.txt"));
    vec![
        Case {
            label: "an application the line itself staged on the node, over an input the store \
                    holds",
            place: "staged",
            script: format!(
                "aws s3 cp {consumer} /tmp/consumer.py\n{}",
                reading_script(
                    &format!("{PREFIX}/staged"),
                    "spark-submit --deploy-mode client /tmp/consumer.py",
                    &held,
                )
            ),
            ends: Ends::Wrote {
                status: "0",
                output: tally(),
            },
        },
        Case {
            label: "the same application submitted by its address in the store",
            place: "addressed",
            script: reading_script(
                &format!("{PREFIX}/addressed"),
                &format!("spark-submit {consumer}"),
                &held,
            ),
            ends: Ends::Wrote {
                status: "0",
                output: tally(),
            },
        },
        Case {
            label: "an input the filesystem resolves no file at",
            place: "doomed",
            script: reading_script(
                &format!("{PREFIX}/doomed"),
                &format!("spark-submit --deploy-mode client {consumer}"),
                &absent,
            ),
            ends: Ends::Refused {
                names: absent.clone(),
            },
        },
        Case {
            label: "a driver that writes to both streams and exits with a status of its own",
            place: "streams",
            script: format!(
                "aws s3 cp {streams} /tmp/streams.py\n\
                 rc=0\n\
                 spark-submit /tmp/streams.py > /tmp/out 2> /tmp/err || rc=$?\n\
                 printf %s \"$rc\" > /tmp/rc\n\
                 aws s3 cp /tmp/rc {rc_report}\n\
                 aws s3 cp /tmp/out {out_report}\n\
                 aws s3 cp /tmp/err {err_report}\n",
                rc_report = address(&format!("{PREFIX}/streams/rc.txt")),
                out_report = address(&format!("{PREFIX}/streams/out.txt")),
                err_report = address(&format!("{PREFIX}/streams/err.txt")),
            ),
            ends: Ends::Exited {
                status: OWN_EXIT_STATUS,
                on_output: "on the output stream",
                on_errors: "on the diagnostic stream",
            },
        },
    ]
}

/// The launch one row makes: a cluster whose release installs Spark, kept alive so the step's
/// own end is what is read.
fn launch_request(case: &Case) -> Value {
    json!({
        "Name": case.label,
        "ReleaseLabel": RELEASE_LABEL,
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Applications": [{ "Name": "Hadoop" }, { "Name": "Spark" }],
        "Steps": [step_config(case.label, shell(&case.script))],
        "Instances": {
            "InstanceCount": 1,
            "MasterInstanceType": "m5.xlarge",
            "KeepJobFlowAliveWhenNoSteps": true,
        },
    })
}

/// The keys of every object under `prefix`, from `ListObjectsV2`.
async fn keys_under(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    prefix: &str,
) -> Vec<String> {
    let (status, listing) = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        &[],
    )
    .await;
    let listing = String::from_utf8_lossy(&listing).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: listing s3://{BUCKET}/{prefix} must succeed, got {status} with {listing}"
    );
    listing
        .split("<Key>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</Key>").map(|(key, _)| key.to_string()))
        .collect()
}

/// The report `name` the row's script published, which must be there.
async fn report(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    place: &str,
    name: &str,
) -> String {
    let key = format!("{PREFIX}/{place}/{name}");
    object(router, &key)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the script must publish {key}"))
}

/// THE RULE over the whole table: a submission written inside the step's shell runs its
/// application in the cluster's Spark, and the shell reads the driver's own status, streams and
/// effects.
#[tokio::test]
async fn a_submission_in_the_step_shell_runs_its_application() {
    let router = emulator();
    create_bucket(&router).await;
    put_object(
        &router,
        &format!("{PREFIX}/applications/consumer.py"),
        CONSUMER.as_bytes(),
    )
    .await;
    put_object(
        &router,
        &format!("{PREFIX}/applications/streams.py"),
        STREAMS.as_bytes(),
    )
    .await;
    put_object(
        &router,
        &format!("{PREFIX}/data/kept.txt"),
        input_text().as_bytes(),
    )
    .await;

    let cases = cases();
    // One cluster per row, all launched before any is waited on, so the rows run together.
    let mut launched: Vec<String> = Vec::new();
    for case in &cases {
        launched.push(launch(&router, case.label, launch_request(case)).await);
    }

    for (case, cluster_id) in cases.iter().zip(&launched) {
        let label = case.label;
        let steps = drained(label, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {label:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {label:?}: a script that swallows the submission's status exits zero, so the \
             step completes, got {step}"
        );

        let status = report(&router, label, case.place, "rc.txt").await;
        assert_ne!(
            status.trim(),
            COULD_NOT_RUN_STATUS,
            "case {label:?}: `spark-submit` is a command of the step shell, so the shell never \
             reports it could not run it, got {status:?}"
        );
        match &case.ends {
            Ends::Wrote {
                status: expected,
                output,
            } => {
                assert_eq!(
                    status.trim(),
                    *expected,
                    "case {label:?}: expected the driver's own status {expected:?}, got \
                     {status:?}"
                );
                let log = report(&router, label, case.place, "log.txt").await;
                assert!(
                    log.contains(output.as_str()),
                    "case {label:?}: expected the driver's own output {output:?} in the captured \
                     log, got {log:?}"
                );
                assert!(
                    !log.contains(COULD_NOT_RUN_TEXT),
                    "case {label:?}: the captured log carries the driver's own output, not a \
                     shell diagnostic, got {log:?}"
                );
                // What the application WROTE: the committer's marker beside one part file, both
                // objects of the store rather than anything this suite put there.
                let out = format!("{PREFIX}/{}/out", case.place);
                let listed = keys_under(&router, label, &out).await;
                assert!(
                    listed.contains(&format!("{out}/_SUCCESS")),
                    "case {label:?}: a committed write leaves the success marker, got {listed:?}"
                );
                let parts: Vec<&String> = listed
                    .iter()
                    .filter(|key| {
                        key.rsplit('/')
                            .next()
                            .is_some_and(|name| name.starts_with("part-"))
                    })
                    .collect();
                assert_eq!(
                    parts.len(),
                    1,
                    "case {label:?}: expected one part file under {out}, got {listed:?}"
                );
                let held = object(&router, parts[0]).await;
                assert_eq!(
                    held.as_deref().map(str::trim),
                    Some(output.as_str()),
                    "case {label:?}: expected the part file to hold {output:?}, got {held:?}"
                );
            }
            Ends::Refused { names } => {
                assert_ne!(
                    status.trim(),
                    "0",
                    "case {label:?}: a submission whose input could not be resolved exits \
                     non-zero, got {status:?}"
                );
                let log = report(&router, label, case.place, "log.txt").await;
                let expected = format!("{MISSING_INPUT_TEXT}{names}");
                assert!(
                    log.contains(&expected),
                    "case {label:?}: expected the driver's own log to carry {expected:?}, got \
                     {log:?}"
                );
                let hits = report(&router, label, case.place, "hits.txt").await;
                assert!(
                    hits.contains(names.as_str()),
                    "case {label:?}: a grep of the log for the input URI must name it, got \
                     {hits:?}"
                );
                let out = format!("{PREFIX}/{}/out", case.place);
                let listed = keys_under(&router, label, &out).await;
                assert!(
                    listed.is_empty(),
                    "case {label:?}: a submission that failed its read writes nothing under \
                     {out}, got {listed:?}"
                );
            }
            Ends::Exited {
                status: expected,
                on_output,
                on_errors,
            } => {
                assert_eq!(
                    status.trim(),
                    *expected,
                    "case {label:?}: the status the shell reads is the driver's own, got \
                     {status:?}"
                );
                let written = report(&router, label, case.place, "out.txt").await;
                assert_eq!(
                    written.trim(),
                    *on_output,
                    "case {label:?}: expected the driver's output stream to carry \
                     {on_output:?}, got {written:?}"
                );
                let diagnostics = report(&router, label, case.place, "err.txt").await;
                assert_eq!(
                    diagnostics.trim(),
                    *on_errors,
                    "case {label:?}: expected the driver's diagnostic stream to carry \
                     {on_errors:?}, got {diagnostics:?}"
                );
            }
        }
    }
}
