// SPDX-License-Identifier: CC0-1.0

//! What a network migration execution reports as its `activity`, end to end over HTTP.
//!
//! THE RULE UNDER TEST: an execution's `activity` is the work its current `stage` is the stage
//! of, so every execution a read reports carries one — a definition's create stages its
//! execution at the pipeline's first stage (`MAPPING`) with that stage's activity (`MAPPING`),
//! and each `Start*` operation of the pipeline leaves the stage it started together with that
//! stage's activity. `activity` is a modelled member of `NetworkMigrationExecution`
//! (`ExecutionStageActivity`: `MAPPING`, `MAPPING_UPDATE`, `CODE_GENERATION`, `DEPLOY`,
//! `DEPLOYED_STACKS_DELETION`, `ANALYZE` — `smithy_query(query="closure",
//! operation="ListNetworkMigrationExecutions")`), never absent on an execution the service
//! holds.
//!
//! The rows differ along what the rule generalises over: how much of the definition the create
//! supplies, how many definitions the account holds (each staged its own execution), and which
//! stage the execution is at when it is read (staged, after a mapping run, after an analysis
//! run).
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and reads the staged execution back
//! through `ListNetworkMigrationExecutions` — the implemented reader of it. The harness
//! (`Mgn`, the account constants) is the one `application_lifecycle.rs` defines.

use serde_json::{json, Value};

use crate::application_lifecycle::{Mgn, EMULATOR_ACCOUNT};

/// The modelled `http.uri` of each operation this suite drives, without the leading slash the
/// harness adds.
const CREATE_DEFINITION: &str = "network-migration/CreateNetworkMigrationDefinition";
const LIST_EXECUTIONS: &str = "network-migration/ListNetworkMigrationExecutions";
const START_MAPPING: &str = "network-migration/StartNetworkMigrationMapping";
const START_ANALYSIS: &str = "network-migration/StartNetworkMigrationAnalysis";

/// The `ExecutionStatus` values this suite names. Source:
/// `smithy_query(query="closure",operation="ListNetworkMigrationExecutions")` →
/// `ExecutionStatus.values`.
const PENDING: &str = "PENDING";
const STARTED: &str = "STARTED";

/// The `ExecutionStage` / `ExecutionStageActivity` values this suite names, from the same
/// source (`ExecutionStage.values`, `ExecutionStageActivity.values`).
const STAGE_MAPPING: &str = "MAPPING";
const ACTIVITY_MAPPING: &str = "MAPPING";
const STAGE_ANALYZE: &str = "ANALYZE";
const ACTIVITY_ANALYZE: &str = "ANALYZE";

/// Every value the model's `ExecutionStageActivity` declares, so an activity a read reports
/// can be checked against the catalog rather than against one row.
const EVERY_ACTIVITY: [&str; 6] = [
    "MAPPING",
    "MAPPING_UPDATE",
    "CODE_GENERATION",
    "DEPLOY",
    "DEPLOYED_STACKS_DELETION",
    "ANALYZE",
];

/// The definitions this suite creates: the rows differ in how much of the definition the
/// request supplies, so the staged execution's activity cannot come from any member of it.
fn definition_requests() -> Vec<(&'static str, Value)> {
    vec![
        (
            "name and the required members only",
            json!({
                "name": "plan-minimal",
                "targetS3Configuration": {
                    "s3Bucket": "migration-artifacts",
                    "s3BucketOwner": EMULATOR_ACCOUNT,
                },
                "targetNetwork": {"topology": "ISOLATED_VPC"},
            }),
        ),
        (
            "a description, tags and a provisioning strategy",
            json!({
                "name": "plan with every member",
                "description": "the whole plan",
                "targetS3Configuration": {
                    "s3Bucket": "migration-artifacts",
                    "s3BucketOwner": EMULATOR_ACCOUNT,
                },
                "targetNetwork": {"topology": "ISOLATED_VPC"},
                "vpcProvisioningStrategy": "CREATE_NEW",
                "tags": {"env": "dev"},
            }),
        ),
    ]
}

/// Create one definition, answering its `networkMigrationDefinitionID`.
async fn create_definition(mgn: &Mgn, case: &str, request: &Value) -> String {
    let (status, created) = mgn.call(CREATE_DEFINITION, request).await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateNetworkMigrationDefinition expected 201, got {status} with \
         {created:?}"
    );
    created["networkMigrationDefinitionID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no networkMigrationDefinitionID in {created:?}"))
        .to_string()
}

/// The one execution `definition_id` holds, read back through the listing.
async fn only_execution(mgn: &Mgn, case: &str, definition_id: &str) -> Value {
    let (status, listed) = mgn
        .call(
            LIST_EXECUTIONS,
            &json!({"networkMigrationDefinitionID": definition_id}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListNetworkMigrationExecutions expected 200, got {status} with {listed:?}"
    );
    let items = listed["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no items array in {listed:?}"));
    assert_eq!(
        items.len(),
        1,
        "case {case:?}: the definition must report exactly its one execution, got {items:?}"
    );
    items[0].clone()
}

/// Assert the execution reports `status`, `stage` and `activity`, with the activity one of the
/// modelled catalog's values.
fn assert_reports(case: &str, execution: &Value, status: &str, stage: &str, activity: &str) {
    assert_eq!(
        (
            execution["status"].as_str(),
            execution["stage"].as_str(),
            execution["activity"].as_str(),
        ),
        (Some(status), Some(stage), Some(activity)),
        "case {case:?}: expected (status, stage, activity) \
         ({status:?}, {stage:?}, {activity:?}), got {execution:?}"
    );
    let reported = execution["activity"].as_str().unwrap_or_default();
    assert!(
        EVERY_ACTIVITY.contains(&reported),
        "case {case:?}: the activity must be a modelled ExecutionStageActivity value, got \
         {reported:?}"
    );
}

/// A definition's create stages one execution that reports the first stage's activity, for
/// every definition the account holds and whatever the create supplied — and a second read
/// reports the same execution.
#[tokio::test]
async fn a_staged_execution_reports_the_first_stages_activity() {
    let mgn = Mgn::new();
    for (case, request) in definition_requests() {
        let definition_id = create_definition(&mgn, case, &request).await;
        let staged = only_execution(&mgn, case, &definition_id).await;
        assert_reports(case, &staged, PENDING, STAGE_MAPPING, ACTIVITY_MAPPING);

        // A read stages nothing and changes nothing: the same execution is reported again.
        let again = only_execution(&mgn, case, &definition_id).await;
        assert_eq!(
            again, staged,
            "case {case:?}: a second read must report the same staged execution, got {again:?}"
        );
    }
}

/// Starting a stage of the pipeline leaves the execution at that stage WITH that stage's
/// activity, so the member a read reports keeps following the stage rather than being set
/// once.
#[tokio::test]
async fn starting_a_stage_leaves_that_stages_activity() {
    // (case, the operation that starts a stage, the stage and the activity the execution
    // must then report). Both operations take exactly the two ids
    // (`smithy_query(query="operation",operation="StartNetworkMigrationMapping,
    // StartNetworkMigrationAnalysis")`) and answer 202.
    let rows: [(&str, &str, &str, &str); 2] = [
        (
            "a mapping run",
            START_MAPPING,
            STAGE_MAPPING,
            ACTIVITY_MAPPING,
        ),
        (
            "an analysis run",
            START_ANALYSIS,
            STAGE_ANALYZE,
            ACTIVITY_ANALYZE,
        ),
    ];

    for (case, operation, stage, activity) in rows {
        let mgn = Mgn::new();
        let definition_id = create_definition(
            &mgn,
            case,
            &json!({
                "name": format!("plan for {case}"),
                "targetS3Configuration": {
                    "s3Bucket": "migration-artifacts",
                    "s3BucketOwner": EMULATOR_ACCOUNT,
                },
                "targetNetwork": {"topology": "ISOLATED_VPC"},
            }),
        )
        .await;
        let staged = only_execution(&mgn, case, &definition_id).await;
        let execution_id = staged["networkMigrationExecutionID"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no networkMigrationExecutionID in {staged:?}"))
            .to_string();

        let request = json!({
            "networkMigrationDefinitionID": definition_id,
            "networkMigrationExecutionID": execution_id,
        });
        let (status, started) = mgn.call(operation, &request).await;
        assert_eq!(
            status, 202,
            "case {case:?}: {operation} expected 202, got {status} with {started:?}"
        );

        let running = only_execution(&mgn, case, &definition_id).await;
        assert_reports(case, &running, STARTED, stage, activity);
    }
}
