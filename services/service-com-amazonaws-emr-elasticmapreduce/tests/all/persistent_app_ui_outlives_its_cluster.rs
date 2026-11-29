// SPDX-License-Identifier: CC0-1.0

//! A persistent application user interface is published OFF its cluster, end to end over the
//! wire.
//!
//! THE RULE: `CreatePersistentAppUI` mints an interface for the resource its
//! `TargetResourceArn` names and reports it in a status the service has not finished
//! attaching yet, so the client that created it reads that starting status back and
//! `GetPersistentAppUIPresignedURL` answers `PresignedURLReady=false` with no URL; the attach
//! is owed by the CLOCK, within a window a client can poll for, after which the same UI
//! reports the attached status and that call answers `PresignedURLReady=true` with a
//! non-empty URL. The interface is PERSISTENT — it is published off the cluster whose
//! application history it serves, not by that cluster — so once its cluster has been
//! terminated and settled in a terminal state the UI keeps answering 200 with the same
//! record, rather than being refused with the unknown-id error.
//!
//! The rows span what the rule generalises over: every `ProfilerType` the create accepts and
//! the create that names none, so every `PersistentAppUIType` a UI is addressed by is driven
//! through the whole walk (starting -> attached -> its cluster gone). Every interface here
//! belongs to a cluster that has RUN a Spark application — a `command-runner.jar`
//! `spark-submit` step that reaches `COMPLETED` — which is the state of affairs the Spark
//! history server a persistent UI publishes exists for.
//!
//! Nothing reaches into the service's state struct: every fact is read back through
//! `DescribePersistentAppUI`, `GetPersistentAppUIPresignedURL`, `DescribeCluster` and
//! `DescribeStep`, so these cases are evidence that the responses are computed from
//! persisted state.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::job_flow_lifecycle::{at, assert_minted_id, kept_alive_request, step_config, Emr};

/// The status a freshly created UI carries, and the one the clock owes it
/// (`crate::state::persistent_app_ui_status`).
const STARTING: &str = "STARTING";
const ATTACHED: &str = "ATTACHED";

/// Every value `CreatePersistentAppUI$ProfilerType` accepts, each with the
/// `PersistentAppUIType` the UI it creates is addressed by, plus the create that names no
/// profiler at all. SOURCE: `smithy_query(query="shape",
/// shape="ProfilerType,PersistentAppUIType")` — `ProfilerType` is `SHS | TEZUI | YTS` and
/// `PersistentAppUIType` is `SHS | TEZ | YTS`.
const PROFILER_ROWS: [(Option<&str>, &str); 4] = [
    (None, "SHS"),
    (Some("SHS"), "SHS"),
    (Some("TEZUI"), "TEZ"),
    (Some("YTS"), "YTS"),
];

/// The release this suite's cluster runs, which is what installs the Spark its step submits
/// to, and the Spark application the step submits — the example application Amazon EMR
/// installs on a Spark node, submitted the way the Amazon EMR documentation submits it.
const RELEASE_LABEL: &str = "emr-6.15.0";
const SPARK_EXAMPLES_JAR: &str = "/usr/lib/spark/examples/jars/spark-examples.jar";
const SPARK_PI_CLASS: &str = "org.apache.spark.examples.SparkPi";

/// How often a wait looks again at what it is waiting for.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How long a wait for a transition the clock owes may take before a case gives up: far
/// above every span this service owes, so a slow or loaded host delays a wait rather than
/// failing it. Every wait below waits for the CONDITION, never for a time.
const DEADLINE: Duration = Duration::from_secs(120);

/// The states a step never leaves (`com.amazonaws.emr#StepState`).
const TERMINAL_STEP_STATES: [&str; 4] = ["COMPLETED", "CANCELLED", "FAILED", "INTERRUPTED"];

/// A kept-alive cluster that installs Spark, so a `spark-submit` step submitted to it
/// reaches a Spark to submit it and the cluster stays up afterwards.
fn spark_cluster_request(name: &str) -> Value {
    let mut request = kept_alive_request(name);
    request["ReleaseLabel"] = json!(RELEASE_LABEL);
    request["Applications"] = json!([{ "Name": "Spark" }]);
    request
}

/// Launch that cluster, answering its id and the ARN `RunJobFlow` minted for it — which is
/// what a `TargetResourceArn` naming an EMR on EC2 cluster carries.
async fn launch_spark_cluster(emr: &Emr, name: &str) -> (String, String) {
    let out = emr.ok("RunJobFlow", spark_cluster_request(name)).await;
    let cluster_id = out["JobFlowId"]
        .as_str()
        .unwrap_or_else(|| panic!("RunJobFlow must answer a JobFlowId, got {out}"))
        .to_string();
    let cluster_arn = out["ClusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("RunJobFlow must answer a ClusterArn, got {out}"))
        .to_string();
    (cluster_id, cluster_arn)
}

/// Wait until the cluster reports one of `states`, answering the state it reached.
async fn await_cluster_state(emr: &Emr, case: &str, cluster_id: &str, states: &[&str]) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let cluster = emr.describe_cluster(cluster_id).await;
        let state = at(&cluster, &["Status", "State"])
            .as_str()
            .unwrap_or_default()
            .to_string();
        if states.contains(&state.as_str()) {
            return state;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster never reached any of {states:?}, last {state:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Submit the Spark application and wait for the step to settle, answering its state: the
/// cluster has RUN a Spark application once this has returned `COMPLETED`.
async fn run_spark_application(emr: &Emr, cluster_id: &str) -> String {
    let submitted = emr
        .ok(
            "AddJobFlowSteps",
            json!({
                "JobFlowId": cluster_id,
                "Steps": [step_config(
                    "SparkPi",
                    "command-runner.jar",
                    json!([
                        "spark-submit",
                        "--class", SPARK_PI_CLASS,
                        SPARK_EXAMPLES_JAR,
                        "5",
                    ]),
                    json!({ "ActionOnFailure": "CONTINUE" }),
                )],
            }),
        )
        .await;
    let step_id = submitted["StepIds"][0]
        .as_str()
        .unwrap_or_else(|| panic!("AddJobFlowSteps must answer a StepId, got {submitted}"))
        .to_string();

    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = emr
            .ok(
                "DescribeStep",
                json!({ "ClusterId": cluster_id, "StepId": step_id }),
            )
            .await;
        let state = at(&described, &["Step", "Status", "State"])
            .as_str()
            .unwrap_or_default()
            .to_string();
        if TERMINAL_STEP_STATES.contains(&state.as_str()) {
            return state;
        }
        assert!(
            Instant::now() < deadline,
            "the Spark application step never settled, last {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `DescribePersistentAppUI`, answering the `PersistentAppUI` it reports.
async fn describe_ui(emr: &Emr, case: &str, ui_id: &str) -> Value {
    let (status, payload) = emr
        .call(
            "DescribePersistentAppUI",
            json!({ "PersistentAppUIId": ui_id }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribePersistentAppUI must answer 200, got {status} with {payload}"
    );
    payload["PersistentAppUI"].clone()
}

/// `GetPersistentAppUIPresignedURL` for the interface `ui_type` of this UI.
async fn presigned(emr: &Emr, case: &str, ui_id: &str, ui_type: &str) -> Value {
    let (status, payload) = emr
        .call(
            "GetPersistentAppUIPresignedURL",
            json!({ "PersistentAppUIId": ui_id, "PersistentAppUIType": ui_type }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetPersistentAppUIPresignedURL must answer 200, got {status} with \
         {payload}"
    );
    payload
}

/// Wait until the UI reports the attached status, answering the record it reported.
async fn await_attached(emr: &Emr, case: &str, ui_id: &str) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let ui = describe_ui(emr, case, ui_id).await;
        if at(&ui, &["PersistentAppUIStatus"]).as_str() == Some(ATTACHED) {
            return ui;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the UI never reached {ATTACHED}, last {ui}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row's interface: what the create minted, and the type it is addressed by.
struct Interface {
    case: String,
    ui_id: String,
    ui_type: &'static str,
    created: Value,
}

#[tokio::test]
async fn a_persistent_ui_becomes_ready_and_outlives_the_cluster_it_serves() {
    let emr = Emr::new();
    let (cluster_id, cluster_arn) = launch_spark_cluster(&emr, "persistent-ui").await;

    // The prerequisite every readiness rule here is written against: the cluster is up and it
    // has RUN a Spark application, so there is an application history for its Spark history
    // server to publish.
    let ready_state =
        await_cluster_state(&emr, "launch", &cluster_id, &["WAITING", "RUNNING"]).await;
    assert!(
        ["WAITING", "RUNNING"].contains(&ready_state.as_str()),
        "case \"launch\": the cluster must come up, got {ready_state:?}"
    );
    let step_state = run_spark_application(&emr, &cluster_id).await;
    assert_eq!(
        step_state, "COMPLETED",
        "case \"spark application\": the submitted Spark application must complete, got \
         {step_state:?}"
    );

    // Every row's interface is created BEFORE any of them is waited on, so the attach each
    // one is owed runs on its own clock rather than one row's wait pacing the next's.
    let mut interfaces: Vec<Interface> = Vec::new();
    for (profiler, ui_type) in PROFILER_ROWS {
        let case = format!("profiler {profiler:?}");
        let mut request = json!({ "TargetResourceArn": cluster_arn });
        if let Some(profiler) = profiler {
            request["ProfilerType"] = json!(profiler);
        }
        let created = emr.ok("CreatePersistentAppUI", request).await;
        let ui_id = created["PersistentAppUIId"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the create must answer a PersistentAppUIId, got {created}")
            })
            .to_string();
        assert_minted_id(&case, "p-", &ui_id);

        // The client that created the interface reads it back: the service has not attached
        // it yet, so that read reports the starting status and the URL for it is not ready.
        let ui = describe_ui(&emr, &case, &ui_id).await;
        assert_eq!(
            at(&ui, &["PersistentAppUIStatus"]).as_str(),
            Some(STARTING),
            "case {case:?}: the creating client's own read-back must report {STARTING}, got {ui}"
        );
        assert_eq!(
            at(&ui, &["PersistentAppUIId"]).as_str(),
            Some(ui_id.as_str()),
            "case {case:?}: the read-back must report the minted id, got {ui}"
        );
        assert_eq!(
            at(&ui, &["PersistentAppUITypeList"]),
            &json!([ui_type]),
            "case {case:?}: the UI must publish the {ui_type} interface, got {ui}"
        );
        let not_ready = presigned(&emr, &case, &ui_id, ui_type).await;
        assert_eq!(
            not_ready["PresignedURLReady"].as_bool(),
            Some(false),
            "case {case:?}: an unattached UI serves nothing, got {not_ready}"
        );
        assert!(
            not_ready.get("PresignedURL").is_none(),
            "case {case:?}: no URL is answered before the attach, got {not_ready}"
        );

        interfaces.push(Interface {
            case,
            ui_id,
            ui_type,
            created,
        });
    }

    // The attach the clock owes, waited out by looking at the UI again rather than at a
    // clock: once it is due the UI reports the attached status and the URL is ready.
    for interface in &interfaces {
        let case = &interface.case;
        let attached = await_attached(&emr, case, &interface.ui_id).await;
        assert_eq!(
            at(&attached, &["PersistentAppUIId"]).as_str(),
            Some(interface.ui_id.as_str()),
            "case {case:?}: the attached UI must report the same id, got {attached}"
        );
        assert!(
            at(&attached, &["LastStateChangeReason"])
                .as_str()
                .is_some_and(|reason| reason.contains(&cluster_arn)),
            "case {case:?}: the attach must say what it attached to, got {attached}"
        );
        let again = describe_ui(&emr, case, &interface.ui_id).await;
        assert_eq!(
            again, attached,
            "case {case:?}: two reads of one attached UI must report the same thing"
        );

        let ready = presigned(&emr, case, &interface.ui_id, interface.ui_type).await;
        assert_eq!(
            ready["PresignedURLReady"].as_bool(),
            Some(true),
            "case {case:?}: an attached UI is ready, got {ready}"
        );
        let url = ready["PresignedURL"].as_str().unwrap_or_default();
        assert!(
            !url.is_empty() && url.starts_with("https://") && url.contains(&interface.ui_id),
            "case {case:?}: the ready URL must open this UI's own interface, got {url:?}"
        );
    }

    // The cluster goes away. The interfaces are PERSISTENT: they are published off the
    // cluster, so they are answered for exactly as before once it has settled in a terminal
    // state — three successive reads of each, the way a client confirming it would.
    emr.ok("TerminateJobFlows", json!({ "JobFlowIds": [cluster_id] }))
        .await;
    let terminal = await_cluster_state(
        &emr,
        "termination",
        &cluster_id,
        &["TERMINATED", "TERMINATED_WITH_ERRORS"],
    )
    .await;
    assert_eq!(
        terminal, "TERMINATED",
        "case \"termination\": a cluster the caller terminated settles TERMINATED, got \
         {terminal:?}"
    );

    for interface in &interfaces {
        let case = &interface.case;
        let before = describe_ui(&emr, case, &interface.ui_id).await;
        for read in 0..3 {
            let after = describe_ui(&emr, case, &interface.ui_id).await;
            assert_eq!(
                after, before,
                "case {case:?}: read {read} after the cluster was terminated must report the \
                 same UI"
            );
            assert_eq!(
                at(&after, &["PersistentAppUIStatus"]).as_str(),
                Some(ATTACHED),
                "case {case:?}: read {read} must still report {ATTACHED}, got {after}"
            );
            assert_eq!(
                at(&after, &["PersistentAppUIId"]).as_str(),
                Some(interface.ui_id.as_str()),
                "case {case:?}: read {read} must still report the same id, got {after}"
            );
        }
        // And the interface still serves: its URL is a URL of the UI, not of the cluster.
        let ready = presigned(&emr, case, &interface.ui_id, interface.ui_type).await;
        assert_eq!(
            ready["PresignedURLReady"].as_bool(),
            Some(true),
            "case {case:?}: a UI whose cluster is gone still serves, got {ready}"
        );
        assert_eq!(
            interface.created["RuntimeRoleEnabledCluster"].as_bool(),
            Some(false),
            "case {case:?}: the create reported the cluster's own runtime-role fact, got {}",
            interface.created
        );
    }
}
