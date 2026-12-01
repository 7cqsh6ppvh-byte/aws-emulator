// SPDX-License-Identifier: CC0-1.0

//! The host PORTS a container instance holds, as capacity a placement is held to.
//!
//! One rule, asserted over a table of revisions rather than one case: `PortMapping$hostPort`
//! is "the port number on the container instance to reserve for your container", "the default
//! reserved ports are 22 for SSH, the Docker ports 2375 and 2376, and the Amazon ECS container
//! agent ports 51678-51680", and "any host port that was previously specified in a running
//! task is also reserved while the task is running. That is, after a task stops, the host port
//! is released. The current reserved ports are displayed in the `remainingResources` of
//! `DescribeContainerInstances`".
//!
//! So a task whose mapping NAMES a host port — one it declares, or the container port under a
//! static mapping — can only be placed where that port is free: an instance holding it is no
//! candidate, and the placement reports that instance short of the ports resource instead of
//! putting a second container on the same port. A mapping that asks for a port of the
//! ephemeral range instead, and a task reached at its own interface, name no port of the host
//! and are placed on that same instance all the same.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so nothing reaches into the state struct.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, identity_document, identity_document_signature,
    list, ok, poll_until, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every case of this suite places into.
const CLUSTER: &str = "hostportreservation";

/// The EC2 instance the one container instance of that cluster is registered for.
const INSTANCE_ID: &str = "i-0portreserved0001";

/// The container every revision of this suite declares, and the image it runs.
const CONTAINER: &str = "app";
/// See [`CONTAINER`].
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The container port every mapping of this suite publishes, where the case is not about
/// which port that is.
const CONTAINER_PORT: i64 = 80;

/// The host port the task this suite places FIRST holds, so every later case is weighed
/// against a host that already carries it.
const HELD_PORT: i64 = 8080;

/// A host port nothing on the instance holds. A row that expects a PLACEMENT names a port of
/// its own, because the placement it makes holds that port for every row after it.
const FREE_PORT: i64 = 9090;

/// A second such port, for the row that places under the `host` network mode.
const FREE_STATIC_PORT: i64 = 9091;

/// One of the ports the REGISTRATION reports in use: "the Amazon ECS container agent ports
/// 51678-51680" (`PortMapping$hostPort`), which no task of the host can be bound to either.
const AGENT_PORT: i64 = 51678;

/// The ports the registration of this suite's container instance reports in use: the ones
/// `PortMapping$hostPort` names as "the default reserved ports ... 22 for SSH, the Docker
/// ports 2375 and 2376, and the Amazon ECS container agent ports 51678-51680".
const REGISTERED_PORTS: [&str; 6] = ["22", "2375", "2376", "51678", "51679", "51680"];

/// The first port of the range a dynamic mapping is assigned out of: "the default ephemeral
/// port range from 49153 through 65535 (Linux) ... is used" (`PortMapping$hostPort`).
const EPHEMERAL_FIRST: i64 = 49153;

/// `Failure$reason` for a host that has no room for a resource the placement needs: the
/// structured code over that resource's own `Resource$name`, which for the ports is `PORTS`
/// ("the name of the resource, such as `CPU`, `MEMORY`, `PORTS`, `PORTS_UDP`").
const PORTS_SHORTFALL: &str = "RESOURCE:PORTS";

/// Create the cluster and register ONE container instance into it: plenty of CPU and memory,
/// so no case of this suite is refused for either, and the ports the agent holds for itself
/// ([`REGISTERED_PORTS`]). Answers the container instance's ARN.
async fn capacity(router: &MultiServiceRouter, case: &str) -> String {
    create_cluster(router, CLUSTER, case).await;
    let body = ok(
        router,
        "RegisterContainerInstance",
        json!({
            "cluster": CLUSTER,
            "instanceIdentityDocument": identity_document(INSTANCE_ID),
            "instanceIdentityDocumentSignature": identity_document_signature(),
            "totalResources": [
                { "name": "CPU", "type": "INTEGER", "integerValue": 4096 },
                { "name": "MEMORY", "type": "INTEGER", "integerValue": 8192 },
                { "name": "PORTS", "type": "STRINGSET", "stringSetValue": REGISTERED_PORTS },
            ],
        }),
        case,
    )
    .await;
    string(&body["containerInstance"], "containerInstanceArn", case)
}

/// The ARN a FAILURE about that container instance names it by: the id alone under the
/// resource type, with no cluster segment.
fn failure_arn(instance_arn: &str) -> String {
    format!(
        "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:container-instance/{}",
        instance_arn.rsplit('/').next().unwrap_or_default()
    )
}

/// Register one revision of `family` in `network_mode` whose single container publishes
/// `container_port`, with `host_port` where the case declares one and the member left out
/// where it does not.
async fn register_revision(
    router: &MultiServiceRouter,
    family: &str,
    network_mode: &str,
    container_port: i64,
    host_port: Option<i64>,
    case: &str,
) {
    let mut mapping = json!({ "containerPort": container_port, "protocol": "tcp" });
    if let Some(port) = host_port {
        mapping["hostPort"] = json!(port);
    }
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "networkMode": network_mode,
            "requiresCompatibilities": ["EC2"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": IMAGE,
                "memory": 128,
                "portMappings": [mapping],
            }],
        }),
        case,
    )
    .await;
}

/// Run one task of `family` on the cluster's own capacity, answering the whole `RunTask` body.
/// An `awsvpc` revision is given the networking such a task needs, which is what allocates the
/// interface it is reached at instead of a port of the host.
async fn run_one(
    router: &MultiServiceRouter,
    family: &str,
    network_mode: &str,
    case: &str,
) -> Value {
    let mut request = json!({
        "cluster": CLUSTER,
        "taskDefinition": family,
        "count": 1,
        "launchType": "EC2",
    });
    if network_mode == "awsvpc" {
        request["networkConfiguration"] = awsvpc_network_configuration();
    }
    ok(router, "RunTask", request, case).await
}

/// The host ports the containers of `task_arn` are bound to, as `DescribeTasks` reports them.
async fn bound_host_ports(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Vec<i64> {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    let task = list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"));
    task["containers"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|container| container["networkBindings"].as_array().into_iter().flatten())
        .filter_map(|binding| binding["hostPort"].as_i64())
        .collect()
}

/// The one task a `RunTask` body placed, asserting it reported no failure with it.
fn placed(body: &Value, case: &str) -> Value {
    assert_eq!(
        list(body, "failures", case),
        Vec::<Value>::new(),
        "case {case:?}: expected a placement with no failures, got {body}"
    );
    let tasks = list(body, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected exactly one placed task, got {body}"
    );
    tasks
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: the list holds one task"))
}

/// Place the task that HOLDS [`HELD_PORT`] on the cluster's capacity, and answer its ARN.
async fn hold_the_port(router: &MultiServiceRouter, case: &str) -> String {
    register_revision(
        router,
        "portholder",
        "bridge",
        CONTAINER_PORT,
        Some(HELD_PORT),
        case,
    )
    .await;
    let body = run_one(router, "portholder", "bridge", case).await;
    let task = placed(&body, case);
    let task_arn = string(&task, "taskArn", case);
    assert_eq!(
        bound_host_ports(router, &task_arn, case).await,
        vec![HELD_PORT],
        "case {case:?}: expected the holder to be bound to the port it declared"
    );
    task_arn
}

/// What one row of the table below expects of its placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// Nothing placed: one failure naming the host, short of its ports.
    RefusedShortOfPorts,
    /// One task, bound to exactly this host port.
    BoundTo(i64),
    /// One task, bound to a port of the ephemeral range.
    BoundInEphemeralRange,
    /// One task, bound to no port of the host at all.
    BoundToNothing,
}

/// One row: the revision a case places and what its placement must answer.
struct Row {
    case: &'static str,
    family: &'static str,
    network_mode: &'static str,
    container_port: i64,
    /// `hostPort` as the revision declares it, and `None` for a revision that leaves the
    /// member out.
    host_port: Option<i64>,
    expected: Expected,
}

/// The rows span what the rule generalises over: which port a mapping names (one a task of
/// the host holds, one the registration reported in use, one nothing holds), the two
/// spellings that name no port instead, and the three network modes a mapping is read under.
const ROWS: &[Row] = &[
    Row {
        case: "a declared port a task of the host holds",
        family: "takenport",
        network_mode: "bridge",
        container_port: CONTAINER_PORT,
        host_port: Some(HELD_PORT),
        expected: Expected::RefusedShortOfPorts,
    },
    Row {
        case: "a declared port the registration reported in use",
        family: "agentport",
        network_mode: "bridge",
        container_port: CONTAINER_PORT,
        host_port: Some(AGENT_PORT),
        expected: Expected::RefusedShortOfPorts,
    },
    Row {
        case: "a declared port nothing holds",
        family: "freeport",
        network_mode: "bridge",
        container_port: CONTAINER_PORT,
        host_port: Some(FREE_PORT),
        expected: Expected::BoundTo(FREE_PORT),
    },
    Row {
        case: "an omitted host port: an assignment out of the ephemeral range",
        family: "omittedport",
        network_mode: "bridge",
        container_port: CONTAINER_PORT,
        host_port: None,
        expected: Expected::BoundInEphemeralRange,
    },
    Row {
        case: "a zero host port: an assignment too",
        family: "zeroport",
        network_mode: "bridge",
        container_port: CONTAINER_PORT,
        host_port: Some(0),
        expected: Expected::BoundInEphemeralRange,
    },
    Row {
        case: "the host network mode, whose mapping takes the container port the host holds",
        family: "hostmodetaken",
        network_mode: "host",
        container_port: HELD_PORT,
        host_port: None,
        expected: Expected::RefusedShortOfPorts,
    },
    Row {
        case: "the host network mode, on a container port nothing holds",
        family: "hostmodefree",
        network_mode: "host",
        container_port: FREE_STATIC_PORT,
        host_port: None,
        expected: Expected::BoundTo(FREE_STATIC_PORT),
    },
    Row {
        case: "an awsvpc revision, reached at its own interface rather than a host port",
        family: "ownnetwork",
        network_mode: "awsvpc",
        container_port: HELD_PORT,
        host_port: None,
        expected: Expected::BoundToNothing,
    },
];

#[tokio::test]
async fn a_placement_is_held_to_the_host_ports_the_instance_has_left() {
    let router = crate::ecs_wire::service();
    let instance_arn = capacity(&router, "setup").await;
    hold_the_port(&router, "setup").await;

    for row in ROWS {
        let case = row.case;
        register_revision(
            &router,
            row.family,
            row.network_mode,
            row.container_port,
            row.host_port,
            case,
        )
        .await;
        let body = run_one(&router, row.family, row.network_mode, case).await;
        match row.expected {
            Expected::RefusedShortOfPorts => {
                assert_eq!(
                    list(&body, "tasks", case),
                    Vec::<Value>::new(),
                    "case {case:?}: expected no task placed on a host that holds the port, got \
                     {body}"
                );
                let failures = list(&body, "failures", case);
                assert_eq!(
                    failures.len(),
                    1,
                    "case {case:?}: expected one failure, one per candidate host, got {body}"
                );
                let failure = &failures[0];
                assert_eq!(
                    (
                        failure["arn"].as_str(),
                        failure["reason"].as_str(),
                    ),
                    (
                        Some(failure_arn(&instance_arn).as_str()),
                        Some(PORTS_SHORTFALL),
                    ),
                    "case {case:?}: expected the host reported short of its ports, got {failure}"
                );
            }
            Expected::BoundTo(port) => {
                let task = placed(&body, case);
                let task_arn = string(&task, "taskArn", case);
                let bound = bound_host_ports(&router, &task_arn, case).await;
                assert_eq!(
                    bound,
                    vec![port],
                    "case {case:?}: expected the placement bound to {port}, got {bound:?}"
                );
            }
            Expected::BoundInEphemeralRange => {
                let task = placed(&body, case);
                let task_arn = string(&task, "taskArn", case);
                let bound = bound_host_ports(&router, &task_arn, case).await;
                assert_eq!(
                    bound.len(),
                    1,
                    "case {case:?}: expected one binding, got {bound:?}"
                );
                assert!(
                    bound[0] >= EPHEMERAL_FIRST && bound[0] != HELD_PORT,
                    "case {case:?}: expected an assignment out of the ephemeral range that the \
                     host does not already hold, got {bound:?}"
                );
            }
            Expected::BoundToNothing => {
                let task = placed(&body, case);
                let task_arn = string(&task, "taskArn", case);
                let bound = bound_host_ports(&router, &task_arn, case).await;
                assert_eq!(
                    bound,
                    Vec::<i64>::new(),
                    "case {case:?}: expected a task reached at its own interface to hold no \
                     host port, got {bound:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_host_port_is_the_host_s_own_again_once_the_task_holding_it_stops() {
    let case = "the port a stopped task held";
    let router = crate::ecs_wire::service();
    capacity(&router, case).await;
    let holder = hold_the_port(&router, case).await;
    register_revision(
        &router,
        "afterstop",
        "bridge",
        CONTAINER_PORT,
        Some(HELD_PORT),
        case,
    )
    .await;

    // While the holder runs, the port is reserved: "any host port that was previously
    // specified in a running task is also reserved while the task is running".
    let refused_while_held = run_one(&router, "afterstop", "bridge", case).await;
    assert_eq!(
        list(&refused_while_held, "tasks", case),
        Vec::<Value>::new(),
        "case {case:?}: expected no placement while the holder runs, got {refused_while_held}"
    );

    // "That is, after a task stops, the host port is released." Where the holder has got to
    // is the CLOCK's, so the stop is waited for as a CONDITION.
    ok(
        &router,
        "StopTask",
        json!({ "cluster": CLUSTER, "task": holder.clone(), "reason": "making room" }),
        case,
    )
    .await;
    poll_until(
        case,
        "the task holding the port to stop",
        || async {
            let body = ok(
                &router,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": [holder.clone()] }),
                case,
            )
            .await;
            list(&body, "tasks", case)
                .into_iter()
                .next()
                .unwrap_or_else(|| panic!("case {case:?}: expected the holder back, got {body}"))
        },
        |task| task["lastStatus"] == json!("STOPPED"),
    )
    .await;

    let placed_after_stop = run_one(&router, "afterstop", "bridge", case).await;
    let task = placed(&placed_after_stop, case);
    let task_arn = string(&task, "taskArn", case);
    let bound = bound_host_ports(&router, &task_arn, case).await;
    assert_eq!(
        bound,
        vec![HELD_PORT],
        "case {case:?}: expected the released port to be bound to the new task, got {bound:?}"
    );
}

#[tokio::test]
async fn a_dynamically_assigned_port_is_reserved_exactly_like_a_declared_one() {
    let case = "a fixed mapping naming the port an assignment took";
    let router = crate::ecs_wire::service();
    let instance_arn = capacity(&router, case).await;

    // A mapping that asks for an assignment takes a port of the ephemeral range, and that
    // port is then "a host port that was previously specified in a running task", reserved
    // while the task runs however it came to be bound.
    register_revision(&router, "dynamicsibling", "bridge", CONTAINER_PORT, None, case).await;
    let sibling = run_one(&router, "dynamicsibling", "bridge", case).await;
    let task = placed(&sibling, case);
    let task_arn = string(&task, "taskArn", case);
    let assigned = bound_host_ports(&router, &task_arn, case).await;
    assert_eq!(
        assigned.len(),
        1,
        "case {case:?}: expected the sibling to hold one assigned port, got {assigned:?}"
    );
    let assigned = assigned[0];
    assert!(
        assigned >= EPHEMERAL_FIRST,
        "case {case:?}: expected an assignment out of the ephemeral range, got {assigned}"
    );

    // A task naming that port is refused on the host that holds it, the same way one naming
    // a port the revision of another task declared is.
    register_revision(
        &router,
        "fixedonassigned",
        "bridge",
        CONTAINER_PORT,
        Some(assigned),
        case,
    )
    .await;
    let body = run_one(&router, "fixedonassigned", "bridge", case).await;
    assert_eq!(
        list(&body, "tasks", case),
        Vec::<Value>::new(),
        "case {case:?}: expected no task placed on the host holding {assigned}, got {body}"
    );
    let failures = list(&body, "failures", case);
    assert_eq!(
        failures.len(),
        1,
        "case {case:?}: expected one failure, one per candidate host, got {body}"
    );
    assert_eq!(
        (failures[0]["arn"].as_str(), failures[0]["reason"].as_str()),
        (
            Some(failure_arn(&instance_arn).as_str()),
            Some(PORTS_SHORTFALL),
        ),
        "case {case:?}: expected the host reported short of its ports, got {:?}",
        failures[0]
    );
}

#[tokio::test]
async fn an_instance_reports_the_ports_it_holds_and_refuses_a_start_that_names_one() {
    let case = "a start directed at the host that holds the port";
    let router = crate::ecs_wire::service();
    let instance_arn = capacity(&router, case).await;
    hold_the_port(&router, case).await;
    register_revision(
        &router,
        "startedtaken",
        "bridge",
        CONTAINER_PORT,
        Some(HELD_PORT),
        case,
    )
    .await;

    // A placement DIRECTED at that instance is held to the same ports: `StartTask` names the
    // host itself, so the entry it cannot take is answered as a failure about that host.
    let body = ok(
        &router,
        "StartTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": "startedtaken",
            "containerInstances": [instance_arn.clone()],
        }),
        case,
    )
    .await;
    assert_eq!(
        list(&body, "tasks", case),
        Vec::<Value>::new(),
        "case {case:?}: expected no task started on a host that holds the port, got {body}"
    );
    let failures = list(&body, "failures", case);
    assert_eq!(
        failures.len(),
        1,
        "case {case:?}: expected one failure, for the one instance named, got {body}"
    );
    assert_eq!(
        (
            failures[0]["arn"].as_str(),
            failures[0]["reason"].as_str(),
        ),
        (
            Some(failure_arn(&instance_arn).as_str()),
            Some(PORTS_SHORTFALL),
        ),
        "case {case:?}: expected the host reported short of its ports, got {:?}",
        failures[0]
    );

    // And the ports it holds are published where that member's doc says they are: "the
    // current reserved ports are displayed in the `remainingResources` of
    // `DescribeContainerInstances`" — the agent's own reserved ports and the one the running
    // task took.
    let described = ok(
        &router,
        "DescribeContainerInstances",
        json!({ "cluster": CLUSTER, "containerInstances": [instance_arn.clone()] }),
        case,
    )
    .await;
    let instance = list(&described, "containerInstances", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the registration back, got {described}"));
    let mut reported: Vec<i64> = instance["remainingResources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|resource| resource["name"].as_str() == Some("PORTS"))
        .flat_map(|resource| resource["stringSetValue"].as_array().into_iter().flatten())
        .filter_map(|port| port.as_str().and_then(|port| port.parse::<i64>().ok()))
        .collect();
    reported.sort_unstable();
    let mut expected: Vec<i64> = REGISTERED_PORTS
        .iter()
        .filter_map(|port| port.parse::<i64>().ok())
        .chain([HELD_PORT])
        .collect();
    expected.sort_unstable();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the reserved ports to carry the running task's port, got \
         {instance}"
    );
}
