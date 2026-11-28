// SPDX-License-Identifier: CC0-1.0

//! `jobQueueType` is reported for every job queue, derived from the environments it orders
//! where the create states none, over the wire.
//!
//! `JobQueueDetail$jobQueueType` is "the type of job queue. For service jobs that run on
//! SageMaker Training, this value is `SAGEMAKER_TRAINING`. For regular container jobs, this
//! value is `EKS`, `ECS`, or `ECS_FARGATE` depending on the compute environment"
//! (`smithy_query(query="shape", shape="JobQueueDetail")`), so a queue created without the
//! optional member still reports one: the type of what it dispatches to.
//!
//! The rules under test, each over a SET of inputs:
//!
//! * every queue a create accepts reports a `jobQueueType`, and where the create states
//!   none it is the type of the environment the queue would place work on first — the table
//!   in [`a_queues_type_is_derived_from_the_environment_it_dispatches_to`] has one row per
//!   modelled `CRType`, plus an environment Batch manages no compute resources for, an
//!   Amazon EKS-orchestrated environment, and a SERVICE environment;
//! * a create that STATES the member is answered with what it stated, and one that states
//!   none with the environment's type
//!   ([`a_create_states_the_type_or_the_environment_decides_it`]);
//! * the type is settled by the create and no update moves it
//!   ([`the_type_a_create_settled_survives_every_update`]);
//! * the derivation reads the FIRST environment the queue would try, whichever position in
//!   the request named it
//!   ([`the_order_a_queue_carries_decides_which_environment_the_type_comes_from`]).
//! * the derivation reads the FIRST environment the queue would try, whichever position in
//!   the request named it
//!   ([`the_order_a_queue_carries_decides_which_environment_the_type_comes_from`]).

use std::time::Duration;

use serde_json::{json, Value};

use service_com_amazonaws_batch_awsbatchv20160810::ops::types::{
    C_R_TYPE_VALUES, JOB_QUEUE_TYPE_VALUES,
};
use service_com_amazonaws_batch_awsbatchv20160810::state;

use crate::job_lifecycle::{describe_job_queue, Batch, REGION};

/// One row of the environment table: a compute environment created from `create`, and the
/// `jobQueueType` a queue over it must report.
struct Row {
    case: &'static str,
    /// The `CreateComputeEnvironment` members beside `computeEnvironmentName`.
    create: fn() -> Value,
    /// The `JobQueueType` the queue over it reports.
    queue_type: &'static str,
}

/// The networking a Fargate compute environment needs, beside the two required members of
/// `ComputeResource` (`type`, `maxvCpus`).
fn compute_resources(compute_type: &str) -> Value {
    json!({
        "type": compute_type,
        "maxvCpus": 16,
        "subnets": ["subnet-1111"],
        "securityGroupIds": ["sg-1111"],
    })
}

/// One row per modelled `CRType`
/// (`smithy_query(query="shape", shape="CRType")`: EC2, SPOT, FARGATE, FARGATE_SPOT,
/// ECS_MANAGED_INSTANCES), plus the two environments whose type is not decided by compute
/// resources at all: one Batch manages none for, and one orchestrated with Amazon EKS.
const COMPUTE_ROWS: &[Row] = &[
    Row {
        case: "a MANAGED Fargate environment",
        create: || json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE")}),
        queue_type: "ECS_FARGATE",
    },
    Row {
        case: "a MANAGED Fargate Spot environment",
        create: || json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE_SPOT")}),
        queue_type: "ECS_FARGATE",
    },
    Row {
        case: "a MANAGED Amazon EC2 environment",
        create: || json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("EC2")}),
        queue_type: "ECS",
    },
    Row {
        case: "a MANAGED Spot environment",
        create: || json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("SPOT")}),
        queue_type: "ECS",
    },
    Row {
        case: "a MANAGED Amazon ECS Managed Instances environment",
        create: || json!({"type": "MANAGED", "state": "ENABLED", "computeResources": {"type": "ECS_MANAGED_INSTANCES", "maxvCpus": 16}}),
        queue_type: "ECS_MANAGED_INSTANCES",
    },
    Row {
        case: "an UNMANAGED environment, which Batch manages no compute resources for",
        create: || json!({"type": "UNMANAGED", "state": "ENABLED"}),
        queue_type: "ECS",
    },
    Row {
        case: "an environment orchestrated with Amazon EKS",
        create: || {
            json!({
                "type": "MANAGED",
                "state": "ENABLED",
                "computeResources": compute_resources("EC2"),
                "eksConfiguration": {
                    "eksClusterArn": format!(
                        "arn:aws:eks:{REGION}:{}:cluster/batch",
                        engine::EMULATOR_ACCOUNT_ID
                    ),
                    "kubernetesNamespace": "batch-jobs",
                },
            })
        },
        queue_type: "EKS",
    },
];

/// Create the compute environment `name` from `members`; answers its ARN.
async fn compute_environment(batch: &Batch, name: &str, members: Value) -> String {
    let mut request = members;
    request["computeEnvironmentName"] = json!(name);
    let body = batch.ok("/v1/createcomputeenvironment", request).await;
    body["computeEnvironmentArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case create {name}: expected an ARN, got {body}"))
        .to_string()
}

/// A service environment called `name`; answers its ARN.
async fn service_environment(batch: &Batch, name: &str) -> String {
    let body = batch
        .ok(
            "/v1/createserviceenvironment",
            json!({
                "serviceEnvironmentName": name,
                // `ServiceEnvironmentType`'s only modelled value
                // (`smithy_query(query="shape", shape="ServiceEnvironmentType")`).
                "serviceEnvironmentType": state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING,
                "capacityLimits": [{"maxCapacity": 4, "capacityUnit": "NUM_INSTANCES"}],
            }),
        )
        .await;
    body["serviceEnvironmentArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case create {name}: expected an ARN, got {body}"))
        .to_string()
}

/// Create the job queue `name` from `members`; answers its ARN.
async fn job_queue(batch: &Batch, name: &str, members: Value) -> String {
    let mut request = members;
    request["jobQueueName"] = json!(name);
    request["priority"] = json!(1);
    let body = batch.ok("/v1/createjobqueue", request).await;
    body["jobQueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case create {name}: expected an ARN, got {body}"))
        .to_string()
}

/// `DescribeJobQueues` for `reference`, polled until the queue reports `VALID` — the state
/// the scenario reads a settled queue back in. Waits for the CONDITION, with a deadline far
/// longer than the span the clock owes.
async fn settled_queue(batch: &Batch, case: &str, reference: &str) -> Value {
    let span = u64::try_from(state::JOB_PHASE_MILLIS).unwrap_or(500);
    for _ in 0..240 {
        let described = describe_job_queue(batch, reference).await;
        if described["status"].as_str() == Some(state::STATUS_VALID) {
            return described;
        }
        tokio::time::sleep(Duration::from_millis((span / 10).max(5))).await;
    }
    panic!("case {case}: the job queue {reference} never reached VALID");
}

/// The `jobQueueType` of a described queue, which must be PRESENT: a client reads the
/// member by key, so an absent one is the defect.
fn reported_type(case: &str, described: &Value) -> String {
    let reported = described
        .get("jobQueueType")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case}: expected a jobQueueType member, got {described}"));
    assert!(
        JOB_QUEUE_TYPE_VALUES.contains(&reported),
        "case {case}: expected one of the modelled JobQueueType values {JOB_QUEUE_TYPE_VALUES:?}, got {reported:?}"
    );
    reported.to_string()
}

/// RULE: a queue reports the type of the environment it dispatches to — one row per
/// modelled compute type, an environment with no managed compute resources, an
/// EKS-orchestrated environment, and a service environment.
#[tokio::test]
async fn a_queues_type_is_derived_from_the_environment_it_dispatches_to() {
    // The compute rows cover every modelled `CRType` and two environments besides.
    assert_eq!(
        COMPUTE_ROWS.len(),
        C_R_TYPE_VALUES.len() + 2,
        "case the environment table: expected a row per modelled CRType {C_R_TYPE_VALUES:?} plus the unmanaged and EKS environments, got {}",
        COMPUTE_ROWS.len()
    );
    let batch = Batch::new();
    for (index, row) in COMPUTE_ROWS.iter().enumerate() {
        let case = row.case;
        let environment = format!("ce-derive-{index}");
        let environment_arn = compute_environment(&batch, &environment, (row.create)()).await;
        let queue = format!("jq-derive-{index}");
        job_queue(
            &batch,
            &queue,
            json!({
                "computeEnvironmentOrder": [
                    {"order": 1, "computeEnvironment": &environment_arn},
                ],
            }),
        )
        .await;

        let described = settled_queue(&batch, case, &queue).await;
        let reported = reported_type(case, &described);
        assert_eq!(
            reported, row.queue_type,
            "case {case}: expected jobQueueType {:?}, got {reported:?} in {described}",
            row.queue_type
        );
    }

    // A queue over a SERVICE environment dispatches service jobs, so its type is the type
    // of that environment.
    let service_arn = service_environment(&batch, "se-derive").await;
    job_queue(
        &batch,
        "jq-derive-service",
        json!({"serviceEnvironmentOrder": [{"order": 1, "serviceEnvironment": &service_arn}]}),
    )
    .await;
    let case = "a queue over a service environment";
    let described = settled_queue(&batch, case, "jq-derive-service").await;
    let reported = reported_type(case, &described);
    assert_eq!(
        reported,
        state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING,
        "case {case}: expected jobQueueType {:?}, got {reported:?} in {described}",
        state::JOB_QUEUE_TYPE_SAGEMAKER_TRAINING
    );
}

/// RULE: the derivation fills the member a create left unstated — a create that STATES a
/// `jobQueueType` is answered with the type it stated, and one that states none reports the
/// type of the environment it dispatches to.
#[tokio::test]
async fn a_create_states_the_type_or_the_environment_decides_it() {
    let batch = Batch::new();
    let fargate = compute_environment(
        &batch,
        "ce-stated",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE")}),
    )
    .await;

    // Every modelled `JobQueueType` value
    // (`smithy_query(query="shape", shape="JobQueueType")`), then a create that states none,
    // whose answer the environment decides.
    let stated: Vec<Option<&str>> = JOB_QUEUE_TYPE_VALUES
        .iter()
        .map(|value| Some(*value))
        .chain(std::iter::once(None))
        .collect();
    for (index, value) in stated.iter().enumerate() {
        let case = value.unwrap_or("<no jobQueueType stated>");
        let queue = format!("jq-stated-{index}");
        let mut members = json!({
            "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &fargate}],
        });
        if let Some(value) = value {
            members["jobQueueType"] = json!(value);
        }
        job_queue(&batch, &queue, members).await;

        // The Fargate environment decides only where the create stated nothing.
        let wanted = value.unwrap_or("ECS_FARGATE");
        let described = settled_queue(&batch, case, &queue).await;
        let reported = reported_type(case, &described);
        assert_eq!(
            reported, wanted,
            "case a create stating {case}: expected jobQueueType {wanted:?}, got {reported:?} in {described}"
        );
    }
}

/// RULE: a queue's type is settled by its CREATE and never moves — `UpdateJobQueue` has no
/// `jobQueueType` member at all
/// (`smithy_query(query="operation", operation="UpdateJobQueue")`), so no update changes the
/// type a queue reports, whether the create stated it or the environments decided it.
#[tokio::test]
async fn the_type_a_create_settled_survives_every_update() {
    let batch = Batch::new();
    let fargate = compute_environment(
        &batch,
        "ce-swap-fargate",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE")}),
    )
    .await;
    let ec2 = compute_environment(
        &batch,
        "ce-swap-ec2",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("EC2")}),
    )
    .await;

    // One queue whose type the environment decided, one whose create stated a different
    // value: neither moves.
    for (index, (case, stated, wanted)) in [
        (
            "a queue whose type its Fargate environment decided",
            None,
            "ECS_FARGATE",
        ),
        ("a queue whose create stated ECS", Some("ECS"), "ECS"),
    ]
    .into_iter()
    .enumerate()
    {
        let queue = format!("jq-swap-{index}");
        let mut members = json!({
            "computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &fargate}],
        });
        if let Some(stated) = stated {
            members["jobQueueType"] = json!(stated);
        }
        job_queue(&batch, &queue, members).await;
        let described = settled_queue(&batch, case, &queue).await;
        assert_eq!(
            reported_type(case, &described),
            wanted,
            "case {case}: expected jobQueueType {wanted:?} at the create, got {described}"
        );

        // Each update names a different member — the order replaced, the priority alone —
        // and the type is unmoved by all of them.
        for (step, patch) in [
            (
                "the order replaced with an Amazon EC2 environment",
                json!({"computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &ec2}]}),
            ),
            ("the priority alone", json!({"priority": 5})),
            (
                "the order replaced with the Fargate environment again",
                json!({"computeEnvironmentOrder": [{"order": 1, "computeEnvironment": &fargate}]}),
            ),
        ] {
            let mut request = patch;
            request["jobQueue"] = json!(&queue);
            batch.ok("/v1/updatejobqueue", request).await;
            let described = settled_queue(&batch, case, &queue).await;
            let reported = reported_type(case, &described);
            assert_eq!(
                reported, wanted,
                "case {case}, {step}: expected jobQueueType {wanted:?} still, got {reported:?} in {described}"
            );
        }
    }
}

/// RULE: the type is read off the environment the queue would try FIRST ("Compute
/// environments are tried in ascending order"), so a queue over several environments of one
/// platform reports that platform's type however many entries it orders and in whatever
/// sequence the request listed them.
///
/// The rows order environments of the SAME platform only, because a queue cannot mix them:
/// "All of the compute environments must be either Amazon EC2 (`EC2` or `SPOT`) or Fargate
/// (`FARGATE` or `FARGATE_SPOT`). Amazon EC2 and Fargate compute environments can't be
/// mixed" (`JobQueueDetail$priority`).
#[tokio::test]
async fn the_order_a_queue_carries_decides_which_environment_the_type_comes_from() {
    let batch = Batch::new();
    let fargate = compute_environment(
        &batch,
        "ce-order-fargate",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE")}),
    )
    .await;
    let fargate_spot = compute_environment(
        &batch,
        "ce-order-fargate-spot",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("FARGATE_SPOT")}),
    )
    .await;
    let ec2 = compute_environment(
        &batch,
        "ce-order-ec2",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("EC2")}),
    )
    .await;
    let spot = compute_environment(
        &batch,
        "ce-order-spot",
        json!({"type": "MANAGED", "state": "ENABLED", "computeResources": compute_resources("SPOT")}),
    )
    .await;

    // The rows vary the NUMBER of entries, the `order` values they carry and the sequence
    // the request lists them in.
    let rows = [
        (
            "one Fargate entry, ordered 7 rather than 1",
            json!([{"order": 7, "computeEnvironment": &fargate}]),
            "ECS_FARGATE",
        ),
        (
            "two Fargate entries, listed in ascending order",
            json!([
                {"order": 1, "computeEnvironment": &fargate},
                {"order": 2, "computeEnvironment": &fargate_spot},
            ]),
            "ECS_FARGATE",
        ),
        (
            "two Fargate entries, listed with the second one first",
            json!([
                {"order": 2, "computeEnvironment": &fargate_spot},
                {"order": 1, "computeEnvironment": &fargate},
            ]),
            "ECS_FARGATE",
        ),
        (
            "two Amazon EC2 entries, listed with the higher order first",
            json!([
                {"order": 3, "computeEnvironment": &spot},
                {"order": 1, "computeEnvironment": &ec2},
            ]),
            "ECS",
        ),
    ];
    for (index, (case, order, wanted)) in rows.iter().enumerate() {
        let queue = format!("jq-order-{index}");
        job_queue(&batch, &queue, json!({"computeEnvironmentOrder": order})).await;
        let described = settled_queue(&batch, case, &queue).await;
        let reported = reported_type(case, &described);
        assert_eq!(
            &reported, wanted,
            "case {case}: expected jobQueueType {wanted:?}, got {reported:?} in {described}"
        );
    }
}
