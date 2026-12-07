// SPDX-License-Identifier: CC0-1.0

//! What a step's command line can still DO after it has run a submission, end to end over the
//! wire.
//!
//! THE RULE: the budget a step's command line gets for the calls it makes
//! ([`service_com_amazonaws_emr_elasticmapreduce::state::TRANSFER_BUDGET`]) bounds what those
//! CALLS spend, not the span since the command started — the work the line does between them is
//! bounded where that work happens — so a line whose first stages RUN a Spark application still
//! has its budget to carry the results anywhere. "command-runner.jar … lets you run commands on
//! your cluster" (Amazon EMR documentation): every command of the line does its own work,
//! whichever stage of the line it stands in.
//!
//! The row is the shape a real step wraps a pair of submissions in: one application staged out
//! of Amazon S3 and submitted TWICE — once over an input the store holds and once over one it
//! does not — with the status of each swallowed, the failing driver's log grepped for the input
//! it could not resolve, and all of it carried back into the store by transfers that stand AFTER
//! both runs. What is asserted is what the store holds afterwards, so a line whose later
//! transfers were refused for a budget the runs had spent fails here.

use serde_json::json;

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emulator, launch, object, put_object, shell, step_config, BUCKET,
    INSTANCE_PROFILE, RELEASE_LABEL, REGION, SERVICE_ROLE,
};

/// Where this suite's own objects live, so the keys of a sibling suite's bucket are untouched.
const PREFIX: &str = "two-submissions";

/// How many lines the input holds, and so the tally the consumer computes from it.
const INPUT_COUNT: u32 = 20;

/// The consumer both submissions run: it adds up the lines of its first argument and writes the
/// tally under its second.
const CONSUMER: &str = r#"
import sys

from pyspark.sql import SparkSession

in_uri = sys.argv[1]
out_uri = sys.argv[2]
spark = SparkSession.builder.appName("emr-two-submissions").getOrCreate()
sc = spark.sparkContext
rows = sc.textFile(in_uri).map(lambda line: int(line.strip())).collect()
tally = "%d %d" % (len(rows), sum(rows))
print(tally)
sc.parallelize([tally], 1).saveAsTextFile(out_uri)
spark.stop()
"#;

/// The tally the consumer writes for the input below, computed HERE so what is asserted is this
/// suite's own arithmetic.
fn tally() -> String {
    let total: u32 = (1..=INPUT_COUNT).sum();
    format!("{INPUT_COUNT} {total}")
}

/// The report `name` the line published, which must be in the store.
async fn report(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let key = format!("{PREFIX}/report/{name}");
    object(router, &key)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the line must publish {key}"))
}

/// THE RULE: both submissions of one command line run, and the transfers that stand after them
/// still carry every report into the store.
#[tokio::test]
async fn both_submissions_of_one_command_line_run_and_its_later_transfers_still_happen() {
    let case = "two submissions and the reports after them";
    let router = emulator();
    create_bucket(&router).await;
    put_object(
        &router,
        &format!("{PREFIX}/job/consume.py"),
        CONSUMER.as_bytes(),
    )
    .await;
    let input: String = (1..=INPUT_COUNT).map(|value| format!("{value}\n")).collect();
    put_object(&router, &format!("{PREFIX}/data/kept.txt"), input.as_bytes()).await;

    let kept = format!("s3://{BUCKET}/{PREFIX}/data/kept.txt");
    let absent = format!("s3://{BUCKET}/{PREFIX}/data/absent.txt");
    let script = format!(
        "set -u; aws s3 cp s3://{BUCKET}/{PREFIX}/job/consume.py /tmp/consume.py \
         --region {REGION}; \
         rc_kept=0; rc_absent=0; \
         spark-submit --deploy-mode client /tmp/consume.py {kept} \
         s3://{BUCKET}/{PREFIX}/out/kept > /tmp/kept_log 2>&1 || rc_kept=$?; \
         spark-submit --deploy-mode client /tmp/consume.py {absent} \
         s3://{BUCKET}/{PREFIX}/out/absent > /tmp/absent_log 2>&1 || rc_absent=$?; \
         grep -F '{absent}' /tmp/absent_log | head -3 > /tmp/hits || true; \
         printf %s \"$rc_kept\" > /tmp/rc_kept; printf %s \"$rc_absent\" > /tmp/rc_absent; \
         aws s3 cp /tmp/rc_kept s3://{BUCKET}/{PREFIX}/report/rc_kept.txt --region {REGION}; \
         aws s3 cp /tmp/rc_absent s3://{BUCKET}/{PREFIX}/report/rc_absent.txt \
         --region {REGION}; \
         aws s3 cp /tmp/hits s3://{BUCKET}/{PREFIX}/report/hits.txt --region {REGION}; \
         aws s3 cp /tmp/kept_log s3://{BUCKET}/{PREFIX}/report/kept_log.txt --region {REGION}"
    );
    let request = json!({
        "Name": case,
        "ReleaseLabel": RELEASE_LABEL,
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Applications": [{ "Name": "Hadoop" }, { "Name": "Spark" }],
        "Steps": [step_config(case, shell(&script))],
        "Instances": {
            "InstanceCount": 1,
            "MasterInstanceType": "m5.xlarge",
            "KeepJobFlowAliveWhenNoSteps": true,
        },
    });

    let cluster_id = launch(&router, case, request).await;
    let steps = drained(case, &router, &cluster_id).await;
    let step = steps
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
    assert_eq!(
        step["Status"]["State"].as_str(),
        Some("COMPLETED"),
        "case {case:?}: the line's last command is a transfer that happens, so the step \
         completes, got {step}"
    );

    // Every report the line published AFTER both runs: a transfer the budget refused would
    // leave the store holding none of them.
    assert_eq!(
        report(&router, case, "rc_kept.txt").await.trim(),
        "0",
        "case {case:?}: the submission over the input the store holds exits zero"
    );
    let absent_status = report(&router, case, "rc_absent.txt").await;
    assert_ne!(
        absent_status.trim(),
        "0",
        "case {case:?}: the submission over the input the store holds nothing at exits non-zero"
    );
    let hits = report(&router, case, "hits.txt").await;
    assert!(
        hits.contains(absent.as_str()),
        "case {case:?}: the failing driver's log names the input it could not resolve, got \
         {hits:?}"
    );
    let log = report(&router, case, "kept_log.txt").await;
    assert!(
        log.contains(&tally()),
        "case {case:?}: expected the first driver's own output {:?} in its captured log, got \
         {log:?}",
        tally()
    );
}
