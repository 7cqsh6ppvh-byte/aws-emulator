// SPDX-License-Identifier: CC0-1.0

//! A service's DEPLOYMENT HISTORY across repeated rollouts, driven end to end over the
//! shared wire harness in [`crate::ecs_wire`].
//!
//! The rule under test: **every rollout the ECS service scheduler STARTS for a service is
//! recorded as a service deployment of its own** — the create's, one of another workload
//! configuration, and one forced onto the configuration already deployed — so a client
//! walking `ListServiceDeployments` sees one record per rollout, newest first, each with its
//! own ARN and its own `createdAt`, the newest being the one the service reports as current;
//! a call that starts NO rollout (a scale of the count alone) adds none.
//!
//! The docs the rule is read off:
//!
//! * `ListServiceDeployments`: "This operation lists all the service deployments that meet
//!   the specified filter criteria. A service deployment happens when you release a software
//!   update for the service."
//! * `UpdateService$forceNewDeployment`: "Determines whether to force a new deployment of the
//!   service. By default, deployments aren't forced. You can use this option to start a new
//!   deployment with no service definition changes. For example, you can update a service's
//!   tasks to use a newer Docker image with the same image/tag combination
//!   (`my_image:latest`) or to roll Fargate tasks onto a newer platform version" — a software
//!   update the service definition does not describe, so it is a rollout like any other.
//! * `ServiceRevision`: "A service revision contains a record of the workload configuration
//!   Amazon ECS is attempting to deploy" — unchanged by a forced redeployment, which is why
//!   such a rollout targets the revision the release before it recorded.
//! * `Deployment$rolloutState`: "When a service deployment is started, it begins in an
//!   `IN_PROGRESS` state. When the service reaches a steady state, the deployment transitions
//!   to a `COMPLETED` state."
//! * `Service$currentServiceDeployment`: "The ARN of the current service deployment."
//!
//! The rows differ along what the rule generalises over: WHAT starts the rollout (the force
//! flag alone, the force flag with a count change, a move onto another task-definition
//! revision) and how many tasks the rollout has to place. Every wait is a poll for the
//! CONDITION the clock owes, never a sleep, and every value asserted is read back through
//! `DescribeServices` and `ListServiceDeployments`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{cluster_with_capacity, list, ok, poll_until, register_definition, service,
                      string};

/// The cluster every service of this suite is created in.
const CLUSTER: &str = "rollouts";

/// One row: the `UpdateService` members the round sends, the count the service wants after
/// it, and whether the call STARTS a rollout (and so records a service deployment).
struct Round {
    name: &'static str,
    patch: Value,
    desired: i64,
    starts_a_rollout: bool,
}

/// One service, as `DescribeServices` reports it.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    list(&body, "services", case)
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected {name} to be described, got {body}"))
}

/// The service's `PRIMARY` deployment once the rollout it reports has reached its steady
/// state with the whole task set it wants, looked for until it does: where a rollout stands
/// is the CLOCK's, so the wait is for the condition and not for a span.
async fn poll_converged(
    router: &MultiServiceRouter,
    name: &str,
    desired: i64,
    previous_id: &str,
    case: &str,
) -> Value {
    let settled = poll_until(
        case,
        &format!("a PRIMARY deployment other than {previous_id:?} at its steady state"),
        || describe(router, name, case),
        |reported| {
            list(reported, "deployments", case)
                .first()
                .is_some_and(|primary| {
                    primary["status"] == json!("PRIMARY")
                        && primary["rolloutState"] == json!("COMPLETED")
                        && primary["runningCount"] == json!(desired)
                        && primary["pendingCount"] == json!(0)
                        && primary["id"] != json!(previous_id)
                })
        },
    )
    .await;
    list(&settled, "deployments", case)
        .first()
        .cloned()
        .expect("the poll settled on a reported PRIMARY deployment")
}

/// Every deployment `ListServiceDeployments` reports for the service, in the order it
/// reports them.
async fn history(router: &MultiServiceRouter, name: &str, case: &str) -> Vec<Value> {
    let body = ok(
        router,
        "ListServiceDeployments",
        json!({ "cluster": CLUSTER, "service": name }),
        case,
    )
    .await;
    list(&body, "serviceDeployments", case)
}

/// The instant a brief carries, as the epoch seconds an `awsJson1_1` body renders it as.
fn created_at(deployment: &Value, case: &str) -> f64 {
    deployment["createdAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("case {case:?}: expected a createdAt, got {deployment}"))
}

#[tokio::test]
async fn every_rollout_the_scheduler_starts_is_recorded_as_a_service_deployment_of_its_own() {
    let router = service();
    let case = "setup";
    cluster_with_capacity(&router, CLUSTER, case).await;
    register_definition(&router, "rolloutfamily", case).await;
    // A second revision, so one round can start a rollout by RELEASING another workload
    // configuration rather than by forcing one.
    let second_revision = register_definition(&router, "rolloutfamily", case).await;

    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": "web",
            "taskDefinition": "rolloutfamily:1",
            "desiredCount": 1,
            "launchType": "EC2",
        }),
        case,
    )
    .await;

    // The create started the service's first rollout, so the history holds exactly its
    // record once the clock has settled it.
    let case = "the create's own rollout";
    let mut primary_id = string(&poll_converged(&router, "web", 1, "", case).await, "id", case);
    let mut recorded = history(&router, "web", case).await;
    assert_eq!(
        recorded.len(),
        1,
        "case {case:?}: expected the create to record one deployment, got {recorded:?}"
    );

    let rounds: [Round; 5] = [
        Round {
            name: "a forced redeployment of the configuration already deployed",
            patch: json!({ "forceNewDeployment": true }),
            desired: 1,
            starts_a_rollout: true,
        },
        Round {
            name: "a second forced redeployment, back to back",
            patch: json!({ "forceNewDeployment": true }),
            desired: 1,
            starts_a_rollout: true,
        },
        Round {
            name: "a forced redeployment that scales the service out with it",
            patch: json!({ "forceNewDeployment": true, "desiredCount": 2 }),
            desired: 2,
            starts_a_rollout: true,
        },
        Round {
            name: "a move onto another task definition revision",
            patch: json!({ "taskDefinition": second_revision.clone() }),
            desired: 2,
            starts_a_rollout: true,
        },
        Round {
            name: "a scale of the count alone",
            patch: json!({ "desiredCount": 1 }),
            desired: 1,
            starts_a_rollout: false,
        },
    ];

    for round in &rounds {
        let case = round.name;
        let mut request = json!({ "cluster": CLUSTER, "service": "web" });
        for (member, value) in round.patch.as_object().expect("the patch is an object") {
            request[member] = value.clone();
        }
        let updated = ok(&router, "UpdateService", request, case).await;

        if !round.starts_a_rollout {
            // A call that starts no rollout leaves the service on the rollout — and so on
            // the service deployment — it was already on, however its task set changes.
            let after = history(&router, "web", case).await;
            assert_eq!(
                after.len(),
                recorded.len(),
                "case {case:?}: expected the history to stay at {} record(s), got {after:?}",
                recorded.len()
            );
            assert_eq!(
                string(&updated["service"], "currentServiceDeployment", case),
                string(&recorded[0], "serviceDeploymentArn", case),
                "case {case:?}: the service stays on the deployment it was on, got {updated}"
            );
            continue;
        }

        let primary = poll_converged(&router, "web", round.desired, &primary_id, case).await;
        let settled_id = string(&primary, "id", case);
        let after = history(&router, "web", case).await;
        assert_eq!(
            after.len(),
            recorded.len() + 1,
            "case {case:?}: expected {} recorded deployment(s), got {after:?}",
            recorded.len() + 1
        );
        // Newest first, each entry its own record: a new ARN at the head and the records
        // behind it exactly the ones that were there before.
        let arns: Vec<String> = after
            .iter()
            .map(|deployment| string(deployment, "serviceDeploymentArn", case))
            .collect();
        let before_arns: Vec<String> = recorded
            .iter()
            .map(|deployment| string(deployment, "serviceDeploymentArn", case))
            .collect();
        assert_eq!(
            arns[1..],
            before_arns[..],
            "case {case:?}: expected the newest record at the head of the history it had, \
             got {arns:?} against {before_arns:?}"
        );
        for window in after.windows(2) {
            assert!(
                created_at(&window[0], case) > created_at(&window[1], case),
                "case {case:?}: expected every record to carry its own createdAt, newest \
                 first, got {:?} before {:?}",
                window[0],
                window[1]
            );
        }
        // The rollout this one replaced had reached its steady state, so it is recorded as
        // the success it was, and the service reports the new one as current.
        assert_eq!(
            string(&after[1], "status", case),
            "SUCCESSFUL",
            "case {case:?}: the rollout this one replaced had settled, got {after:?}"
        );
        let reported = describe(&router, "web", case).await;
        assert_eq!(
            string(&reported, "currentServiceDeployment", case),
            arns[0],
            "case {case:?}: the newest record is the service's current deployment, got \
             {reported}"
        );
        // The rollout the record names is the one the service reports as PRIMARY, and the
        // revision it targets is the configuration the service now runs.
        let described = crate::ecs_wire::describe_service_deployment(&router, &arns[0], case).await;
        assert_eq!(
            string(&described, "status", case),
            "SUCCESSFUL",
            "case {case:?}: a settled rollout is SUCCESSFUL, got {described}"
        );
        assert_eq!(
            described["targetServiceRevision"]["requestedTaskCount"],
            json!(round.desired),
            "case {case:?}: the rollout asks for the count the service wants, got {described}"
        );
        assert_eq!(
            string(&described["targetServiceRevision"], "arn", case),
            string(
                &list(&reported, "currentServiceRevisions", case)[0],
                "arn",
                case
            ),
            "case {case:?}: the rollout targets the revision the service runs, got {described}"
        );

        primary_id = settled_id;
        recorded = after;
    }
}
