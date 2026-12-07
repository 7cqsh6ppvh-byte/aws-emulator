// SPDX-License-Identifier: CC0-1.0

//! What a task-definition registration REFUSES about the container definitions it carries,
//! and the revision such a refusal leaves the family with — driven end to end over the
//! shared wire harness in [`crate::ecs_wire`].
//!
//! The rules under test, each stated by the member it is about:
//!
//! * `LogConfiguration$options` documents the `awslogs` driver's `awslogs-stream-prefix` as
//!   "Required: Yes, when using Fargate. Optional when using EC2", so a registration that
//!   REQUIRES Fargate and configures that driver has to carry the option.
//! * `VolumeFrom$sourceContainer` is "the name of another container within the same task
//!   definition to mount volumes from" and `MountPoint$sourceVolume` names one of the
//!   `volumes` the same registration declares, so each reference has to resolve inside the
//!   registration itself.
//! * `ContainerDefinition$name` admits "up to 255 letters (uppercase and lowercase),
//!   numbers, underscores, and hyphens".
//! * `ContainerDefinition$links` "is only supported if the network mode of a task definition
//!   is `bridge`".
//! * `ContainerDefinition$essential`: "All tasks must have at least one essential
//!   container", read with the default the member documents for a container that omits it.
//! * every numeric member of `HealthCheck` publishes its own range — `interval` "between 5
//!   and 300 seconds", `timeout` "between 2 and 60 seconds", `retries` "between 1 and 10
//!   retries", `startPeriod` "between 0 and 300 seconds".
//! * `InferenceAccelerator` is deprecated in the model as "This feature is no longer
//!   available", so the `inferenceAccelerators` field is refused.
//!
//! And, for every refused row: the refusal consumes NO revision of the family it named, so
//! `ListTaskDefinitions` enumerates nothing for that family and the next registration it
//! accepts is revision 1 with an ARN ending `:1`.
//!
//! Every refusal sentence is spelled out here rather than imported, so a wrong wording in
//! the implementation cannot make a test pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{list, ok, refusal, service, string};

/// The image every container here starts from: a public image that needs no principal to
/// pull, so no row is refused for the pull a Fargate task could not make.
const IMAGE: &str = "public.ecr.aws/docker/library/nginx:1.27";

/// The refusal class every registration fault of this suite is reported under.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The execution role a Fargate row names, so a row about the `awslogs` OPTIONS is not
/// refused for the role that driver's calls are made as instead. A form only: the member
/// takes "the short name or full Amazon Resource Name (ARN) of the IAM role".
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/ecsTaskExecutionRole";

/// One Fargate task size the published catalog holds, as the two task-level members spell it.
const FARGATE_CPU: &str = "256";
/// See [`FARGATE_CPU`].
const FARGATE_MEMORY: &str = "512";

/// How Amazon ECS words the refusal of a Fargate revision whose `awslogs` configuration
/// leaves out an option that launch type needs.
fn fargate_log_option_required(option: &str) -> String {
    format!(
        "Fargate requires log configuration options to include {option} to support log \
         driver awslogs."
    )
}

/// How it words a `volumesFrom` naming a container the registration does not describe.
fn unknown_volumes_from_container(name: &str) -> String {
    format!("Invalid 'volumesFrom' setting. Unknown container: '{name}'.")
}

/// How it words a `mountPoints` entry naming a volume the registration does not declare.
fn unknown_mount_point_volume(name: &str) -> String {
    format!("Unknown volume '{name}'.")
}

/// How it words a container named with a character the member does not admit.
const CONTAINER_NAME_CHARACTERS: &str = "Container.name contains invalid characters.";

/// How it words a revision no container of which is essential.
const NO_ESSENTIAL_CONTAINER: &str = "Task definition doesn't have any essential container.";

/// How it words a `links` on a revision whose task runs in any mode but `bridge`.
fn links_unsupported(network_mode: &str) -> String {
    format!("Links are not supported when networkMode={network_mode}.")
}

/// How it words a `healthCheck` member below the smallest value that member publishes.
fn health_check_below_minimum(member: &str, minimum: i64, container_name: &str) -> String {
    format!(
        "Health check {member} must be greater than or equal to the minimum allowed value \
         {minimum} for container '{container_name}'"
    )
}

/// How it words one above the largest value that member publishes.
fn health_check_above_maximum(member: &str, maximum: i64, container_name: &str) -> String {
    format!(
        "Health check {member} must be less than or equal to the maximum allowed value \
         {maximum} for container '{container_name}'"
    )
}

/// How it words a field naming a feature the API no longer provides.
fn unsupported_field(field: &str) -> String {
    format!("Unsupported field '{field}'.")
}

/// One container, named and sized, with `declared` merged over it.
fn container(name: &str, declared: Value) -> Value {
    let mut definition = json!({ "name": name, "image": IMAGE, "memory": 128 });
    for (member, value) in declared.as_object().into_iter().flatten() {
        definition[member.as_str()] = value.clone();
    }
    definition
}

/// A health check that runs `command` with `declared` merged over it, so a row names only the
/// member it is about.
fn health_check(declared: Value) -> Value {
    let mut check = json!({ "command": ["CMD-SHELL", "exit 0"] });
    for (member, value) in declared.as_object().into_iter().flatten() {
        check[member.as_str()] = value.clone();
    }
    check
}

/// A registration that REQUIRES Fargate, carrying the task size and the network mode that
/// launch type needs, with `containers` as its container list.
fn fargate_request(containers: Vec<Value>) -> Value {
    json!({
        "requiresCompatibilities": ["FARGATE"],
        "networkMode": "awsvpc",
        "cpu": FARGATE_CPU,
        "memory": FARGATE_MEMORY,
        "executionRoleArn": EXECUTION_ROLE,
        "containerDefinitions": containers,
    })
}

/// One row: the case it names, the registration it sends, and the sentence Amazon ECS refuses
/// it with — `None` for a row that is ACCEPTED, which is what keeps each rule's boundary
/// under test rather than only its refusal.
struct Row {
    case: &'static str,
    request: Value,
    refusal: Option<String>,
}

/// Weigh every row of a table: an accepted row stores revision 1 of the family it named, and
/// a refused row answers the modelled client refusal with the sentence it names, enumerates
/// NOTHING for that family, and leaves the next registration the family accepts as its
/// revision 1.
async fn weigh(router: &MultiServiceRouter, prefix: &str, rows: &[Row]) {
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let family = format!("{prefix}{index:02}");
        let mut request = row.request.clone();
        request["family"] = json!(family);
        match &row.refusal {
            None => {
                let registered = ok(router, "RegisterTaskDefinition", request, case).await;
                let arn = string(&registered["taskDefinition"], "taskDefinitionArn", case);
                assert!(
                    arn.ends_with(&format!("/{family}:1")),
                    "case {case:?}: expected the family's first revision, got {arn:?}"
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
                // A family every registration of which was refused has no revision at all.
                let listed = ok(
                    router,
                    "ListTaskDefinitions",
                    json!({ "familyPrefix": family }),
                    case,
                )
                .await;
                let arns = list(&listed, "taskDefinitionArns", case);
                assert!(
                    arns.is_empty(),
                    "case {case:?}: a refused registration records no revision, so \
                     {family} has none to enumerate, got {arns:?}"
                );
                // And the first registration the family DOES accept is its revision 1.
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
                let revision = accepted["taskDefinition"]["revision"].as_i64();
                assert_eq!(
                    revision,
                    Some(1),
                    "case {case:?}: expected revision 1, got {accepted}"
                );
            }
        }
    }
}

/// RULE: a registration that requires Fargate and configures the `awslogs` driver has to
/// carry that driver's stream-prefix option; one that requires any other launch type, and one
/// that configures any other driver, does not.
#[tokio::test]
async fn a_fargate_awslogs_configuration_needs_its_stream_prefix() {
    let router = service();
    let option = "awslogs-stream-prefix";
    let group = json!({ "awslogs-group": "/ecs/app" });

    // The rows differ along what the rule generalises over: whether the options carry the
    // prefix, the FORM a missing one takes (no options at all, the option left out, blank
    // text), the DRIVER configured, the launch type required, and which container of the list
    // carries the configuration.
    let rows: Vec<Row> = vec![
        Row {
            case: "the prefix the driver needs",
            request: fargate_request(vec![container(
                "app",
                json!({
                    "logConfiguration": {
                        "logDriver": "awslogs",
                        "options": { "awslogs-group": "/ecs/app", "awslogs-stream-prefix": "ecs" },
                    },
                }),
            )]),
            refusal: None,
        },
        Row {
            case: "the option left out of the options it does carry",
            request: fargate_request(vec![container(
                "app",
                json!({ "logConfiguration": { "logDriver": "awslogs", "options": group } }),
            )]),
            refusal: Some(fargate_log_option_required(option)),
        },
        Row {
            case: "a configuration carrying no options at all",
            request: fargate_request(vec![container(
                "app",
                json!({ "logConfiguration": { "logDriver": "awslogs" } }),
            )]),
            refusal: Some(fargate_log_option_required(option)),
        },
        Row {
            case: "an empty options map",
            request: fargate_request(vec![container(
                "app",
                json!({ "logConfiguration": { "logDriver": "awslogs", "options": {} } }),
            )]),
            refusal: Some(fargate_log_option_required(option)),
        },
        Row {
            case: "the option carrying blank text names no prefix",
            request: fargate_request(vec![container(
                "app",
                json!({
                    "logConfiguration": {
                        "logDriver": "awslogs",
                        "options": { "awslogs-stream-prefix": "   " },
                    },
                }),
            )]),
            refusal: Some(fargate_log_option_required(option)),
        },
        Row {
            case: "another driver's options are not this rule's",
            request: fargate_request(vec![container(
                "app",
                json!({
                    "logConfiguration": {
                        "logDriver": "splunk",
                        "options": { "splunk-url": "https://splunk.example", "splunk-token": "t" },
                    },
                }),
            )]),
            refusal: None,
        },
        Row {
            case: "a container that configures no logging at all",
            request: fargate_request(vec![container("app", json!({}))]),
            refusal: None,
        },
        Row {
            case: "the same configuration on a revision that requires no launch type",
            request: json!({
                "containerDefinitions": [container(
                    "app",
                    json!({
                        "logConfiguration": {
                            "logDriver": "awslogs",
                            "options": { "awslogs-group": "/ecs/app" },
                        },
                    }),
                )],
            }),
            refusal: None,
        },
        Row {
            case: "the same configuration on a revision that requires EC2",
            request: json!({
                "requiresCompatibilities": ["EC2"],
                "containerDefinitions": [container(
                    "app",
                    json!({
                        "logConfiguration": {
                            "logDriver": "awslogs",
                            "options": { "awslogs-group": "/ecs/app" },
                        },
                    }),
                )],
            }),
            refusal: None,
        },
        Row {
            case: "the SECOND container of a Fargate revision leaves it out",
            request: fargate_request(vec![
                container(
                    "app",
                    json!({
                        "logConfiguration": {
                            "logDriver": "awslogs",
                            "options": {
                                "awslogs-group": "/ecs/app",
                                "awslogs-stream-prefix": "ecs",
                            },
                        },
                    }),
                ),
                container(
                    "sidecar",
                    json!({
                        "logConfiguration": {
                            "logDriver": "awslogs",
                            "options": { "awslogs-group": "/ecs/app" },
                        },
                    }),
                ),
            ]),
            refusal: Some(fargate_log_option_required(option)),
        },
    ];

    weigh(&router, "awslogs", &rows).await;
}

/// RULE: a reference one container makes to another container, or to a volume, resolves
/// against the registration's OWN lists — a name neither list carries is refused.
#[tokio::test]
async fn a_container_reference_resolves_inside_the_registration() {
    let router = service();

    // The rows differ along what the rule generalises over: WHICH member carries the
    // reference, whether the thing it names is declared, the ORDER the two are declared in,
    // the case of the name, the number of entries, and the absent form of the reference.
    let rows: Vec<Row> = vec![
        Row {
            case: "a volumesFrom naming a container declared after it",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({ "volumesFrom": [{ "sourceContainer": "data" }] })),
                    container("data", json!({})),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "a volumesFrom naming a container declared before it",
            request: json!({
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "volumesFrom": [{ "sourceContainer": "data" }] })),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "a volumesFrom naming a container the list does not describe",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({ "volumesFrom": [{ "sourceContainer": "ghost" }] })),
                ],
            }),
            refusal: Some(unknown_volumes_from_container("ghost")),
        },
        Row {
            case: "a volumesFrom differing from the declared name only in case",
            request: json!({
                "containerDefinitions": [
                    container("Data", json!({})),
                    container("app", json!({ "volumesFrom": [{ "sourceContainer": "data" }] })),
                ],
            }),
            refusal: Some(unknown_volumes_from_container("data")),
        },
        Row {
            case: "the SECOND volumesFrom entry names the unknown container",
            request: json!({
                "containerDefinitions": [
                    container("data", json!({})),
                    container(
                        "app",
                        json!({
                            "volumesFrom": [
                                { "sourceContainer": "data" },
                                { "sourceContainer": "cache" },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: Some(unknown_volumes_from_container("cache")),
        },
        Row {
            case: "a volumesFrom entry naming no container at all",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({ "volumesFrom": [{ "readOnly": true }] })),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "a mountPoints entry naming a volume the registration declares",
            request: json!({
                "volumes": [{ "name": "state" }],
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "mountPoints": [
                                { "sourceVolume": "state", "containerPath": "/data" },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "a mountPoints entry on a registration that declares no volumes",
            request: json!({
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "mountPoints": [
                                { "sourceVolume": "undeclared", "containerPath": "/data" },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: Some(unknown_mount_point_volume("undeclared")),
        },
        Row {
            case: "a mountPoints entry naming another volume than the declared one",
            request: json!({
                "volumes": [{ "name": "scratch" }],
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "mountPoints": [
                                { "sourceVolume": "state", "containerPath": "/data" },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: Some(unknown_mount_point_volume("state")),
        },
        Row {
            case: "the SECOND container carries the unresolvable mount point",
            request: json!({
                "volumes": [{ "name": "state" }],
                "containerDefinitions": [
                    container(
                        "app",
                        json!({
                            "mountPoints": [
                                { "sourceVolume": "state", "containerPath": "/data" },
                            ],
                        }),
                    ),
                    container(
                        "sidecar",
                        json!({
                            "mountPoints": [
                                { "sourceVolume": "logs", "containerPath": "/logs" },
                            ],
                        }),
                    ),
                ],
            }),
            refusal: Some(unknown_mount_point_volume("logs")),
        },
    ];

    weigh(&router, "refs", &rows).await;
}

/// RULE: a container is named with the characters and the length its member admits, and
/// nothing else.
#[tokio::test]
async fn a_container_is_named_with_what_its_member_admits() {
    let router = service();
    // "Up to 255 letters (uppercase and lowercase), numbers, underscores, and hyphens are
    // allowed" (`ContainerDefinition$name`) — the published length and one character past it.
    let longest = "a".repeat(255);
    let past = "a".repeat(256);

    let rows: Vec<Row> = vec![
        Row {
            case: "letters, digits, an underscore and a hyphen",
            request: json!({
                "containerDefinitions": [container("App_1-web", json!({}))],
            }),
            refusal: None,
        },
        Row {
            case: "the longest name the member admits",
            request: json!({ "containerDefinitions": [container(&longest, json!({}))] }),
            refusal: None,
        },
        Row {
            case: "one character past that length",
            request: json!({ "containerDefinitions": [container(&past, json!({}))] }),
            refusal: Some(CONTAINER_NAME_CHARACTERS.to_string()),
        },
        Row {
            case: "a name carrying a full stop",
            request: json!({ "containerDefinitions": [container("app.1", json!({}))] }),
            refusal: Some(CONTAINER_NAME_CHARACTERS.to_string()),
        },
        Row {
            case: "a name carrying a space",
            request: json!({ "containerDefinitions": [container("my app", json!({}))] }),
            refusal: Some(CONTAINER_NAME_CHARACTERS.to_string()),
        },
        Row {
            case: "a name carrying a character outside ASCII",
            request: json!({ "containerDefinitions": [container("café", json!({}))] }),
            refusal: Some(CONTAINER_NAME_CHARACTERS.to_string()),
        },
        Row {
            case: "the SECOND container is the misnamed one",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({})),
                    container("side/car", json!({})),
                ],
            }),
            refusal: Some(CONTAINER_NAME_CHARACTERS.to_string()),
        },
    ];

    weigh(&router, "cname", &rows).await;
}

/// RULE: a task definition needs at least one container its task cannot live without, read
/// with the default a container that omits the member carries.
#[tokio::test]
async fn a_task_definition_needs_an_essential_container() {
    let router = service();

    // The rows differ along what the rule generalises over: whether the member is declared,
    // WHICH value it is declared as, the number of containers, and which of them is the
    // essential one.
    let rows: Vec<Row> = vec![
        Row {
            case: "a single container that omits the member",
            request: json!({ "containerDefinitions": [container("app", json!({}))] }),
            refusal: None,
        },
        Row {
            case: "a single container marked essential",
            request: json!({
                "containerDefinitions": [container("app", json!({ "essential": true }))],
            }),
            refusal: None,
        },
        Row {
            case: "a single container marked dispensable",
            request: json!({
                "containerDefinitions": [container("app", json!({ "essential": false }))],
            }),
            refusal: Some(NO_ESSENTIAL_CONTAINER.to_string()),
        },
        Row {
            case: "two containers, both marked dispensable",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({ "essential": false })),
                    container("sidecar", json!({ "essential": false })),
                ],
            }),
            refusal: Some(NO_ESSENTIAL_CONTAINER.to_string()),
        },
        Row {
            case: "the LAST of three containers is the essential one",
            request: json!({
                "containerDefinitions": [
                    container("first", json!({ "essential": false })),
                    container("middle", json!({ "essential": false })),
                    container("last", json!({ "essential": true })),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "a container that omits the member beside one that declines it",
            request: json!({
                "containerDefinitions": [
                    container("router", json!({ "essential": false })),
                    container("app", json!({})),
                ],
            }),
            refusal: None,
        },
    ];

    weigh(&router, "essent", &rows).await;
}

/// RULE: `links` is supported only under the `bridge` network mode, and the refusal names the
/// mode the revision's task would run in.
#[tokio::test]
async fn links_are_supported_only_on_the_bridge_network() {
    let router = service();

    let rows: Vec<Row> = vec![
        Row {
            case: "links under the bridge mode",
            request: json!({
                "networkMode": "bridge",
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "links": ["data"] })),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "links on a revision that names no network mode at all",
            request: json!({
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "links": ["data:db"] })),
                ],
            }),
            refusal: None,
        },
        Row {
            case: "links under awsvpc",
            request: json!({
                "networkMode": "awsvpc",
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "links": ["data"] })),
                ],
            }),
            refusal: Some(links_unsupported("awsvpc")),
        },
        Row {
            case: "links under host",
            request: json!({
                "networkMode": "host",
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "links": ["data"] })),
                ],
            }),
            refusal: Some(links_unsupported("host")),
        },
        Row {
            case: "links under none",
            request: json!({
                "networkMode": "none",
                "containerDefinitions": [
                    container("data", json!({})),
                    container("app", json!({ "links": ["data"] })),
                ],
            }),
            refusal: Some(links_unsupported("none")),
        },
        Row {
            case: "an EMPTY links list links nothing",
            request: json!({
                "networkMode": "awsvpc",
                "containerDefinitions": [container("app", json!({ "links": [] }))],
            }),
            refusal: None,
        },
        Row {
            case: "the SECOND container carries the links",
            request: json!({
                "networkMode": "awsvpc",
                "containerDefinitions": [
                    container("app", json!({})),
                    container("sidecar", json!({ "links": ["app"] })),
                ],
            }),
            refusal: Some(links_unsupported("awsvpc")),
        },
    ];

    weigh(&router, "links", &rows).await;
}

/// RULE: every number a `healthCheck` carries is held to the range that member publishes, and
/// the refusal names the member, the bound it crossed and the container it was read off.
#[tokio::test]
async fn health_check_numbers_are_held_to_their_published_ranges() {
    let router = service();

    /// A registration whose one container `app` declares `check`.
    fn probing(check: Value) -> Value {
        json!({
            "containerDefinitions": [container("app", json!({ "healthCheck": check }))],
        })
    }

    // The published ranges, each read at its own bounds and one past each of them:
    // interval 5..300, timeout 2..60, retries 1..10, startPeriod 0..300.
    let rows: Vec<Row> = vec![
        Row {
            case: "a check that declares no number at all",
            request: probing(health_check(json!({}))),
            refusal: None,
        },
        Row {
            case: "the smallest interval the member admits",
            request: probing(health_check(json!({ "interval": 5 }))),
            refusal: None,
        },
        Row {
            case: "one second below it",
            request: probing(health_check(json!({ "interval": 4 }))),
            refusal: Some(health_check_below_minimum("interval", 5, "app")),
        },
        Row {
            case: "the largest interval the member admits",
            request: probing(health_check(json!({ "interval": 300 }))),
            refusal: None,
        },
        Row {
            case: "one second above it",
            request: probing(health_check(json!({ "interval": 301 }))),
            refusal: Some(health_check_above_maximum("interval", 300, "app")),
        },
        Row {
            case: "the smallest timeout the member admits",
            request: probing(health_check(json!({ "timeout": 2 }))),
            refusal: None,
        },
        Row {
            case: "one second below it",
            request: probing(health_check(json!({ "timeout": 1 }))),
            refusal: Some(health_check_below_minimum("timeout", 2, "app")),
        },
        Row {
            case: "one second above the largest timeout",
            request: probing(health_check(json!({ "timeout": 61 }))),
            refusal: Some(health_check_above_maximum("timeout", 60, "app")),
        },
        Row {
            case: "the fewest retries the member admits",
            request: probing(health_check(json!({ "retries": 1 }))),
            refusal: None,
        },
        Row {
            case: "one retry below it",
            request: probing(health_check(json!({ "retries": 0 }))),
            refusal: Some(health_check_below_minimum("retries", 1, "app")),
        },
        Row {
            case: "one retry above the most it admits",
            request: probing(health_check(json!({ "retries": 11 }))),
            refusal: Some(health_check_above_maximum("retries", 10, "app")),
        },
        Row {
            case: "the shortest start period the member admits",
            request: probing(health_check(json!({ "startPeriod": 0 }))),
            refusal: None,
        },
        Row {
            case: "one second below it",
            request: probing(health_check(json!({ "startPeriod": -1 }))),
            refusal: Some(health_check_below_minimum("startPeriod", 0, "app")),
        },
        Row {
            case: "one second above the longest start period",
            request: probing(health_check(json!({ "startPeriod": 301 }))),
            refusal: Some(health_check_above_maximum("startPeriod", 300, "app")),
        },
        Row {
            case: "every member at a value inside its own range",
            request: probing(health_check(json!({
                "interval": 30,
                "timeout": 5,
                "retries": 3,
                "startPeriod": 60,
            }))),
            refusal: None,
        },
        Row {
            case: "the SECOND container carries the out-of-range check",
            request: json!({
                "containerDefinitions": [
                    container("app", json!({ "healthCheck": health_check(json!({})) })),
                    container(
                        "sidecar",
                        json!({ "healthCheck": health_check(json!({ "interval": 1 })) }),
                    ),
                ],
            }),
            refusal: Some(health_check_below_minimum("interval", 5, "sidecar")),
        },
    ];

    weigh(&router, "probe", &rows).await;
}

/// RULE: a field naming a feature the API no longer provides is refused naming the field,
/// whatever it carries — and a registration that leaves it out is not.
#[tokio::test]
async fn a_field_of_a_retired_feature_is_refused() {
    let router = service();
    let field = "inferenceAccelerators";

    let rows: Vec<Row> = vec![
        Row {
            case: "a registration that asks for no accelerator",
            request: json!({ "containerDefinitions": [container("app", json!({}))] }),
            refusal: None,
        },
        Row {
            case: "an empty accelerator list asks for none either",
            request: json!({
                "inferenceAccelerators": [],
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: None,
        },
        Row {
            case: "one accelerator",
            request: json!({
                "inferenceAccelerators": [
                    { "deviceName": "device1", "deviceType": "eia2.medium" },
                ],
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(unsupported_field(field)),
        },
        Row {
            case: "another device type",
            request: json!({
                "inferenceAccelerators": [
                    { "deviceName": "gpu0", "deviceType": "eia2.xlarge" },
                ],
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(unsupported_field(field)),
        },
        Row {
            case: "two accelerators",
            request: json!({
                "inferenceAccelerators": [
                    { "deviceName": "device1", "deviceType": "eia2.medium" },
                    { "deviceName": "device2", "deviceType": "eia2.large" },
                ],
                "containerDefinitions": [container("app", json!({}))],
            }),
            refusal: Some(unsupported_field(field)),
        },
    ];

    weigh(&router, "infacc", &rows).await;
}
