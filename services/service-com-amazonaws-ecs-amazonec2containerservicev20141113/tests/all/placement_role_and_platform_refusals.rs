// SPDX-License-Identifier: CC0-1.0

//! What a PLACEMENT answers when the role it hands Amazon ECS names nothing, and when the
//! platform it asks for cannot serve the revision it runs — driven end to end over the shared
//! wire harness in [`crate::ecs_wire`].
//!
//! # The rules under test
//!
//! > A role the CALL ITSELF provides is a reference the call resolves while it is answered:
//! > `RunTask$overrides` stands in place of what the revision fixed, and every member of it is
//! > weighed against the state it replaces before any task is created — for
//! > `overrides.executionRoleArn` that state is the account's own IAM roles. An ARN naming a
//! > role the account holds nothing under names nothing Amazon ECS could act as, so the call
//! > is refused HTTP 400 `ClientException` (`smithy_query(query="operation",
//! > operation="RunTask")` -> `ClientException`, httpError 400) with the sentence that names
//! > the role that was passed, and nothing is placed.
//!
//! > A Fargate PLATFORM VERSION is what a task's infrastructure can do, and the versions are
//! > published per operating system: a placement whose revision REQUIRES a capability the
//! > platform it asks for does not provide is refused HTTP 400
//! > `PlatformTaskDefinitionIncompatibilityException` ("The specified platform version doesn't
//! > satisfy the required capabilities of the task definition") with the fixed sentence `One
//! > or more of the requested capabilities are not supported.`, and nothing is placed. The
//! > Windows platform does not serve the FireLens log router, so a Windows revision carrying a
//! > `firelensConfiguration` of either router kind asks for a platform that cannot run it.
//!
//! # What the rows span
//!
//! The role rows differ along whether this account's IAM holds the role the call provides,
//! along WHERE the task is placed (the `FARGATE` launch type, a Fargate capacity provider,
//! the cluster's own registered capacity), along what else the `overrides` carry, and along
//! whether the role the REVISION fixed is one IAM holds — which keeps its own reading, since
//! it is not a reference this call carries.
//!
//! The platform rows differ along the log router the revision names (`fluentbit`, which the
//! recorded case used, and `fluentd`, which it did not), along how the platform was asked for
//! (the published Windows version by name, `LATEST`, and no version at all), along the
//! operating-system family (Windows and Linux, where the same revision runs), along whether
//! the revision requires the capability at all, and along which member routed the placement
//! onto Fargate.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, emulator_with_ecr_and_iam, iam, list, ok,
    refusal, register_capacity, string, ACCOUNT,
};

/// The cluster every placement of this suite is made in.
const CLUSTER: &str = "placementrules";

/// The one container the revisions below run.
const CONTAINER: &str = "app";

/// The image it starts from.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// The service principal a task's roles have to admit.
const ECS_TASKS: &str = "ecs-tasks.amazonaws.com";

/// The modelled error a client fault of `RunTask` takes.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The modelled error a platform that cannot run the revision takes.
const PLATFORM_INCOMPATIBILITY: &str = "PlatformTaskDefinitionIncompatibilityException";

/// The sentence that refusal carries: fixed text, naming neither the version nor the
/// capability. Spelled out here rather than imported, so a wrong wording in the
/// implementation cannot make this suite pass.
const CAPABILITIES_UNSUPPORTED: &str = "One or more of the requested capabilities are not supported.";

/// The smallest Windows task size Fargate publishes (1 vCPU with 2 GB), which every Windows
/// revision below is registered at.
const WINDOWS_CPU: &str = "1024";
const WINDOWS_MEMORY: &str = "2048";

/// The one Windows operating-system family these rows use (`OSFamily` carries one value per
/// Windows Server release; the rule is about the FAMILY, not the release).
const WINDOWS_FAMILY: &str = "WINDOWS_SERVER_2019_CORE";

/// The one Windows platform version the Fargate platform-versions page publishes, and what
/// `LATEST` resolves to for a Windows task.
const WINDOWS_PLATFORM_VERSION: &str = "1.0.0";

/// The value every `platformVersion` member documents as naming no version in particular.
const LATEST: &str = "LATEST";

/// The sentence a placement whose provided role names nothing is refused with: fixed text
/// carrying the role the request passed.
fn unable_to_assume(role_arn: &str) -> String {
    format!(
        "ECS was unable to assume the role '{role_arn}' that was provided for this task. Please \
         verify that the role being passed has the proper trust relationship and permissions \
         and that your IAM user has permissions to pass this role."
    )
}

/// The ARN of a role of this account, whether or not IAM holds it.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Create the IAM role `name`, trusting the Amazon ECS tasks principal, through IAM's own API
/// — and answer its ARN.
async fn held_role(router: &MultiServiceRouter, name: &str, case: &str) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": ECS_TASKS },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    role_arn(name)
}

/// Register one revision of `family` with the members `extra` adds, and answer its family.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    containers: Value,
    extra: Value,
    case: &str,
) -> String {
    let mut request = json!({
        "family": family,
        "containerDefinitions": containers,
    });
    if let Value::Object(members) = extra {
        for (member, value) in members {
            request[&member] = value;
        }
    }
    ok(router, "RegisterTaskDefinition", request, case).await;
    family.to_string()
}

/// How many tasks the cluster holds, as `ListTasks` reports it — so "nothing was placed" is
/// read back through the service's own listing.
async fn held_tasks(router: &MultiServiceRouter, case: &str) -> usize {
    let body = ok(router, "ListTasks", json!({ "cluster": CLUSTER }), case).await;
    list(&body, "taskArns", case).len()
}

/// Where a role row places its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// The `FARGATE` launch type.
    FargateLaunchType,
    /// No launch type at all, routed onto Fargate by a capacity provider.
    FargateProvider,
    /// The cluster's own registered capacity.
    RegisteredCapacity,
}

#[tokio::test]
async fn a_run_task_whose_overrides_name_a_role_the_account_does_not_hold_is_refused() {
    let router = emulator_with_ecr_and_iam();
    create_cluster(&router, CLUSTER, "the suite's cluster").await;
    register_capacity(&router, CLUSTER, "the suite's capacity").await;
    // A cluster places through the providers it HOLDS, so the predefined Fargate provider is
    // associated with it for the row that routes through one.
    ok(
        &router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": ["FARGATE"],
            "defaultCapacityProviderStrategy": [],
        }),
        "the suite's providers",
    )
    .await;

    let held = held_role(&router, "provided-held", "the held role").await;
    let absent = role_arn("provided-absent");
    let revision_absent = role_arn("revision-absent");

    // A Fargate/`awsvpc` revision and an EC2/`bridge` one, so the same rule can be driven
    // wherever the task is placed. The Fargate one fixes an execution role IAM holds NOTHING
    // under, which is the reading the revision's own member keeps: such a role may have been
    // provisioned out of band, so it is evidence of nothing and the placement runs.
    let fargate_family = register(
        &router,
        "providedrolefargate",
        json!([{ "name": CONTAINER, "image": IMAGE }]),
        json!({
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "executionRoleArn": revision_absent,
        }),
        "the Fargate revision",
    )
    .await;
    let ec2_family = register(
        &router,
        "providedroleec2",
        json!([{ "name": CONTAINER, "image": IMAGE, "memory": 128 }]),
        json!({ "networkMode": "bridge" }),
        "the EC2 revision",
    )
    .await;

    /// One row: where the task is placed, the `overrides` the call carries, and the role the
    /// refusal must name (or `None` for a row that must place a task).
    struct Row {
        case: &'static str,
        placement: Placement,
        overrides: Value,
        refused: Option<String>,
    }

    let rows = vec![
        Row {
            case: "a Fargate placement providing a role IAM holds nothing under",
            placement: Placement::FargateLaunchType,
            overrides: json!({ "executionRoleArn": absent.clone() }),
            refused: Some(absent.clone()),
        },
        Row {
            case: "a Fargate placement providing a role IAM holds",
            placement: Placement::FargateLaunchType,
            overrides: json!({ "executionRoleArn": held.clone() }),
            refused: None,
        },
        Row {
            case: "a provider-routed placement providing a role IAM holds nothing under",
            placement: Placement::FargateProvider,
            overrides: json!({ "executionRoleArn": absent.clone() }),
            refused: Some(absent.clone()),
        },
        Row {
            case: "a placement on the cluster's own capacity providing an absent role",
            placement: Placement::RegisteredCapacity,
            overrides: json!({ "executionRoleArn": absent.clone() }),
            refused: Some(absent.clone()),
        },
        Row {
            case: "an absent role beside another override member",
            placement: Placement::FargateLaunchType,
            overrides: json!({
                "containerOverrides": [{ "name": CONTAINER, "cpu": 64 }],
                "executionRoleArn": absent.clone(),
            }),
            refused: Some(absent.clone()),
        },
        Row {
            case: "overrides that provide no role at all",
            placement: Placement::FargateLaunchType,
            overrides: json!({ "containerOverrides": [{ "name": CONTAINER }] }),
            refused: None,
        },
        Row {
            case: "a provided role IAM holds, over a revision role it holds nothing under",
            placement: Placement::FargateLaunchType,
            overrides: json!({ "executionRoleArn": held.clone() }),
            refused: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let mut request = match row.placement {
            Placement::FargateLaunchType => json!({
                "cluster": CLUSTER,
                "taskDefinition": &fargate_family,
                "launchType": "FARGATE",
                "networkConfiguration": awsvpc_network_configuration(),
                "count": 1,
            }),
            Placement::FargateProvider => json!({
                "cluster": CLUSTER,
                "taskDefinition": &fargate_family,
                "capacityProviderStrategy": [{ "capacityProvider": "FARGATE", "weight": 1 }],
                "networkConfiguration": awsvpc_network_configuration(),
                "count": 1,
            }),
            Placement::RegisteredCapacity => json!({
                "cluster": CLUSTER,
                "taskDefinition": &ec2_family,
                "launchType": "EC2",
                "count": 1,
            }),
        };
        request["overrides"] = row.overrides.clone();

        match row.refused {
            Some(blamed) => {
                let before = held_tasks(&router, case).await;
                let (code, message) = refusal(&router, "RunTask", request, case).await;
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    (CLIENT_EXCEPTION, unable_to_assume(&blamed).as_str()),
                    "case {case:?}: the refusal must name the role that was provided"
                );
                assert_eq!(
                    held_tasks(&router, case).await,
                    before,
                    "case {case:?}: a refused RunTask must place no task"
                );
            }
            None => {
                let body = ok(&router, "RunTask", request, case).await;
                let placed = list(&body, "tasks", case);
                assert_eq!(
                    placed.len(),
                    1,
                    "case {case:?}: expected one task placed, got {body}"
                );
                assert!(
                    list(&body, "failures", case).is_empty(),
                    "case {case:?}: expected no failure, got {body}"
                );
                // The task Amazon ECS placed is the one its own read reports.
                let task_arn = string(&placed[0], "taskArn", case);
                let described = ok(
                    &router,
                    "DescribeTasks",
                    json!({ "cluster": CLUSTER, "tasks": [&task_arn] }),
                    case,
                )
                .await;
                assert_eq!(
                    list(&described, "tasks", case).len(),
                    1,
                    "case {case:?}: {task_arn} must be a task this cluster holds, got \
                     {described}"
                );
            }
        }
    }
}

/// One platform row: the revision it registers and the platform it asks for.
struct PlatformRow {
    case: &'static str,
    family: &'static str,
    /// The operating-system family the revision declares.
    os_family: Option<&'static str>,
    /// The log router the revision's router container names, when it carries one.
    router_kind: Option<&'static str>,
    /// The `platformVersion` the placement asks for, when it names one.
    platform_version: Option<&'static str>,
    /// Whether the placement is routed onto Fargate by a capacity provider rather than by
    /// the launch type.
    through_provider: bool,
    /// Whether the placement must be refused for the capabilities it asks for.
    refused: bool,
}

#[tokio::test]
async fn a_platform_that_cannot_serve_a_required_capability_refuses_the_placement() {
    let router = emulator_with_ecr_and_iam();
    create_cluster(&router, CLUSTER, "the suite's cluster").await;
    ok(
        &router,
        "PutClusterCapacityProviders",
        json!({
            "cluster": CLUSTER,
            "capacityProviders": ["FARGATE"],
            "defaultCapacityProviderStrategy": [],
        }),
        "the suite's providers",
    )
    .await;

    let rows = [
        PlatformRow {
            case: "a Windows FireLens fluentbit revision on the published Windows version",
            family: "platformcapwinbit",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: Some("fluentbit"),
            platform_version: Some(WINDOWS_PLATFORM_VERSION),
            through_provider: false,
            refused: true,
        },
        PlatformRow {
            // The other router kind `FirelensConfiguration$type` takes, which the recorded
            // case did not use: the capability is published per kind and neither is served.
            case: "a Windows FireLens fluentd revision on the published Windows version",
            family: "platformcapwinfluentd",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: Some("fluentd"),
            platform_version: Some(WINDOWS_PLATFORM_VERSION),
            through_provider: false,
            refused: true,
        },
        PlatformRow {
            case: "the same revision asking for LATEST, which resolves to that version",
            family: "platformcapwinlatest",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: Some("fluentbit"),
            platform_version: Some(LATEST),
            through_provider: false,
            refused: true,
        },
        PlatformRow {
            case: "the same revision naming no platform version at all",
            family: "platformcapwinnone",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: Some("fluentbit"),
            platform_version: None,
            through_provider: false,
            refused: true,
        },
        PlatformRow {
            case: "the same revision routed onto Fargate by a capacity provider",
            family: "platformcapwinprovider",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: Some("fluentbit"),
            platform_version: Some(WINDOWS_PLATFORM_VERSION),
            through_provider: true,
            refused: true,
        },
        PlatformRow {
            case: "a Windows revision requiring no log router",
            family: "platformcapwinplain",
            os_family: Some(WINDOWS_FAMILY),
            router_kind: None,
            platform_version: Some(WINDOWS_PLATFORM_VERSION),
            through_provider: false,
            refused: false,
        },
        PlatformRow {
            case: "the FireLens revision on a Linux platform version",
            family: "platformcaplinux",
            os_family: None,
            router_kind: Some("fluentbit"),
            platform_version: Some("1.4.0"),
            through_provider: false,
            refused: false,
        },
        PlatformRow {
            case: "the FireLens revision on Linux, naming no platform version",
            family: "platformcaplinuxlatest",
            os_family: None,
            router_kind: Some("fluentbit"),
            platform_version: None,
            through_provider: false,
            refused: false,
        },
    ];

    for row in rows {
        let case = row.case;
        let mut containers = vec![json!({ "name": CONTAINER, "image": IMAGE })];
        if let Some(kind) = row.router_kind {
            containers.push(json!({
                "name": "logrouter",
                "image": IMAGE,
                "firelensConfiguration": { "type": kind },
            }));
        }
        let mut extra = json!({
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
        });
        // A Windows task runs at the smallest Windows configuration Fargate publishes; a
        // Linux one at the smallest Linux size, so neither row is about the task size.
        if let Some(os_family) = row.os_family {
            extra["runtimePlatform"] = json!({ "operatingSystemFamily": os_family });
            extra["cpu"] = json!(WINDOWS_CPU);
            extra["memory"] = json!(WINDOWS_MEMORY);
        } else {
            extra["cpu"] = json!("256");
            extra["memory"] = json!("512");
        }
        let family = register(
            &router,
            row.family,
            Value::Array(containers),
            extra,
            case,
        )
        .await;

        let mut request = json!({
            "cluster": CLUSTER,
            "taskDefinition": &family,
            "networkConfiguration": awsvpc_network_configuration(),
            "count": 1,
        });
        if row.through_provider {
            request["capacityProviderStrategy"] =
                json!([{ "capacityProvider": "FARGATE", "weight": 1 }]);
        } else {
            request["launchType"] = json!("FARGATE");
        }
        if let Some(version) = row.platform_version {
            request["platformVersion"] = json!(version);
        }

        if row.refused {
            let before = held_tasks(&router, case).await;
            let (code, message) = refusal(&router, "RunTask", request, case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (PLATFORM_INCOMPATIBILITY, CAPABILITIES_UNSUPPORTED),
                "case {case:?}: expected the platform incompatibility, got {code:?} with \
                 {message:?}"
            );
            assert_eq!(
                held_tasks(&router, case).await,
                before,
                "case {case:?}: a refused RunTask must place no task"
            );
        } else {
            let body = ok(&router, "RunTask", request, case).await;
            assert_eq!(
                list(&body, "tasks", case).len(),
                1,
                "case {case:?}: expected one task placed, got {body}"
            );
        }
    }
}

/// The same rule where a SERVICE asks for the platform instead of a client's own placement:
/// what the platform can serve is a property of the deployment, so the create of a service,
/// the UPDATE that moves one onto another revision or platform, and the create of a TASK SET
/// are each held to it — every operation that pairs a `platformVersion` with a revision.
#[tokio::test]
async fn a_service_create_is_held_to_the_same_platform_capability_rule() {
    let router = emulator_with_ecr_and_iam();
    create_cluster(&router, CLUSTER, "the service suite's cluster").await;
    let family = register(
        &router,
        "platformcapservice",
        json!([
            { "name": CONTAINER, "image": IMAGE },
            {
                "name": "logrouter",
                "image": IMAGE,
                "firelensConfiguration": { "type": "fluentbit" },
            },
        ]),
        json!({
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "runtimePlatform": { "operatingSystemFamily": WINDOWS_FAMILY },
            "cpu": WINDOWS_CPU,
            "memory": WINDOWS_MEMORY,
        }),
        "the Windows FireLens revision",
    )
    .await;

    let case = "a Windows FireLens service on the published Windows platform version";
    let (code, message) = refusal(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": "platformcapsvc",
            "taskDefinition": &family,
            "launchType": "FARGATE",
            "platformVersion": WINDOWS_PLATFORM_VERSION,
            "networkConfiguration": awsvpc_network_configuration(),
            "desiredCount": 1,
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (PLATFORM_INCOMPATIBILITY, CAPABILITIES_UNSUPPORTED),
        "case {case:?}: expected the platform incompatibility, got {code:?} with {message:?}"
    );

    // And nothing was created: the service is not one this cluster holds.
    let listed = ok(&router, "ListServices", json!({ "cluster": CLUSTER }), case).await;
    assert!(
        list(&listed, "serviceArns", case).is_empty(),
        "case {case:?}: a refused create must leave no service, got {listed}"
    );

    // The same rule through an UPDATE: a service already placed on a platform it can run is
    // not moved onto one that cannot serve the revision the update names, and the service is
    // left on the revision it had.
    let linux = register(
        &router,
        "platformcapservicelinux",
        json!([{ "name": CONTAINER, "image": IMAGE }]),
        json!({
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
        }),
        "the Linux revision the service starts on",
    )
    .await;
    let service_name = "platformcapupdated";
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": service_name,
            "taskDefinition": &linux,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
            "desiredCount": 1,
        }),
        "the service to update",
    )
    .await;

    let case = "an update onto a Windows FireLens revision and the Windows platform version";
    let (code, message) = refusal(
        &router,
        "UpdateService",
        json!({
            "cluster": CLUSTER,
            "service": service_name,
            "taskDefinition": &family,
            "platformVersion": WINDOWS_PLATFORM_VERSION,
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (PLATFORM_INCOMPATIBILITY, CAPABILITIES_UNSUPPORTED),
        "case {case:?}: expected the platform incompatibility, got {code:?} with {message:?}"
    );
    let described = ok(
        &router,
        "DescribeServices",
        json!({ "cluster": CLUSTER, "services": [service_name] }),
        case,
    )
    .await;
    let services = list(&described, "services", case);
    let reported = services
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the service back, got {described}"));
    assert!(
        string(reported, "taskDefinition", case).contains(&linux),
        "case {case:?}: a refused update must leave the service on its revision, got \
         {described}"
    );

    // And through a TASK SET, which asks for a platform of its own on a service whose
    // deployments a client owns ("used when a service uses the EXTERNAL deployment
    // controller type").
    let external = "platformcapexternal";
    ok(
        &router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": external,
            "desiredCount": 1,
            "deploymentController": { "type": "EXTERNAL" },
        }),
        "the external service",
    )
    .await;
    let case = "a task set of the Windows FireLens revision on the Windows platform version";
    let (code, message) = refusal(
        &router,
        "CreateTaskSet",
        json!({
            "cluster": CLUSTER,
            "service": external,
            "taskDefinition": &family,
            "launchType": "FARGATE",
            "platformVersion": WINDOWS_PLATFORM_VERSION,
            "networkConfiguration": awsvpc_network_configuration(),
            "scale": { "value": 100.0, "unit": "PERCENT" },
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (PLATFORM_INCOMPATIBILITY, CAPABILITIES_UNSUPPORTED),
        "case {case:?}: expected the platform incompatibility, got {code:?} with {message:?}"
    );
    let task_sets = ok(
        &router,
        "DescribeTaskSets",
        json!({ "cluster": CLUSTER, "service": external }),
        case,
    )
    .await;
    assert!(
        list(&task_sets, "taskSets", case).is_empty(),
        "case {case:?}: a refused create must leave no task set, got {task_sets}"
    );
}
