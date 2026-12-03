// SPDX-License-Identifier: CC0-1.0

//! What a task-definition registration RESOLVES, DERIVES and REFUSES about the sizes and
//! the names a revision declares, driven end to end over the shared wire harness in
//! [`crate::ecs_wire`] and read back through BOTH projections of the stored revision
//! (`RegisterTaskDefinition` and `DescribeTaskDefinition`), so a member rendered off the
//! request rather than off the record shows up as a difference between them.
//!
//! The rules under test:
//!
//! * `ContainerDefinition$essential` — "If this parameter is omitted, a container is assumed
//!   to be essential": the registration RESOLVES the default and the stored revision reports
//!   the resolved value, for every container of the list.
//! * `TaskDefinition$requiresAttributes` ("The container instance attributes required by
//!   your task") carries the Docker remote-API capability at EACH version a feature of the
//!   revision needs. The feature tabled here is the pair of `linuxParameters` members a
//!   container runtime grew together — `tmpfs` ("maps to the `--tmpfs` option to docker
//!   run") and `sharedMemorySize` ("maps to the `--shm-size` option") — which that runtime's
//!   API serves from 1.22 on, beside the version task networking needs; the other features
//!   of the same list are tabled in [`crate::task_definition_rendering`] and
//!   [`crate::task_definition_capability_attributes`].
//! * `TaskDefinition$compatibilities` ("Amazon ECS validates the task definition parameters
//!   with those supported by the launch type") withholds the external (on-premises) launch
//!   type from a revision that NAMES a port mapping: `PortMapping$name` is "the name that
//!   you use in the `serviceConnectConfiguration` and the `vpcLatticeConfigurations` of a
//!   service", the service-to-service networking those instances are not served by.
//! * the TASK-LEVEL size is what its containers ask out of: the sum of their `cpu`
//!   reservations may not cross the task's `cpu` ("the only requirement is that the total
//!   amount of CPU reserved for all containers within a task be lower than the task-level
//!   `cpu` value"), no container may be presented more `memory` than the whole task holds,
//!   and the task's own `cpu` has to be inside the range the member publishes ("Supported
//!   values are between 128 CPU units (0.125 vCPUs) and 196608 CPU units (192 vCPUs)").
//! * a volume and a port mapping are each reached BY NAME — from a container's `mountPoints`
//!   and from a service's Service Connect configuration — so each member admits only the
//!   characters its own doc names, and a registration that breaks either is refused and
//!   consumes no revision of the family.
//!
//! Every capability name, pattern and refusal sentence is spelled out here rather than
//! imported, so a wrong name or wording in the implementation cannot make a test pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, refusal, service, string};

/// The image every container here starts from: a public image that needs no principal to
/// pull, so no row derives a pull capability of its own.
const IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.27";

/// The Amazon ECS container-agent capability names this suite asserts on, as the agent
/// publishes them.
const DOCKER_1_18: &str = "com.amazonaws.ecs.capability.docker-remote-api.1.18";
const DOCKER_1_22: &str = "com.amazonaws.ecs.capability.docker-remote-api.1.22";
const TASK_ENI: &str = "ecs.capability.task-eni";
const DRIVER_SPLUNK: &str = "com.amazonaws.ecs.capability.logging-driver.splunk";

/// How Amazon ECS words the refusal of a revision whose containers reserve more CPU between
/// them than the task they belong to carries.
const CPU_SUM_OVER_TASK: &str =
    "The sum of all container 'cpu' values cannot be greater than the value of the task 'cpu'.";

/// How it words a task-level `cpu` outside the range the member publishes.
const INVALID_TASK_CPU: &str = "Invalid 'cpu' setting for task. For more information, see the \
                                Troubleshooting section of the Amazon ECS Developer Guide.";

/// How it words a volume named with a character the member does not admit.
const VOLUME_NAME_CHARACTERS: &str = "volume.name contains invalid characters.";

/// The refusal class every registration fault of this suite is reported under.
const CLIENT_EXCEPTION: &str = "ClientException";

/// How it words a port mapping named outside the pattern the member publishes, under the
/// network mode the revision's task runs in.
fn port_mapping_name_refusal(network_mode: &str) -> String {
    format!(
        "When networkMode={network_mode}, port mapping name must match the expected \
         pattern ^[a-z0-9_][a-z0-9_-]{{0,63}}$"
    )
}

/// How it words one container presented more memory than its whole task.
fn memory_over_task(container_name: &str) -> String {
    format!("The 'memory' setting for container '{container_name}' is greater than for the task.")
}

/// One container, named and sized, with `declared` merged over it.
fn container(name: &str, declared: Value) -> Value {
    let mut definition = json!({ "name": name, "image": IMAGE, "memory": 128 });
    for (member, value) in declared.as_object().into_iter().flatten() {
        definition[member.as_str()] = value.clone();
    }
    definition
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

/// The strings of a list member of one projection, an absent member reading as empty.
fn strings(definition: &Value, member: &str, case: &str) -> Vec<String> {
    list(definition, member, case)
        .iter()
        .map(|value| {
            value
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected a string in {member}, got {value}")
                })
                .to_string()
        })
        .collect()
}

/// The `name` of every attribute a projection's `requiresAttributes` carries, in order.
fn required_attributes(definition: &Value, case: &str) -> Vec<String> {
    list(definition, "requiresAttributes", case)
        .iter()
        .map(|attribute| {
            attribute["name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a named attribute, got {attribute}"))
                .to_string()
        })
        .collect()
}

/// RULE: a container that omits `essential` reads back with the resolved default, and one
/// that declares the member reads back with what it declared — container by container.
#[tokio::test]
async fn essential_is_resolved_for_every_container_that_omits_it() {
    let router = service();

    // The rows differ along what the rule generalises over: whether the member is declared
    // at all, WHICH value it is declared as, the NUMBER of containers, and which position
    // in the list omits it. Every row keeps at least one essential container, the one
    // every task has.
    let rows: Vec<(&str, Vec<Value>, Vec<bool>)> = vec![
        (
            "a single container that omits the member",
            vec![container("app", json!({}))],
            vec![true],
        ),
        (
            "a single container that declares it true",
            vec![container("app", json!({ "essential": true }))],
            vec![true],
        ),
        (
            "two containers that both omit it",
            vec![container("app", json!({})), container("sidecar", json!({}))],
            vec![true, true],
        ),
        (
            "a declared false beside an omitted one",
            vec![
                container("router", json!({ "essential": false })),
                container("app", json!({})),
            ],
            vec![false, true],
        ),
        (
            "three containers, only the middle one declaring it",
            vec![
                container("first", json!({})),
                container("middle", json!({ "essential": false })),
                container("last", json!({})),
            ],
            vec![true, false, true],
        ),
    ];

    for (index, (case, containers, expected)) in rows.iter().enumerate() {
        let request = json!({ "containerDefinitions": containers });
        let family = format!("essential{index}");
        for (source, definition) in register_and_read(&router, &family, request, case).await {
            let actual: Vec<Option<bool>> = list(&definition, "containerDefinitions", case)
                .iter()
                .map(|declared| declared["essential"].as_bool())
                .collect();
            let wanted: Vec<Option<bool>> = expected.iter().copied().map(Some).collect();
            assert_eq!(
                actual, wanted,
                "case {case:?}: {source} expected containerDefinitions[*].essential \
                 {wanted:?}, got {actual:?} in {definition}"
            );
        }
    }
}

/// RULE: the capability list carries the Docker remote-API version each feature of the
/// revision needs — the mounts a `linuxParameters` asks for need 1.22, beside the version
/// task networking and a log configuration need.
#[tokio::test]
async fn linux_parameter_mounts_require_the_docker_api_version_that_carries_them() {
    let router = service();

    struct Row {
        case: &'static str,
        network_mode: &'static str,
        containers: Vec<Value>,
        expected: Vec<&'static str>,
    }

    // The rows differ along what the rule generalises over: WHICH of the two mount members
    // is declared, whether both are, how many containers declare one, the EMPTY form of the
    // list member, a `linuxParameters` that declares neither, and the other features of the
    // same revision that contribute a version of their own — so the ORDER the list is
    // reported in is read too.
    let rows: Vec<Row> = vec![
        Row {
            case: "a container that declares no linuxParameters at all",
            network_mode: "bridge",
            containers: vec![container("app", json!({}))],
            expected: vec![],
        },
        Row {
            case: "a tmpfs mount",
            network_mode: "bridge",
            containers: vec![container(
                "app",
                json!({
                    "linuxParameters": {
                        "tmpfs": [{ "containerPath": "/run", "size": 64 }],
                    },
                }),
            )],
            expected: vec![DOCKER_1_22],
        },
        Row {
            case: "a sized /dev/shm",
            network_mode: "bridge",
            containers: vec![container(
                "app",
                json!({ "linuxParameters": { "sharedMemorySize": 64 } }),
            )],
            expected: vec![DOCKER_1_22],
        },
        Row {
            case: "both mount members ask for one version",
            network_mode: "bridge",
            containers: vec![container(
                "app",
                json!({
                    "linuxParameters": {
                        "sharedMemorySize": 128,
                        "tmpfs": [{ "containerPath": "/tmp", "size": 32 }],
                    },
                }),
            )],
            expected: vec![DOCKER_1_22],
        },
        Row {
            case: "an EMPTY tmpfs list mounts nothing",
            network_mode: "bridge",
            containers: vec![container("app", json!({ "linuxParameters": { "tmpfs": [] } }))],
            expected: vec![],
        },
        Row {
            case: "a linuxParameters that declares neither member",
            network_mode: "bridge",
            containers: vec![container(
                "app",
                json!({ "linuxParameters": { "initProcessEnabled": true } }),
            )],
            expected: vec![],
        },
        Row {
            case: "two containers mounting one each report the version once",
            network_mode: "bridge",
            containers: vec![
                container(
                    "app",
                    json!({ "linuxParameters": { "sharedMemorySize": 64 } }),
                ),
                container(
                    "sidecar",
                    json!({
                        "linuxParameters": {
                            "tmpfs": [{ "containerPath": "/run", "size": 16 }],
                        },
                    }),
                ),
            ],
            expected: vec![DOCKER_1_22],
        },
        Row {
            case: "a mount beside a log configuration, each at its own version",
            network_mode: "bridge",
            containers: vec![container(
                "app",
                json!({
                    "linuxParameters": { "sharedMemorySize": 64 },
                    "logConfiguration": { "logDriver": "splunk" },
                }),
            )],
            expected: vec![DOCKER_1_22, DOCKER_1_18, DRIVER_SPLUNK],
        },
        Row {
            case: "a mount on a revision whose task has its own network interface",
            network_mode: "awsvpc",
            containers: vec![container(
                "app",
                json!({
                    "linuxParameters": {
                        "tmpfs": [{ "containerPath": "/run", "size": 64 }],
                    },
                }),
            )],
            expected: vec![DOCKER_1_22, DOCKER_1_18, TASK_ENI],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let request = json!({
            "networkMode": row.network_mode,
            "containerDefinitions": row.containers,
        });
        let family = format!("mountcap{index}");
        for (source, definition) in register_and_read(&router, &family, request, case).await {
            let actual = required_attributes(&definition, case);
            assert_eq!(
                actual, row.expected,
                "case {case:?}: {source} expected requiresAttributes {:?}, got {actual:?} \
                 in {definition}",
                row.expected
            );
            if row.expected.is_empty() {
                // "Absent" and "empty" are different answers: a revision that requires
                // nothing carries no member at all.
                assert!(
                    definition.get("requiresAttributes").is_none(),
                    "case {case:?}: {source} expected requiresAttributes to stay absent, \
                     got {definition}"
                );
            }
        }
    }
}

/// RULE: a revision that NAMES a port mapping is not validated against the external
/// launch type; one whose mappings carry no name still is.
#[tokio::test]
async fn a_named_port_mapping_withholds_the_external_launch_type() {
    let router = service();

    struct Row {
        case: &'static str,
        request: Value,
        expected: Vec<&'static str>,
    }

    // The rows differ along what the rule generalises over: whether a mapping is named at
    // all, WHICH container of the list names one, which of a container's mappings carries
    // the name, and the network mode the revision runs in — including `awsvpc`, which rules
    // the external launch type out on its own, so a named mapping changes nothing there.
    let rows: Vec<Row> = vec![
        Row {
            case: "a bridge revision whose mapping carries no name",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container("app", json!({ "portMappings": [{ "containerPort": 80 }] })),
                ],
            }),
            expected: vec!["EXTERNAL", "EC2"],
        },
        Row {
            case: "a bridge revision whose mapping is named",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "web" }] }),
                    ),
                ],
            }),
            expected: vec!["EC2"],
        },
        Row {
            case: "a host revision whose mapping is named",
            request: json!({
                "networkMode": "host",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 8080, "name": "api" }] }),
                    ),
                ],
            }),
            expected: vec!["EC2"],
        },
        Row {
            case: "the SECOND container of a bridge revision names one",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container("app", json!({ "portMappings": [{ "containerPort": 80 }] })),
                    container(
                        "sidecar",
                        json!({ "portMappings": [{ "containerPort": 9000, "name": "grpc" }] }),
                    ),
                ],
            }),
            expected: vec!["EC2"],
        },
        Row {
            case: "one of two mappings of the same container is named",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "portMappings": [
                                { "containerPort": 80 },
                                { "containerPort": 443, "name": "tls" },
                            ],
                        }),
                    ),
                ],
            }),
            expected: vec!["EC2"],
        },
        Row {
            case: "a revision with no port mapping at all",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [container("app", json!({}))],
            }),
            expected: vec!["EXTERNAL", "EC2"],
        },
        Row {
            case: "an awsvpc revision at a task size, whose mapping is named",
            request: json!({
                "networkMode": "awsvpc",
                "cpu": "512",
                "memory": "1024",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "web" }] }),
                    ),
                ],
            }),
            expected: vec!["EC2", "FARGATE", "MANAGED_INSTANCES"],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let family = format!("namedport{index}");
        for (source, definition) in
            register_and_read(&router, &family, row.request.clone(), case).await
        {
            let actual = strings(&definition, "compatibilities", case);
            assert_eq!(
                actual, row.expected,
                "case {case:?}: {source} expected compatibilities {:?}, got {actual:?} in \
                 {definition}",
                row.expected
            );
        }
    }
}

/// One row of the task-size table: the registration, and the refusal it earns — `None` for
/// a registration the size admits.
struct SizeRow {
    case: &'static str,
    request: Value,
    refusal: Option<String>,
}

/// RULE: a task's own `cpu` and `memory` are the size its containers ask out of, and the
/// `cpu` itself has to be inside the published range.
#[tokio::test]
async fn a_task_size_bounds_what_its_containers_ask_of_it() {
    let router = service();

    // The rows differ along what the rule generalises over: WHICH resource is crossed, by
    // how many containers, whether the task declares the size at all, the SPELLING of the
    // size (CPU units and vCPUs, MiB and GB), the exactly-equal case, and each published
    // bound of the `cpu` range with one value past it.
    let rows: Vec<SizeRow> = vec![
        SizeRow {
            case: "two containers reserving exactly the task's cpu",
            request: json!({
                "cpu": "256",
                "memory": "512",
                "containerDefinitions": [
                    container("app", json!({ "cpu": 128 })),
                    container("sidecar", json!({ "cpu": 128 })),
                ],
            }),
            refusal: None,
        },
        SizeRow {
            case: "two containers reserving more cpu than the task",
            request: json!({
                "cpu": "256",
                "memory": "512",
                "containerDefinitions": [
                    container("app", json!({ "cpu": 128 })),
                    container("sidecar", json!({ "cpu": 256 })),
                ],
            }),
            refusal: Some(CPU_SUM_OVER_TASK.to_string()),
        },
        SizeRow {
            case: "one container reserving more cpu than the task",
            request: json!({
                "cpu": "256",
                "memory": "512",
                "containerDefinitions": [container("app", json!({ "cpu": 512 }))],
            }),
            refusal: Some(CPU_SUM_OVER_TASK.to_string()),
        },
        SizeRow {
            case: "a task cpu spelled in vCPUs, reserved to the unit",
            request: json!({
                "cpu": "1 vCPU",
                "memory": "2048",
                "containerDefinitions": [container("app", json!({ "cpu": 1024 }))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a task cpu spelled in vCPUs, reserved past it",
            request: json!({
                "cpu": "1 vCPU",
                "memory": "2048",
                "containerDefinitions": [container("app", json!({ "cpu": 1025 }))],
            }),
            refusal: Some(CPU_SUM_OVER_TASK.to_string()),
        },
        SizeRow {
            case: "a revision that declares no task size at all",
            request: json!({
                "containerDefinitions": [container("app", json!({ "cpu": 4096, "memory": 8192 }))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a container presented exactly the task's memory",
            request: json!({
                "memory": "512",
                "containerDefinitions": [container("app", json!({ "memory": 512 }))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a container presented more memory than the task",
            request: json!({
                "memory": "512",
                "containerDefinitions": [container("app", json!({ "memory": 1024 }))],
            }),
            refusal: Some(memory_over_task("app")),
        },
        SizeRow {
            case: "the SECOND container is the one presented too much memory",
            request: json!({
                "memory": "512",
                "containerDefinitions": [
                    container("app", json!({ "memory": 256 })),
                    container("sidecar", json!({ "memory": 768 })),
                ],
            }),
            refusal: Some(memory_over_task("sidecar")),
        },
        SizeRow {
            case: "two containers whose memory sums past a task that presents each of them theirs",
            request: json!({
                "memory": "512",
                "containerDefinitions": [
                    container("app", json!({ "memory": 512 })),
                    container("sidecar", json!({ "memory": 512 })),
                ],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a task memory spelled in GB, presented to the MiB",
            request: json!({
                "memory": "1GB",
                "containerDefinitions": [container("app", json!({ "memory": 1024 }))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a task memory spelled in GB, presented past it",
            request: json!({
                "memory": "1GB",
                "containerDefinitions": [container("app", json!({ "memory": 1025 }))],
            }),
            refusal: Some(memory_over_task("app")),
        },
        // The published bounds of the task `cpu` range, and one value past each of them.
        SizeRow {
            case: "a task cpu at the published minimum",
            request: json!({
                "cpu": "128",
                "memory": "512",
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a task cpu one unit below the published minimum",
            request: json!({
                "cpu": "127",
                "memory": "512",
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(INVALID_TASK_CPU.to_string()),
        },
        SizeRow {
            case: "a task cpu at the published maximum",
            request: json!({
                "cpu": "196608",
                "memory": "512",
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a task cpu one unit past the published maximum",
            request: json!({
                "cpu": "196609",
                "memory": "512",
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(INVALID_TASK_CPU.to_string()),
        },
        SizeRow {
            case: "a task cpu of no units at all",
            request: json!({
                "cpu": "0",
                "memory": "512",
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(INVALID_TASK_CPU.to_string()),
        },
    ];

    weigh(&router, "size", &rows).await;
}

/// RULE: a volume and a port mapping each admit only the names their own member documents,
/// and a registration that breaks either is refused.
#[tokio::test]
async fn a_volume_and_a_port_mapping_admit_only_the_names_their_members_document() {
    let router = service();

    // A name of each published length bound: `Volume$name` allows "up to 255 letters
    // (uppercase and lowercase), numbers, underscores, and hyphens", and
    // `PortMapping$name` "up to 64 characters".
    let longest_volume = "v".repeat(255);
    let past_volume = "v".repeat(256);
    let longest_mapping = "p".repeat(64);
    let past_mapping = "p".repeat(65);

    // The rows differ along what the rule generalises over: WHICH member is named, which
    // character class the name is drawn from, WHERE the offending character sits (the first
    // one for the hyphen a port-mapping name may not open with), the length bound with one
    // character past it, and — for the port mapping — the network mode the refusal is
    // worded with.
    let rows: Vec<SizeRow> = vec![
        SizeRow {
            case: "a volume named in the characters the member admits",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": "Data_store-1" }],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a volume named at the published length",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": longest_volume }],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a volume named one character past the published length",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": past_volume }],
            }),
            refusal: Some(VOLUME_NAME_CHARACTERS.to_string()),
        },
        SizeRow {
            case: "a volume name carrying a path separator",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": "data/store" }],
            }),
            refusal: Some(VOLUME_NAME_CHARACTERS.to_string()),
        },
        SizeRow {
            case: "a volume name carrying a space",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": "data store" }],
            }),
            refusal: Some(VOLUME_NAME_CHARACTERS.to_string()),
        },
        SizeRow {
            case: "the SECOND volume of the list is the misnamed one",
            request: json!({
                "containerDefinitions": [container("app", json!({}))],
                "volumes": [{ "name": "data" }, { "name": "logs!" }],
            }),
            refusal: Some(VOLUME_NAME_CHARACTERS.to_string()),
        },
        SizeRow {
            case: "a port mapping named in the characters the member admits",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "web_1-a" }] }),
                    ),
                ],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a port mapping name opening on a digit",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "8080web" }] }),
                    ),
                ],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a port mapping name at the published length",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "portMappings": [
                                { "containerPort": 80, "name": longest_mapping },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: None,
        },
        SizeRow {
            case: "a port mapping name one character past the published length",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "portMappings": [{ "containerPort": 80, "name": past_mapping }],
                        }),
                    ),
                ],
            }),
            refusal: Some(port_mapping_name_refusal("bridge")),
        },
        SizeRow {
            case: "a port mapping name opening on the hyphen the member forbids",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "-web" }] }),
                    ),
                ],
            }),
            refusal: Some(port_mapping_name_refusal("bridge")),
        },
        SizeRow {
            case: "a port mapping name carrying an uppercase letter",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "Web" }] }),
                    ),
                ],
            }),
            refusal: Some(port_mapping_name_refusal("bridge")),
        },
        SizeRow {
            case: "a misnamed port mapping under the host network mode",
            request: json!({
                "networkMode": "host",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "-web" }] }),
                    ),
                ],
            }),
            refusal: Some(port_mapping_name_refusal("host")),
        },
        SizeRow {
            case: "a misnamed port mapping on a revision that names no network mode",
            request: json!({
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "web.1" }] }),
                    ),
                ],
            }),
            // "If no network mode is specified, the default is `bridge`", which is the mode
            // the task runs in and so the one the refusal is worded with.
            refusal: Some(port_mapping_name_refusal("bridge")),
        },
        SizeRow {
            case: "the SECOND container carries the misnamed mapping",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container(
                        "app",
                        json!({ "portMappings": [{ "containerPort": 80, "name": "web" }] }),
                    ),
                    container(
                        "sidecar",
                        json!({ "portMappings": [{ "containerPort": 90, "name": "-grpc" }] }),
                    ),
                ],
            }),
            refusal: Some(port_mapping_name_refusal("bridge")),
        },
    ];

    weigh(&router, "name", &rows).await;
}

/// Weigh every row of a refusal table: an accepted row stores the revision it registered,
/// and a refused row answers the modelled client refusal with the sentence it names and
/// consumes NO revision of its family — the next registration that family accepts is its
/// revision 1.
async fn weigh(router: &MultiServiceRouter, prefix: &str, rows: &[SizeRow]) {
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let family = format!("{prefix}{index}");
        let mut request = row.request.clone();
        request["family"] = json!(family);
        match &row.refusal {
            None => {
                let registered = ok(router, "RegisterTaskDefinition", request, case).await;
                let revision = registered["taskDefinition"]["revision"].as_i64();
                assert_eq!(
                    revision,
                    Some(1),
                    "case {case:?}: expected the family's first revision, got {registered}"
                );
            }
            Some(expected) => {
                let (code, message) =
                    refusal(router, "RegisterTaskDefinition", request, case).await;
                assert_eq!(
                    code, CLIENT_EXCEPTION,
                    "case {case:?}: expected the modelled client refusal, got {code:?} with \
                     {message:?}"
                );
                assert_eq!(
                    &message, expected,
                    "case {case:?}: expected the refusal {expected:?}, got {message:?}"
                );
                // Nothing was stored for the family the refused registration named, so the
                // first registration it accepts is revision 1.
                let accepted = ok(
                    router,
                    "RegisterTaskDefinition",
                    json!({
                        "family": family,
                        "containerDefinitions": [container("app", json!({}))],
                    }),
                    case,
                )
                .await;
                let arn = string(&accepted["taskDefinition"], "taskDefinitionArn", case);
                assert!(
                    arn.ends_with(&format!("/{family}:1")),
                    "case {case:?}: a refused registration consumes no revision, so the \
                     first accepted one is revision 1 of {family}, got {arn:?}"
                );
            }
        }
    }
}
