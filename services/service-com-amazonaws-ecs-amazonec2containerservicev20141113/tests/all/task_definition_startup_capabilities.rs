// SPDX-License-Identifier: CC0-1.0

//! The container-instance capabilities a revision requires for the way its containers START
//! and STOP, and the launch types such a revision reports — both driven end to end over the
//! shared wire harness in [`crate::ecs_wire`].
//!
//! The rules under test:
//!
//! > 1. `TaskDefinition$requiresAttributes` ("The container instance attributes required by
//! >    your task") is DERIVED from the features the stored revision declares, one
//! >    container-agent capability per feature: a container Amazon ECS PROBES (it declares a
//! >    `healthCheck`, which "require[s] version `1.17.0` or greater of the Amazon ECS
//! >    container agent") needs the container-health-check capability, and a container whose
//! >    start or stop waits on another container of the same task — `dependsOn`,
//! >    `startTimeout` ("Time duration (in seconds) to wait before giving up on resolving
//! >    dependencies for a container") or `stopTimeout`, each of which documents the same
//! >    agent floor, "at least version 1.26.0 of the container agent" — needs the
//! >    container-ordering capability together with the Docker remote-API version that
//! >    feature is served by. A capability two containers need is reported ONCE.
//! > 2. `TaskDefinition$compatibilities` ("Amazon ECS validates the task definition
//! >    parameters with those supported by the launch type") reports the capacity Amazon ECS
//! >    provisions and operates for a cluster for an `awsvpc` revision whatever the
//! >    registration pinned in `requiresCompatibilities`, which is the validation it ASKED
//! >    for rather than a parameter of the revision. The rows that span that rule's other
//! >    dimensions (every network mode, the task size, the account's own capacity providers,
//! >    task-level ephemeral storage) are in [`crate::managed_instances_compatibility`].
//!
//! The rows span what rule 1 generalises over: WHICH of the four members a container
//! declares, how many containers declare one, whether the probed container and the waiting
//! one are the same container, and whether the revision's task runs with its own elastic
//! network interface (which contributes capabilities of its own, so the derivation has to
//! deduplicate and order across both halves). Every row is read back through BOTH projections
//! of the stored revision, so a list rendered off the request rather than off the record shows
//! up as a difference between them. The capability names are spelled out here rather than
//! imported, so a wrong name in the implementation cannot make a test pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, service};

/// The Amazon ECS container-agent capabilities this suite asserts on, as the agent publishes
/// them.
const CONTAINER_HEALTH_CHECK: &str = "ecs.capability.container-health-check";
const CONTAINER_ORDERING: &str = "ecs.capability.container-ordering";
const DOCKER_1_29: &str = "com.amazonaws.ecs.capability.docker-remote-api.1.29";
const DOCKER_1_18: &str = "com.amazonaws.ecs.capability.docker-remote-api.1.18";
const TASK_ENI: &str = "ecs.capability.task-eni";

/// The launch types a revision may report, spelled out here: the members of the
/// `Compatibility` enum this suite's revisions are validated against.
const EC2: &str = "EC2";
const FARGATE: &str = "FARGATE";
const MANAGED_INSTANCES: &str = "MANAGED_INSTANCES";

/// An image every container here starts from, which needs no principal to pull: the registry
/// is not what these rules turn on.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// A legal Fargate task size, from `RegisterTaskDefinition$memory`'s documented cpu/memory
/// pairs.
const TASK_CPU: &str = "512";
const TASK_MEMORY: &str = "1024";

/// A health check a container may declare — the shape's required `command` and nothing else,
/// so what a row is about is whether the container is probed at all.
fn health_check() -> Value {
    json!({ "command": ["CMD-SHELL", "exit 0"] })
}

/// One container definition: a name, an image and a memory reservation, plus whatever `extra`
/// members the row adds.
fn container(name: &str, extra: Value) -> Value {
    let mut definition = json!({
        "name": name,
        "image": IMAGE,
        "memory": 128,
    });
    crate::ecs_wire::with_members(&mut definition, extra);
    definition
}

/// The `name` of every attribute a projection's `requiresAttributes` carries, in the order the
/// projection reports them, and the empty list when the member is ABSENT.
fn required_attributes(definition: &Value, case: &str) -> Vec<String> {
    definition["requiresAttributes"]
        .as_array()
        .map(|attributes| {
            attributes
                .iter()
                .map(|attribute| {
                    attribute["name"]
                        .as_str()
                        .unwrap_or_else(|| {
                            panic!("case {case:?}: expected a named attribute, got {attribute}")
                        })
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The launch types a projection reports, in the order it reports them.
fn compatibilities(definition: &Value, case: &str) -> Vec<String> {
    list(definition, "compatibilities", case)
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a string launch type, got {value}")
                })
                .to_string()
        })
        .collect()
}

/// Register `request` under `family` and read the revision back through
/// `DescribeTaskDefinition`, answering both projections of the same stored revision.
async fn register_and_read(
    router: &MultiServiceRouter,
    family: &str,
    mut request: Value,
    case: &str,
) -> Vec<(&'static str, Value)> {
    request["family"] = json!(family);
    let registered = ok(router, "RegisterTaskDefinition", request, case).await;
    let described = ok(
        router,
        "DescribeTaskDefinition",
        json!({ "taskDefinition": family }),
        case,
    )
    .await;
    vec![
        (
            "RegisterTaskDefinition",
            registered["taskDefinition"].clone(),
        ),
        ("DescribeTaskDefinition", described["taskDefinition"].clone()),
    ]
}

/// One row: the containers the registration declares, and the capabilities the revision must
/// require, in order.
struct Row {
    case: &'static str,
    containers: Value,
    expected: Vec<&'static str>,
}

/// The rows, over a revision whose task runs in the documented default network mode — so the
/// only capabilities in play are the ones the way its containers start and stop needs.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a container that is neither probed nor ordered",
            containers: json!([container("app", json!({}))]),
            expected: vec![],
        },
        Row {
            case: "a probed container",
            containers: json!([container("app", json!({ "healthCheck": health_check() }))]),
            expected: vec![CONTAINER_HEALTH_CHECK],
        },
        Row {
            case: "a container that starts after another",
            containers: json!([
                container(
                    "app",
                    json!({ "dependsOn": [{ "containerName": "init", "condition": "SUCCESS" }] }),
                ),
                container("init", json!({ "essential": false })),
            ]),
            expected: vec![CONTAINER_ORDERING, DOCKER_1_29],
        },
        Row {
            case: "a container that gives up on its dependencies after a wait",
            containers: json!([container("app", json!({ "startTimeout": 30 }))]),
            expected: vec![CONTAINER_ORDERING, DOCKER_1_29],
        },
        Row {
            case: "a container that is killed if it does not stop on its own",
            containers: json!([container("app", json!({ "stopTimeout": 30 }))]),
            expected: vec![CONTAINER_ORDERING, DOCKER_1_29],
        },
        Row {
            case: "one container both probed and ordered",
            containers: json!([container(
                "app",
                json!({ "healthCheck": health_check(), "stopTimeout": 30 }),
            )]),
            expected: vec![CONTAINER_HEALTH_CHECK, CONTAINER_ORDERING, DOCKER_1_29],
        },
        Row {
            case: "a probed container and another that waits for it to pass",
            containers: json!([
                container("db", json!({ "healthCheck": health_check() })),
                container(
                    "app",
                    json!({ "dependsOn": [{ "containerName": "db", "condition": "HEALTHY" }] }),
                ),
            ]),
            expected: vec![CONTAINER_HEALTH_CHECK, CONTAINER_ORDERING, DOCKER_1_29],
        },
        Row {
            case: "three containers, two of them ordered: one capability between them",
            containers: json!([
                container("app", json!({ "startTimeout": 20 })),
                container("sidecar", json!({ "stopTimeout": 20 })),
                container("plain", json!({})),
            ]),
            expected: vec![CONTAINER_ORDERING, DOCKER_1_29],
        },
    ]
}

/// RULE 1: the capabilities a revision requires follow the members its containers declare for
/// the way they start and stop, one capability per feature, deduplicated, and the same list on
/// both projections of the stored revision.
#[tokio::test]
async fn startup_capabilities_follow_the_members_the_containers_declare() {
    let router = service();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let request = json!({ "containerDefinitions": row.containers });
        for (source, definition) in
            register_and_read(&router, &format!("startcap{index}"), request, case).await
        {
            let actual = required_attributes(&definition, case);
            assert_eq!(
                actual, row.expected,
                "case {case:?}: {source} expected requiresAttributes {:?}, got {actual:?} in \
                 {definition}",
                row.expected
            );
        }
    }
}

/// RULE 1, beside the capabilities the revision as a whole needs: a task that runs with its own
/// elastic network interface requires the task-networking pair too, and the Docker remote-API
/// version the ordering feature is served by comes last, as a recorded list carries it.
#[tokio::test]
async fn the_task_networking_capabilities_are_derived_beside_them() {
    let router = service();
    let case = "an awsvpc revision with a probed container and one that waits for it";
    let expected = [
        CONTAINER_HEALTH_CHECK,
        CONTAINER_ORDERING,
        DOCKER_1_18,
        TASK_ENI,
        DOCKER_1_29,
    ];
    let request = json!({
        "networkMode": "awsvpc",
        "cpu": TASK_CPU,
        "memory": TASK_MEMORY,
        "requiresCompatibilities": [FARGATE],
        "containerDefinitions": [
            container("db", json!({ "healthCheck": health_check() })),
            container(
                "app",
                json!({ "dependsOn": [{ "containerName": "db", "condition": "HEALTHY" }] }),
            ),
        ],
    });

    for (source, definition) in register_and_read(&router, "startcapeni", request, case).await {
        let actual = required_attributes(&definition, case);
        assert_eq!(
            actual, expected,
            "case {case:?}: {source} expected requiresAttributes {expected:?}, got {actual:?} \
             in {definition}"
        );
        // RULE 2, on the same revision: the launch types it reports are what its parameters
        // support, and the pin it registered with does not withhold one of them.
        let reported = compatibilities(&definition, case);
        assert_eq!(
            reported,
            [EC2, FARGATE, MANAGED_INSTANCES],
            "case {case:?}: {source} expected the launch types the revision's parameters \
             support, got {reported:?} in {definition}"
        );
    }
}

/// RULE 2: the launch types an `awsvpc` revision reports are the same whichever launch types
/// the registration asked to be validated against — `requiresCompatibilities` is echoed back
/// unchanged beside the derived list, never subtracted from it.
#[tokio::test]
async fn the_pin_a_registration_carries_does_not_withhold_a_launch_type() {
    let router = service();

    // The rows differ along the PIN: none, each launch type an `awsvpc` revision can be
    // placed with on its own, and two of them together.
    let pins: [(&str, Option<Vec<&str>>); 5] = [
        ("pinning nothing", None),
        ("pinned to Fargate alone", Some(vec![FARGATE])),
        ("pinned to the caller's own capacity", Some(vec![EC2])),
        ("pinned to managed instances alone", Some(vec![MANAGED_INSTANCES])),
        (
            "pinned to Fargate and managed instances",
            Some(vec![FARGATE, MANAGED_INSTANCES]),
        ),
    ];

    for (index, (case, pin)) in pins.into_iter().enumerate() {
        let mut request = json!({
            "networkMode": "awsvpc",
            "cpu": TASK_CPU,
            "memory": TASK_MEMORY,
            "containerDefinitions": [container("app", json!({}))],
        });
        if let Some(asked) = pin.clone() {
            request["requiresCompatibilities"] = json!(asked);
        }
        for (source, definition) in
            register_and_read(&router, &format!("startcappin{index}"), request, case).await
        {
            let reported = compatibilities(&definition, case);
            assert_eq!(
                reported,
                [EC2, FARGATE, MANAGED_INSTANCES],
                "case {case:?}: {source} expected every launch type the revision's parameters \
                 support, got {reported:?} in {definition}"
            );
            let echoed: Vec<String> = definition["requiresCompatibilities"]
                .as_array()
                .map(|asked| {
                    asked
                        .iter()
                        .map(|value| value.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
            let wanted: Vec<String> = pin
                .clone()
                .unwrap_or_default()
                .iter()
                .map(|value| (*value).to_string())
                .collect();
            assert_eq!(
                echoed, wanted,
                "case {case:?}: {source} expected requiresCompatibilities {wanted:?}, got \
                 {echoed:?} in {definition}"
            );
        }
    }
}
