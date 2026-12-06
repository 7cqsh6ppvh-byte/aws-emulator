// SPDX-License-Identifier: CC0-1.0

//! The application BINARIES a cluster's nodes carry, end to end over the wire: what the node
//! answers about an installed application agrees with what the control plane reports for it.
//!
//! THE RULE: `Cluster$Applications` is "the applications installed on this cluster"
//! (`Cluster$Applications` doc) and "the Amazon EMR release … determines the version of the
//! open-source application packages installed on the cluster" (`RunJobFlow$ReleaseLabel`
//! doc) — so the NODES of such a cluster really carry each of those applications' commands,
//! and the version one of them reports for itself is the version the control plane reports
//! for that application: the leading dotted-numeric part of the node's own value is exactly
//! the `Application$Version` `DescribeCluster` states.
//!
//! The rows span what the rule generalises over: the RELEASE a cluster runs — three lines of
//! the catalog, each shipping its own version of both applications — and the APPLICATION
//! asked (Hadoop, through the distribution's own version command, and Spark, through the
//! submitter's version query, which prints its banner on the diagnostic stream). Neither
//! version is spelled in this suite: each is read out of `DescribeCluster`, so no row can pass
//! by this suite agreeing with itself, and the two applications of one cluster must report
//! DIFFERENT versions, so a node answering one value for everything fails.
//!
//! Each row's step also probes a binary no release installs, which must report the ABSENT
//! sentinel: a node that answered a version for that one would be fabricating output, and no
//! agreement above would mean anything.

use serde_json::{json, Value};

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emr_ok, emulator, launch, object, shell, step_config, BUCKET,
    INSTANCE_PROFILE, SERVICE_ROLE,
};

/// What the step writes for a binary the node has none of, which is what the control probe
/// must read back.
const ABSENT: &str = "ABSENT";

/// The applications every cluster of this suite is launched with, which is what
/// `Cluster.Applications` then reports.
const HADOOP: &str = "Hadoop";
const SPARK: &str = "Spark";

/// The releases the rows run, each from a different line of the catalog so that no two rows
/// ship the same versions.
const RELEASES: [&str; 3] = ["emr-5.36.0", "emr-6.15.0", "emr-7.5.0"];

/// The leading dotted-numeric part of a version a node printed.
///
/// An Amazon EMR node's own value carries the vendor's build suffix after that part, and what
/// the control plane states is the part before it, so this is what the two are compared on.
fn dotted_prefix(value: &str) -> &str {
    let end = value
        .find(|character: char| !character.is_ascii_digit() && character != '.')
        .unwrap_or(value.len());
    value[..end].trim_end_matches('.')
}

/// The script a row's step submits: each application asked which version it is, the control
/// probe of a binary no release installs, and every report carried into Amazon S3.
///
/// `set -e` is deliberately NOT used: the control probe is a command the node is expected to
/// fail, and the script goes on to publish the sentinel for it.
fn script(prefix: &str) -> String {
    format!(
        "hadoop version | head -n 1 | cut -d' ' -f2 > /tmp/hadoop\n\
         spark-submit --version 2>&1 | grep -oE '[0-9]+\\.[0-9]+\\.[0-9]+' | head -n 1 \
         > /tmp/spark\n\
         emulator-no-such-application --version > /tmp/control 2>/dev/null \
         || printf %s {ABSENT} > /tmp/control\n\
         aws s3 cp /tmp/hadoop s3://{BUCKET}/{prefix}/hadoop.txt\n\
         aws s3 cp /tmp/spark s3://{BUCKET}/{prefix}/spark.txt\n\
         aws s3 cp /tmp/control s3://{BUCKET}/{prefix}/control.txt\n"
    )
}

/// The launch one row makes: a cluster on `release` with both applications and the probing
/// step, kept alive so the step's own end is what is read.
fn launch_request(case: &str, release: &str, prefix: &str) -> Value {
    json!({
        "Name": case,
        "ReleaseLabel": release,
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Applications": [{ "Name": HADOOP }, { "Name": SPARK }],
        "Steps": [step_config(case, shell(&script(prefix)))],
        "Instances": {
            "InstanceCount": 1,
            "MasterInstanceType": "m5.xlarge",
            "KeepJobFlowAliveWhenNoSteps": true,
        },
    })
}

/// The version `DescribeCluster` reports for the application `name` of `cluster_id`.
async fn reported_version(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    cluster_id: &str,
    name: &str,
) -> String {
    let described = emr_ok(router, "DescribeCluster", json!({ "ClusterId": cluster_id })).await;
    let applications = described["Cluster"]["Applications"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let found = applications
        .iter()
        .find(|application| application["Name"].as_str() == Some(name))
        .unwrap_or_else(|| {
            panic!("case {case:?}: DescribeCluster must report the {name} application")
        })
        .clone();
    found["Version"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a Version for {name}, got {found}")
        })
        .to_string()
}

/// THE RULE over the whole table: every application the control plane reports as installed
/// answers its own version ON THE NODE, and that version is the one the control plane states.
#[tokio::test]
async fn the_node_carries_the_applications_the_control_plane_reports() {
    let router = emulator();
    create_bucket(&router).await;

    // One cluster per row, all launched before any is polled, so the rows come up together.
    let mut launched: Vec<(String, String, String)> = Vec::new();
    for (ordinal, release) in RELEASES.iter().enumerate() {
        let case = format!("a cluster on {release}");
        let prefix = format!("probe-{ordinal}");
        let request = launch_request(&case, release, &prefix);
        let cluster_id = launch(&router, &case, request).await;
        launched.push((case, prefix, cluster_id));
    }

    for (case, prefix, cluster_id) in &launched {
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some("COMPLETED"),
            "case {case:?}: the probing step's command line exits zero, got {step}"
        );

        // The control probe FIRST: a node that answers a version for a binary it has none of
        // makes every agreement below meaningless.
        let control = object(&router, &format!("{prefix}/control.txt")).await;
        assert_eq!(
            control.as_deref().map(str::trim),
            Some(ABSENT),
            "case {case:?}: probing a binary no release installs must report {ABSENT:?}, got \
             {control:?}"
        );

        let mut reported: Vec<(&str, String, String)> = Vec::new();
        for (application, report) in [(HADOOP, "hadoop.txt"), (SPARK, "spark.txt")] {
            let held = object(&router, &format!("{prefix}/{report}")).await;
            let on_the_node = held
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            assert_ne!(
                on_the_node, ABSENT,
                "case {case:?}: a cluster the control plane reports {application} installed on \
                 must have its binary on the node, got {held:?}"
            );
            let control_plane = reported_version(&router, case, cluster_id, application).await;
            assert_eq!(
                dotted_prefix(&on_the_node),
                control_plane,
                "case {case:?}: expected the node's {application} version {on_the_node:?} to \
                 start with the {control_plane:?} DescribeCluster reports"
            );
            reported.push((application, on_the_node, control_plane));
        }
        // The two applications are different software, so one cluster never reports one
        // version for both.
        let [(_, hadoop_node, hadoop_reported), (_, spark_node, spark_reported)] =
            reported.as_slice()
        else {
            panic!("case {case:?}: both applications are reported");
        };
        assert_ne!(
            hadoop_reported, spark_reported,
            "case {case:?}: the two applications ship different versions, got {hadoop_node:?} \
             and {spark_node:?}"
        );
    }
}
