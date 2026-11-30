// SPDX-License-Identifier: CC0-1.0

//! What a Fargate service's EVENT STREAM reports as its scheduler rolls it from one task
//! definition revision onto the next, driven end to end over the shared wire harness in
//! [`crate::ecs_wire`].
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > `Service$events` is "The event stream for your service", and the ECS scheduler's own
//! > account of the work it did belongs there: a service whose scheduler HAS acted is reported
//! > by `DescribeServices` with a NON-EMPTY `events` list — every entry carrying an `id` of its
//! > own, the instant the action happened (`ServiceEvent$createdAt`, "The Unix timestamp for
//! > the time when the event was triggered") and the sentence Amazon ECS words that action in:
//! > `(service <serviceName>) has reached a steady state.` where a rollout settles, and
//! > `(service <serviceName>) has started <n> tasks: (task <id>).` for the tasks it started,
//! > naming the tasks it actually placed. The stream keeps growing across every further
//! > rollout a later `UpdateService` mints, so a client that reads it as a history of the
//! > service's deployments is never handed an empty one for a service that has deployed.
//!
//! The rows differ along what the rule generalises over: how the service's tasks are PLACED —
//! by a `launchType` and by a `capacityProviderStrategy`, the two placements `CreateService`
//! offers — with each row rolled on twice, onto a second and a third revision of its family.
//! That the stream is reported newest first with an id per entry is the sibling suite
//! [`crate::service_event_stream_order`]'s rule, whose check every read here is held to.
//!
//! Nothing here reaches into the state struct: the stream is read back through
//! `DescribeServices`, the tasks it names through `ListTasks`/`DescribeTasks` and the
//! deployments through `ListServiceDeployments`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, list, ok, poll_until, service, string,
    with_members,
};
use crate::service_event_stream_order::{assert_newest_first, describe};

/// The cluster every service of this suite runs in.
const CLUSTER: &str = "revisionevents";

/// The task-definition family they roll through. One family, three revisions: an update onto
/// another revision of the same family is what mints each further deployment.
const FAMILY: &str = "revisioneventsfamily";

/// The image each successive revision starts its one container from — the member that makes
/// the three revisions three different workload configurations.
const IMAGES: [&str; 3] = [
    "public.ecr.aws/nginx/nginx:1.27",
    "public.ecr.aws/nginx/nginx:1.28",
    "public.ecr.aws/nginx/nginx:stable",
];

/// The `capacityProviderStrategy` the second row places its tasks by, over the capacity
/// provider Amazon ECS publishes for every account: "The FARGATE and FARGATE_SPOT capacity
/// providers are available to all accounts and only need to be associated with a cluster to be
/// used in a capacity provider strategy" (`CapacityProviderStrategyItem`).
fn fargate_strategy() -> Value {
    json!([{ "capacityProvider": "FARGATE", "weight": 1 }])
}

/// Register one further revision of [`FAMILY`], Fargate-capable and `awsvpc`, and answer its
/// ARN.
async fn register_revision(router: &MultiServiceRouter, image: &str, case: &str) -> String {
    let body = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "app",
                "image": image,
                "cpu": 0,
                "memory": 128,
                "essential": true,
            }],
        }),
        case,
    )
    .await;
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// The messages of a service's event stream, in the order they are reported.
fn event_messages(service_view: &Value, case: &str) -> Vec<String> {
    list(service_view, "events", case)
        .iter()
        .map(|event| string(event, "message", case))
        .collect()
}

/// How many entries of the stream are the steady state a rollout settled into — one per
/// rollout that reached it.
fn steady_state_entries(service_view: &Value, service_name: &str, case: &str) -> usize {
    let sentence = format!("(service {service_name}) has reached a steady state.");
    event_messages(service_view, case)
        .iter()
        .filter(|message| **message == sentence)
        .count()
}

/// The task ids the START entries of the stream name, in the order the entries carry them.
///
/// The entry's shape is the scheduler's own — `... has started <n> tasks: (task <id>) ...` —
/// so the ids are read out of the `(task <id>)` clauses of the entries that announce a start.
fn started_task_ids(service_view: &Value, case: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for message in event_messages(service_view, case)
        .iter()
        .filter(|message| message.contains("has started"))
    {
        for clause in message.split("(task ").skip(1) {
            if let Some((id, _)) = clause.split_once(')') {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

/// The ids of the tasks of `service_name` the cluster currently holds RUNNING.
async fn running_task_ids(
    router: &MultiServiceRouter,
    service_name: &str,
    case: &str,
) -> Vec<String> {
    let listed = ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "desiredStatus": "RUNNING",
        }),
        case,
    )
    .await;
    let arns: Vec<String> = list(&listed, "taskArns", case)
        .into_iter()
        .map(|arn| arn.as_str().unwrap_or_default().to_string())
        .collect();
    if arns.is_empty() {
        return Vec::new();
    }
    let described = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": arns }),
        case,
    )
    .await;
    let mut ids: Vec<String> = list(&described, "tasks", case)
        .iter()
        .filter(|task| task["lastStatus"] == json!("RUNNING"))
        .map(|task| {
            string(task, "taskArn", case)
                .rsplit('/')
                .next()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    ids.sort();
    ids
}

/// The deployment history of `service_name`, newest first, as `ListServiceDeployments`
/// reports it.
async fn deployment_history(
    router: &MultiServiceRouter,
    service_name: &str,
    case: &str,
) -> Vec<Value> {
    let body = ok(
        router,
        "ListServiceDeployments",
        json!({ "cluster": CLUSTER, "service": service_name }),
        case,
    )
    .await;
    list(&body, "serviceDeployments", case)
}

/// One row: how this row's service places its tasks.
struct Row {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    /// The service's own name, so one cluster holds every row's service.
    service_name: &'static str,
    /// The members the create states its placement with.
    placement: fn() -> Value,
}

/// The two placements the rule is held over.
fn rows() -> [Row; 2] {
    [
        Row {
            case: "a service placed by the Fargate launch type",
            service_name: "bylaunchtype",
            placement: || json!({ "launchType": "FARGATE" }),
        },
        Row {
            case: "a service placed by a capacity provider strategy",
            service_name: "bystrategy",
            placement: || json!({ "capacityProviderStrategy": fargate_strategy() }),
        },
    ]
}

#[tokio::test]
async fn a_fargate_service_reports_the_scheduler_acting_through_every_revision() {
    let router = service();
    let case = "setup";
    create_cluster(&router, CLUSTER, case).await;
    // A strategy may only name a provider the cluster is associated with, so the cluster takes
    // the Fargate provider on before the row that places tasks through it.
    ok(
        &router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": ["FARGATE"],
            "defaultCapacityProviderStrategy": fargate_strategy(),
        }),
        case,
    )
    .await;
    let mut revisions: Vec<String> = Vec::new();
    for image in IMAGES {
        revisions.push(register_revision(&router, image, case).await);
    }

    let rows = rows();
    for row in &rows {
        let case = row.case;
        let service_name = row.service_name;
        let steady_sentence = format!("(service {service_name}) has reached a steady state.");

        let mut request = json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "taskDefinition": revisions[0],
            "desiredCount": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        });
        with_members(&mut request, (row.placement)());
        let created = ok(&router, "CreateService", request, case).await;
        // The create has placed a task but the scheduler has not acted on it yet, so there is
        // nothing on the stream: what follows is the scheduler's own work and not a constant.
        assert!(
            list(&created["service"], "events", case).is_empty(),
            "case {case:?}: a create announces no action of its own, got {created}"
        );

        // Every rollout is settled by the CLOCK, so each one is waited for by its CONDITION:
        // the entry that says the service reached the steady state that rollout was rolling
        // out. One entry per rollout, so the count is what tells one rollout's from the next.
        for (index, revision) in revisions.iter().enumerate() {
            if index > 0 {
                ok(
                    &router,
                    "UpdateService",
                    json!({
                        "cluster": CLUSTER,
                        "service": service_name,
                        "taskDefinition": revision,
                    }),
                    case,
                )
                .await;
                // "A service deployment happens when you release a software update for the
                // service": the update minted its own record, which is what the recorded
                // client polls before it reads the stream.
                let history = deployment_history(&router, service_name, case).await;
                assert_eq!(
                    history.len(),
                    index + 1,
                    "case {case:?}: expected one deployment record per release, got {history:?}"
                );
                assert_ne!(
                    string(&history[0], "status", case),
                    "PENDING",
                    "case {case:?}: the newest release has been taken on, got {history:?}"
                );
            }
            let settled = poll_until(
                case,
                &format!("rollout {} to reach its steady state", index + 1),
                || describe(&router, CLUSTER, service_name, case),
                |view| {
                    // Held on EVERY read, which is where an entry recorded out of order or an
                    // id reused between two entries shows up.
                    assert_newest_first(view, case);
                    steady_state_entries(view, service_name, case) > index
                },
            )
            .await;
            assert!(
                !list(&settled, "events", case).is_empty(),
                "case {case:?}: a service whose scheduler has acted reports its actions, got \
                 {settled}"
            );
        }

        let settled = describe(&router, CLUSTER, service_name, case).await;
        let messages = event_messages(&settled, case);
        assert_eq!(
            steady_state_entries(&settled, service_name, case),
            revisions.len(),
            "case {case:?}: expected {steady_sentence:?} once per settled rollout, got \
             {messages:?}"
        );
        assert_eq!(
            string(&settled, "taskDefinition", case).as_str(),
            revisions
                .last()
                .expect("the suite registered three revisions")
                .as_str(),
            "case {case:?}: the service ends on the revision the last update named, got \
             {settled}"
        );

        // The tasks the scheduler STARTED are named by their own entries, and the task the
        // service holds running now is among them: the entry names the task that was actually
        // placed, not a count.
        let named = started_task_ids(&settled, case);
        assert!(
            !named.is_empty(),
            "case {case:?}: expected the scheduler's account of the tasks it started, got \
             {messages:?}"
        );
        for message in messages
            .iter()
            .filter(|message| message.contains("has started"))
        {
            assert!(
                message.starts_with(&format!("(service {service_name}) has started 1 tasks: ("))
                    && message.ends_with(")."),
                "case {case:?}: expected the scheduler's own start entry, got {message:?}"
            );
        }
        let running = running_task_ids(&router, service_name, case).await;
        assert_eq!(
            running.len(),
            1,
            "case {case:?}: expected the one task the service wants, got {running:?}"
        );
        for task_id in &running {
            assert!(
                named.contains(task_id),
                "case {case:?}: expected a start entry for the running task {task_id}, got \
                 {named:?}"
            );
        }

        // Reading again reports the same stream: the history is the record's, and no read
        // appends to it or re-dates an entry a client has already seen.
        let again = describe(&router, CLUSTER, service_name, case).await;
        assert_eq!(
            event_messages(&again, case),
            messages,
            "case {case:?}: a second read reports the same stream, got {again}"
        );
        assert_newest_first(&again, case);

        // And the deployments the three releases minted are all there, each one taken on.
        let history = deployment_history(&router, service_name, case).await;
        assert_eq!(
            history.len(),
            revisions.len(),
            "case {case:?}: expected one deployment record per release, got {history:?}"
        );
        for record in &history {
            assert_ne!(
                string(record, "status", case),
                "PENDING",
                "case {case:?}: every release has been taken on, got {history:?}"
            );
        }
    }
}
