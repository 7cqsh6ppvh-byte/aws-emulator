// SPDX-License-Identifier: CC0-1.0

//! Cancelling a RUNNING step stops the work it was doing, end to end over the wire.
//!
//! THE RULE: "you can cancel steps that are in a `PENDING` or `RUNNING` state" (`CancelSteps`
//! doc) and `StepCancellationOption` is "the option to choose to cancel RUNNING steps"
//! (`CancelSteps$StepCancellationOption` doc) — by interrupting the step's process or by
//! terminating it. So a cancel the service accepts for a step that is still running STOPS that
//! step's work: what its command had not yet done does not happen, and the effect it was about
//! to make is not in the object store afterwards. A step nobody cancelled does its work and
//! leaves exactly that effect behind, which is what tells a cancellation that worked from one
//! that only changed the step's state.
//!
//! The rows span what the rule generalises over: the OPTION the cancel names (each value of
//! `StepCancellationOption`, and a cancel naming none, which is the default the member
//! documents), beside the control row that cancels nothing at all — the same command line in
//! every row, so what differs in the answer is only the cancellation.
//!
//! Amazon S3 is mounted beside Amazon EMR on one engine and every marker is read back through
//! `GetObject`, so what is asserted is what the store really holds.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::node_hadoop_filesystem::{
    create_bucket, drained, emr_ok, emulator, launch, object, shell, step_config, BUCKET,
    DEADLINE, INSTANCE_PROFILE, POLL_INTERVAL, RELEASE_LABEL, SERVICE_ROLE,
};

/// What the cancelled command would have written once its wait was over.
const MARKER: &str = "the-step-got-there";

/// What a row does about the step it is watching.
enum Cancellation {
    /// `CancelSteps` naming this `StepCancellationOption`.
    Naming(&'static str),
    /// `CancelSteps` naming no option, which the member documents a default for.
    NamingNothing,
    /// The control: the step is left alone.
    NotAtAll,
}

/// One row: what it does about its step, and what the step must then come to.
struct Row {
    case: &'static str,
    cancellation: Cancellation,
    /// The state the step must reach.
    ends_in: &'static str,
    /// Whether the marker its command was about to write is in the store afterwards.
    wrote_its_marker: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a cancel that terminates the step's process",
            cancellation: Cancellation::Naming("TERMINATE_PROCESS"),
            ends_in: "CANCELLED",
            wrote_its_marker: false,
        },
        Row {
            case: "a cancel that interrupts it",
            cancellation: Cancellation::Naming("SEND_INTERRUPT"),
            ends_in: "CANCELLED",
            wrote_its_marker: false,
        },
        Row {
            case: "a cancel naming no option at all",
            cancellation: Cancellation::NamingNothing,
            ends_in: "CANCELLED",
            wrote_its_marker: false,
        },
        Row {
            case: "the control, which cancels nothing",
            cancellation: Cancellation::NotAtAll,
            ends_in: "COMPLETED",
            wrote_its_marker: true,
        },
    ]
}

/// The command line every row's step submits: a wait, and then the marker.
///
/// The wait is what a client cancels a step DURING, and the write after it is the effect the
/// cancellation is meant to prevent.
fn program(marker: &str) -> String {
    format!("sleep 30; printf %s {MARKER} | aws s3 cp - s3://{BUCKET}/{marker}")
}

/// A cluster kept alive with no steps of its own, which is what a step is added to later.
fn launch_request(case: &str) -> Value {
    json!({
        "Name": case,
        "ReleaseLabel": RELEASE_LABEL,
        "JobFlowRole": INSTANCE_PROFILE,
        "ServiceRole": SERVICE_ROLE,
        "Applications": [{ "Name": "Hadoop" }],
        "Instances": {
            "InstanceCount": 1,
            "MasterInstanceType": "m5.xlarge",
            "KeepJobFlowAliveWhenNoSteps": true,
        },
    })
}

/// Poll `DescribeCluster` until `cluster_id` is waiting for work, so a step added to it starts
/// at once.
async fn waiting(case: &str, router: &MultiServiceRouter, cluster_id: &str) {
    let started = Instant::now();
    loop {
        let described =
            emr_ok(router, "DescribeCluster", json!({ "ClusterId": cluster_id })).await;
        let state = described["Cluster"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == "WAITING" {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE,
            "case {case:?}: expected the cluster to wait for work, got {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll `DescribeStep` until the step is RUNNING, and answer nothing once it is.
///
/// A step whose cluster is already waiting for work starts as soon as it is submitted, so this
/// is the state the first read reports; a step that reached a terminal state instead was never
/// observable as a running one, which is what the message says.
async fn running(case: &str, router: &MultiServiceRouter, cluster_id: &str, step_id: &str) {
    let started = Instant::now();
    loop {
        let described = emr_ok(
            router,
            "DescribeStep",
            json!({ "ClusterId": cluster_id, "StepId": step_id }),
        )
        .await;
        let state = described["Step"]["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == "RUNNING" {
            return;
        }
        assert!(
            started.elapsed() < DEADLINE && state == "PENDING",
            "case {case:?}: expected the step to be observable as RUNNING, got {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// THE RULE over the whole table: a cancel the service accepts for a running step stops that
/// step's work, whatever option it named, and the step that nothing cancelled does its work.
#[tokio::test]
async fn cancelling_a_running_step_stops_the_work_it_had_not_done() {
    let router = emulator();
    create_bucket(&router).await;

    let rows = rows();
    // One cluster per row, all launched before any is polled, so they come up together.
    let mut launched: Vec<String> = Vec::new();
    for row in &rows {
        launched.push(launch(&router, row.case, launch_request(row.case)).await);
    }
    for (row, cluster_id) in rows.iter().zip(&launched) {
        waiting(row.case, &router, cluster_id).await;
    }

    // The step is submitted to a cluster that is already waiting for work, so it is running
    // from the moment it is accepted — which is the state a cancel has to reach.
    let mut watched: Vec<(String, String)> = Vec::new();
    for (ordinal, (row, cluster_id)) in rows.iter().zip(&launched).enumerate() {
        let marker = format!("markers/step-{ordinal}");
        let added = emr_ok(
            &router,
            "AddJobFlowSteps",
            json!({
                "JobFlowId": cluster_id,
                "Steps": [step_config(row.case, shell(&program(&marker)))],
            }),
        )
        .await;
        let step_id = added["StepIds"][0]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: AddJobFlowSteps answers a StepId", row.case))
            .to_string();
        running(row.case, &router, cluster_id, &step_id).await;
        let request = match row.cancellation {
            Cancellation::Naming(option) => Some(json!({
                "ClusterId": cluster_id,
                "StepIds": [step_id.clone()],
                "StepCancellationOption": option,
            })),
            Cancellation::NamingNothing => Some(json!({
                "ClusterId": cluster_id,
                "StepIds": [step_id.clone()],
            })),
            Cancellation::NotAtAll => None,
        };
        if let Some(request) = request {
            let answered = emr_ok(&router, "CancelSteps", request).await;
            let info = answered["CancelStepsInfoList"][0].clone();
            assert_eq!(
                info["StepId"].as_str(),
                Some(step_id.as_str()),
                "case {:?}: the cancel answers for the step it was asked about, got {info}",
                row.case
            );
            assert_eq!(
                info["Status"].as_str(),
                Some("SUBMITTED"),
                "case {:?}: a running step's cancel is accepted, got {info}",
                row.case
            );
        }
        watched.push((marker, step_id));
    }

    for ((row, cluster_id), (marker, step_id)) in rows.iter().zip(&launched).zip(&watched) {
        let case = row.case;
        let steps = drained(case, &router, cluster_id).await;
        let step = steps
            .iter()
            .find(|step| step["Id"].as_str() == Some(step_id.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
        assert_eq!(
            step["Status"]["State"].as_str(),
            Some(row.ends_in),
            "case {case:?}: expected the step to end {}, got {step}",
            row.ends_in
        );
        let held = object(&router, marker).await;
        if row.wrote_its_marker {
            assert_eq!(
                held.as_deref(),
                Some(MARKER),
                "case {case:?}: the step nothing cancelled writes its marker, got {held:?}"
            );
        } else {
            assert_eq!(
                held, None,
                "case {case:?}: the cancelled step's command must not have written \
                 {marker:?}, got {held:?}"
            );
        }
    }
}
