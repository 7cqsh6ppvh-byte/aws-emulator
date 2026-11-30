// SPDX-License-Identifier: CC0-1.0

//! WHICH engine version takes a calculation, driven end to end over the same router the
//! emulator boots (awsJson1_1, `x-amz-target: AmazonAthena.<Operation>`), so every assertion
//! is about what an SDK client observes.
//!
//! THE RULE UNDER TEST: Athena runs a calculation on the PySpark line its notebooks and
//! sessions run cells on, so a submission into a session whose workgroup selected that line is
//! accepted and a submission into a session of a workgroup that selected any other engine
//! version — the other Spark offer the catalog publishes, an Athena SQL version, the Auto
//! option, or no selection at all — is refused in the sentence this service states about a
//! session-addressed request it will not act on. A refused submission starts NOTHING: it mints
//! no calculation, the session is still able to accept one afterwards, and the session's
//! listing holds exactly what it held before.
//!
//! The rows are the service's OWN catalog of selectable engine versions
//! (`state::SELECTABLE_ENGINE_VERSIONS`, the set `ListEngineVersions` publishes), one workgroup
//! per entry, plus a workgroup that selects nothing at all and is Spark enabled by its
//! execution role — so the table spans the whole published set rather than the one version the
//! defect was found on.
//!
//! Nothing here waits for a fixed span: the transition a start owes is waited on by POLLING
//! for the state itself, under a deadline far above the span it is due after.

use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    runs_calculations, ERROR_CODE_UNAUTHORIZED, PYSPARK_ENGINE_VERSION, SELECTABLE_ENGINE_VERSIONS,
    SESSION_NOT_FOUND, SESSION_STATE_IDLE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call, router};

/// The execution role a Spark workgroup accesses user resources through, inside the modelled
/// `RoleArn` pattern.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/AthenaSparkExecution";

/// Where the workgroups below write their results, which is the working directory a session
/// started in one runs under: a bucket the shared harness already holds.
const OUTPUT_LOCATION: &str = "s3://athena-results/engine-version-gate/";

/// How long a poll for a transition the clock owes keeps looking, and how long it waits
/// between looks. The deadline is far above the span a session's resources are due after, so
/// the CONDITION is what is waited on rather than a span of the host's own speed.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLL_LOOKS: u32 = 1_200;

/// Create the workgroup `name` selecting `engine_version`, or selecting nothing when none is
/// given — a workgroup that is Spark enabled by its execution role alone, which is what makes
/// a session startable in it either way.
async fn given_work_group(
    router: &MultiServiceRouter,
    name: &str,
    engine_version: Option<&str>,
) {
    let mut configuration = json!({
        "ExecutionRole": EXECUTION_ROLE,
        "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION }
    });
    if let (Some(configuration), Some(engine_version)) =
        (configuration.as_object_mut(), engine_version)
    {
        configuration.insert(
            "EngineVersion".to_string(),
            json!({ "SelectedEngineVersion": engine_version }),
        );
    }
    let (status, created) = call(
        router,
        "CreateWorkGroup",
        &json!({ "Name": name, "Configuration": configuration }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup {name} must be created, got {status} with {created:?}"
    );
}

/// Start one session in `work_group`, poll it to the state it accepts a calculation in, and
/// hand back its `SessionId`.
async fn given_idle_session(router: &MultiServiceRouter, work_group: &str) -> String {
    let (status, started) = call(
        router,
        "StartSession",
        &json!({
            "WorkGroup": work_group,
            "EngineConfiguration": {
                "CoordinatorDpuSize": 1,
                "MaxConcurrentDpus": 2,
                "DefaultExecutorDpuSize": 1
            }
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "StartSession in {work_group} must be accepted, got {status} with {started:?}"
    );
    let session_id = started["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartSession must answer with a SessionId, got {started:?}"))
        .to_string();
    for _ in 0..POLL_LOOKS {
        if session_state(router, &session_id).await == SESSION_STATE_IDLE {
            return session_id;
        }
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("the session {session_id} never reached {SESSION_STATE_IDLE}");
}

/// The `SessionState` the service reports for `session_id`.
async fn session_state(router: &MultiServiceRouter, session_id: &str) -> String {
    let (status, read) = call(
        router,
        "GetSessionStatus",
        &json!({ "SessionId": session_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetSessionStatus({session_id}) must answer 200, got {status} with {read:?}"
    );
    read["Status"]["State"]
        .as_str()
        .unwrap_or_else(|| panic!("a status read must carry a State, got {read:?}"))
        .to_string()
}

/// The `CalculationExecutionId`s the session `session_id` holds.
async fn listed_calculations(router: &MultiServiceRouter, session_id: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListCalculationExecutions",
        &json!({ "SessionId": session_id, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListCalculationExecutions({session_id}) must answer 200, got {status} with {listed:?}"
    );
    listed["Calculations"]
        .as_array()
        .unwrap_or(&Vec::<Value>::new())
        .iter()
        .filter_map(|entry| entry["CalculationExecutionId"].as_str().map(str::to_string))
        .collect()
}

/// One submission of the code block `code` into `session_id`.
async fn submit(router: &MultiServiceRouter, session_id: &str, code: &str) -> (u16, Value) {
    call(
        router,
        "StartCalculationExecution",
        &json!({ "SessionId": session_id, "CodeBlock": code }),
    )
    .await
}

/// RULE: only a session whose workgroup selected the PySpark line takes a calculation, and a
/// submission into any other is refused without minting one or moving the session off the
/// state it accepts work in.
#[tokio::test]
async fn only_the_pyspark_engine_version_takes_a_calculation() {
    let router = router();

    // One row per entry of the service's own catalog of selectable versions, plus the
    // workgroup that selects nothing: the rows differ along the engine version alone, which is
    // what the rule generalises over.
    let mut rows: Vec<(String, String, Option<String>)> = Vec::new();
    for (index, version) in SELECTABLE_ENGINE_VERSIONS.iter().enumerate() {
        rows.push((
            format!("the catalog entry {version:?}"),
            format!("engine-version-{index}"),
            Some((*version).to_string()),
        ));
    }
    rows.push((
        "a workgroup that selects no version at all".to_string(),
        "engine-version-unselected".to_string(),
        None,
    ));

    for (case, work_group, version) in &rows {
        given_work_group(&router, work_group, version.as_deref()).await;
        let session_id = given_idle_session(&router, work_group).await;
        let before = listed_calculations(&router, &session_id).await;
        let (status, answered) = submit(&router, &session_id, "print(2 + 3)").await;

        // The service's own decision, asserted beside the wire so a rewording of either fails
        // this row.
        let takes_calculations = runs_calculations(version.as_deref());
        assert_eq!(
            takes_calculations,
            version
                .as_deref()
                .is_some_and(|version| version == PYSPARK_ENGINE_VERSION),
            "case {case:?}: of the published set, only {PYSPARK_ENGINE_VERSION:?} runs \
             calculations, got {takes_calculations} for {version:?}"
        );

        if takes_calculations {
            assert_eq!(
                status, 200,
                "case {case:?}: a submission must be accepted, got {status} with {answered:?}"
            );
            let minted = answered["CalculationExecutionId"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: an accepted submission answers with an id, got \
                            {answered:?}")
                })
                .to_string();
            let after = listed_calculations(&router, &session_id).await;
            assert!(
                after.contains(&minted) && after.len() == before.len() + 1,
                "case {case:?}: the accepted calculation {minted} must be the one the session \
                 gained, got {before:?} then {after:?}"
            );
            continue;
        }

        assert_refusal(
            case,
            status,
            &answered,
            ERROR_CODE_UNAUTHORIZED,
            SESSION_NOT_FOUND,
        );
        // A refused submission started NOTHING: no calculation was minted for it, and the
        // session is still able to accept one.
        let after = listed_calculations(&router, &session_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused submission must mint no calculation, got {after:?} where \
             the session held {before:?}"
        );
        let state = session_state(&router, &session_id).await;
        assert_eq!(
            state, SESSION_STATE_IDLE,
            "case {case:?}: a refused submission must leave the session able to accept work, \
             got {state:?}"
        );
    }
}
