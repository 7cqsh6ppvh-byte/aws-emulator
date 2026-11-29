// SPDX-License-Identifier: CC0-1.0

//! A deleted service HOLDS its name for as long as the drain lasts, and the clock is what
//! frees it — driven end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A service name belongs to the record that holds it in a cluster until that record has
//! > finished draining. `DeleteService` leaves the service `DRAINING` ("the service status
//! > moves from ACTIVE to DRAINING ... After all tasks have transitioned to either STOPPING
//! > or STOPPED status, the service status moves from DRAINING to INACTIVE"), and while it is
//! > `DRAINING` a `CreateService` naming it in the same cluster is REFUSED with
//! > `InvalidParameterException` and the sentence that states the drain, writes nothing (the
//! > stored record stays the draining one, so no service of that name is reported `ACTIVE`),
//! > and the same create is answered with a new `ACTIVE` service once the clock has taken the
//! > drain to `INACTIVE`.
//!
//! The state the delete is made FROM is the scheduler's own, and is what a client waits for
//! before it tears a service down: a service holds exactly one deployment, of the revision it
//! runs, whose `rolloutState` is `COMPLETED` ("When a service deployment is started, it begins
//! in an IN_PROGRESS state. When the service reaches a steady state, the deployment
//! transitions to a COMPLETED state") with `runningCount` at the count the create asked for
//! and `pendingCount` back to zero, and `ListTasks` with `desiredStatus` `RUNNING` lists
//! exactly that many task ARNs.
//!
//! The rows differ along what the rule generalises over: the launch type and network mode the
//! service places its tasks with (a Fargate service whose `awsvpc` tasks each take an elastic
//! network interface, and an EC2 service whose task runs on capacity registered to the
//! cluster), how many tasks the drain has to stop, and whether the delete names the service by
//! name or by ARN. A recording of one `desiredCount=1` Fargate service is one row of it.
//!
//! Nothing here reaches into the state struct: every value is read back through
//! `DescribeServices` and `ListTasks`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, count, create_cluster, list, ok, poll_until, refusal,
    register_capacity, register_definition, service, string,
};
use crate::task_lifecycle::container;

/// The cluster every row's service runs in.
const CLUSTER: &str = "drainnamereuse";

/// The two task-definition families the rows run: an `awsvpc`, Fargate-compatible revision,
/// and a plain revision the EC2 launch type places on the cluster's capacity.
const FARGATE_FAMILY: &str = "drainnamereusefargate";
const EC2_FAMILY: &str = "drainnamereuseec2";

/// The refusal class a create of a draining name is reported under, and the sentence it
/// carries — fixed text for this error class, with no variable part taken from the request
/// (`state`'s `SERVICE_STILL_DRAINING_MESSAGE`).
const INVALID_PARAMETER: &str = "InvalidParameterException";
const STILL_DRAINING: &str = "Unable to Start a service that is still Draining.";

/// One row of the table.
struct Row {
    case: &'static str,
    /// The `serviceName` the row creates, deletes and tries to create again.
    name: &'static str,
    /// The family the service runs.
    family: &'static str,
    /// `Service$launchType` the tasks are placed with.
    launch_type: &'static str,
    /// Whether the revision is an `awsvpc` one, and so whether the create has to carry a
    /// `networkConfiguration` ("If the network mode is `awsvpc`, the task is allocated an
    /// elastic network interface").
    awsvpc: bool,
    /// How many tasks the service is created with, and so how many the drain has to stop.
    desired: i64,
    /// Whether the `DeleteService` names the service by its ARN rather than by name.
    delete_by_arn: bool,
}

const ROWS: [Row; 3] = [
    Row {
        case: "a Fargate awsvpc service running one task, deleted by name",
        name: "fargateone",
        family: FARGATE_FAMILY,
        launch_type: "FARGATE",
        awsvpc: true,
        desired: 1,
        delete_by_arn: false,
    },
    Row {
        case: "a Fargate awsvpc service running two tasks, deleted by ARN",
        name: "fargatetwo",
        family: FARGATE_FAMILY,
        launch_type: "FARGATE",
        awsvpc: true,
        desired: 2,
        delete_by_arn: true,
    },
    Row {
        case: "an EC2 service running one task on the cluster's capacity",
        name: "ec2one",
        family: EC2_FAMILY,
        launch_type: "EC2",
        awsvpc: false,
        desired: 1,
        delete_by_arn: false,
    },
];

/// Register the `awsvpc`, Fargate-compatible revision the Fargate rows run, and return its
/// ARN.
async fn register_fargate_definition(router: &MultiServiceRouter, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FARGATE_FAMILY,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [container("app", "public.ecr.aws/nginx/nginx:latest")],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// The `CreateService` request one row makes, for `desired` tasks — the SAME request shape
/// whether it is the create that is answered, the one that is refused for the drain, or the
/// one the freed name is created with again.
fn create_request(row: &Row, desired: i64) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "serviceName": row.name,
        "taskDefinition": row.family,
        "desiredCount": desired,
        "launchType": row.launch_type,
    });
    if row.awsvpc {
        request["networkConfiguration"] = awsvpc_network_configuration();
    }
    request
}

/// One service as `DescribeServices` reports it — "Services in the DRAINING or INACTIVE
/// status can still be viewed with the DescribeServices API operation", so this read answers
/// a record in every status the row walks through.
async fn describe(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [name] }),
        case,
    )
    .await;
    assert!(
        list(&body, "failures", case).is_empty(),
        "case {case:?}: expected the service {name} to be viewable, got {body}"
    );
    list(&body, "services", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service {name} back, got {body}"))
}

/// The ARNs of the tasks of `name` the cluster wants RUNNING ("The default status filter is
/// RUNNING, which shows tasks that Amazon ECS has set the desired status to RUNNING").
async fn running_task_arns(router: &MultiServiceRouter, name: &str, case: &str) -> Vec<Value> {
    let listed = ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": name,
            "desiredStatus": "RUNNING",
        }),
        case,
    )
    .await;
    list(&listed, "taskArns", case)
}

/// The one deployment a settled service holds.
fn only_deployment(service_view: &Value, case: &str) -> Value {
    let deployments = list(service_view, "deployments", case);
    assert_eq!(
        deployments.len(),
        1,
        "case {case:?}: expected exactly one deployment, got {service_view}"
    );
    deployments[0].clone()
}

#[tokio::test]
async fn a_draining_service_holds_its_name_until_the_clock_frees_it() {
    let router = service();
    create_cluster(&router, CLUSTER, "setup").await;
    // "The EC2 launch type runs your tasks on Amazon EC2 instances registered to your
    // cluster", so the EC2 row needs a host before it can place anything.
    register_capacity(&router, CLUSTER, "setup").await;
    let fargate_revision = register_fargate_definition(&router, "setup").await;
    let ec2_revision = register_definition(&router, EC2_FAMILY, "setup").await;

    // Every row's service is created up front, so the clock-owed starts of all of them run
    // together rather than one row's waits after another's.
    for row in &ROWS {
        ok(
            &router,
            "CreateService",
            create_request(row, row.desired),
            row.case,
        )
        .await;
    }

    for row in &ROWS {
        let case = row.case;
        let revision = if row.awsvpc {
            &fargate_revision
        } else {
            &ec2_revision
        };

        // The settled state a client tears a service down from, reached by the CLOCK: one
        // deployment of the revision the service runs, COMPLETED, at the count the create
        // asked for with nothing still coming up.
        let settled = poll_until(
            case,
            &format!(
                "one COMPLETED deployment with runningCount {} and pendingCount 0",
                row.desired
            ),
            || describe(&router, row.name, case),
            |view| {
                list(view, "deployments", case).len() == 1
                    && view["deployments"][0]["rolloutState"] == json!("COMPLETED")
                    && view["runningCount"] == json!(row.desired)
                    && view["pendingCount"] == json!(0)
            },
        )
        .await;
        assert_eq!(
            string(&settled, "status", case),
            "ACTIVE",
            "case {case:?}: a service holding its tasks is active, got {settled}"
        );
        let deployment = only_deployment(&settled, case);
        assert_eq!(
            string(&deployment, "taskDefinition", case),
            *revision,
            "case {case:?}: the settled deployment runs the registered revision, got \
             {deployment}"
        );
        assert_eq!(
            (
                count(&deployment, "runningCount", case),
                count(&deployment, "pendingCount", case),
            ),
            (row.desired, 0),
            "case {case:?}: the completed rollout holds the tasks the service runs, got \
             {deployment}"
        );
        let placed = running_task_arns(&router, row.name, case).await;
        assert_eq!(
            placed.len() as i64,
            row.desired,
            "case {case:?}: expected {} task ARN(s) of the settled service, got {placed:?}",
            row.desired
        );
        let service_arn = string(&settled, "serviceArn", case);
        let created_at = settled["createdAt"].clone();
        assert!(
            created_at.is_number(),
            "case {case:?}: expected the service to report when it was created, got {settled}"
        );
        let first_deployment = string(&deployment, "id", case);

        // The teardown: "force ... allows you to delete a service even if it wasn't scaled
        // down to zero tasks."
        let mut delete = if row.delete_by_arn {
            json!({ "service": service_arn })
        } else {
            json!({ "cluster": CLUSTER, "service": row.name })
        };
        delete["force"] = json!(true);
        let deleted = ok(&router, "DeleteService", delete, case).await;
        assert_eq!(
            string(&deleted["service"], "status", case),
            "DRAINING",
            "case {case:?}: the delete leaves the service draining, got {deleted}"
        );

        // The create of the taken name, made while the predecessor drains.
        let (code, message) = refusal(
            &router,
            "CreateService",
            create_request(row, row.desired),
            case,
        )
        .await;
        // The read AFTER it is what shows the attempt landed inside the drain, which is the
        // service's own transition span rather than anything this suite waits out.
        let during = describe(&router, row.name, case).await;
        assert_eq!(
            string(&during, "status", case),
            "DRAINING",
            "case {case:?}: the refused create was made while the predecessor drained, got \
             {during}"
        );
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected an {INVALID_PARAMETER}, got {code:?} with {message:?}"
        );
        assert_eq!(
            message, STILL_DRAINING,
            "case {case:?}: expected the fixed sentence {STILL_DRAINING:?}, got {message:?}"
        );
        // The refused create created NOTHING: the record of that name is still the draining
        // one the delete left, so nothing of that name is reported ACTIVE.
        assert_eq!(
            string(&during, "serviceArn", case),
            service_arn,
            "case {case:?}: the refused create left the drained record in place, got {during}"
        );
        assert_eq!(
            during["createdAt"], created_at,
            "case {case:?}: a refused create writes no new record, got {during}"
        );

        // The name becomes free on its own: the clock finishes the drain, and only then is
        // the SAME create answered.
        poll_until(
            case,
            "the drain to finish",
            || describe(&router, row.name, case),
            |view| view["status"] == json!("INACTIVE"),
        )
        .await;
        assert!(
            running_task_arns(&router, row.name, case).await.is_empty(),
            "case {case:?}: a drained service holds no task the cluster wants running"
        );
        let recreated = ok(&router, "CreateService", create_request(row, 0), case).await;
        let recreated = &recreated["service"];
        assert_eq!(
            string(recreated, "serviceName", case),
            row.name,
            "case {case:?}: the create answers with the name it was asked for, got {recreated}"
        );
        assert_eq!(
            string(recreated, "status", case),
            "ACTIVE",
            "case {case:?}: a drained name is free to create again, got {recreated}"
        );
        // It is a NEW service and not the drained one read back: it wants the count THIS
        // create asked for, and its rollout is a different deployment.
        assert_eq!(
            count(recreated, "desiredCount", case),
            0,
            "case {case:?}: the new service wants what its own create asked for, got \
             {recreated}"
        );
        assert_ne!(
            string(&only_deployment(recreated, case), "id", case),
            first_deployment,
            "case {case:?}: the recreated service rolls out under its own deployment, got \
             {recreated}"
        );

        // Round trip: the new record is what a later reader sees.
        let read_back = describe(&router, row.name, case).await;
        assert_eq!(
            (
                string(&read_back, "status", case),
                count(&read_back, "desiredCount", case),
                count(&read_back, "runningCount", case),
            ),
            ("ACTIVE".to_string(), 0, 0),
            "case {case:?}: expected the new service read back, got {read_back}"
        );
    }
}
