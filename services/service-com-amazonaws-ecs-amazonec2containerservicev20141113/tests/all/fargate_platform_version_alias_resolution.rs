// SPDX-License-Identifier: CC0-1.0

//! The platform version a Fargate placement RESOLVED, as the task reports it: a concrete version
//! a client can compare, rather than the alias a request may ask for.
//!
//! RULE under test, over the whole class rather than one launch:
//!
//! > `Task$platformVersion` is "The platform version where your task runs on. A platform version
//! > is only specified for tasks that use the Fargate launch type. If you didn't specify one, the
//! > `LATEST` platform version is used." `LATEST` NAMES no platform version — it asks for
//! > whichever one is newest — so the task, which is the record of where Amazon ECS put the
//! > workload, reports the concrete version the placement resolved for its operating-system
//! > family: a dotted numeric version a client may compare against the floor a feature needs,
//! > never the alias. A task placed on capacity that is not Fargate reports no platform version
//! > at all.
//!
//! Why a client cares: task-definition features are gated on the platform version the task runs
//! on — a `pidMode` of `task` is served by the Fargate Linux platform from `1.4.0` on — so a
//! client reads this member to decide whether the feature it registered is available, and an
//! alias is a value it cannot compare.
//!
//! Sources: `smithy_query(query="doc",shape="Task",member="platformVersion")` for the sentence
//! above, `smithy_query(query="operation",operation="RunTask,DescribeTasks")` for the placement
//! and the projection read back, and the `platformVersion` doc's "Fargate platform versions"
//! page for the versions Fargate publishes per operating-system family.
//!
//! The rows differ along what the rule generalises over: whether the request names the alias,
//! names a published version outright or names nothing at all; the operating-system family the
//! revision declares, which is what the alias resolves against; and whether the placement is onto
//! Fargate at all.
//!
//! Every assertion is on the resolved version's SHAPE and ORDER — concrete, dotted, numeric, and
//! at or above the floor the family publishes — rather than on one recorded string, and the two
//! rows that differ only in naming the alias are held to report the same version as each other.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, list, ok, register_capacity, service, string,
};

/// The cluster every task below is placed in.
const CLUSTER: &str = "platformaliases";

/// The image every container below starts from: a release of the one public gallery this emulator
/// serves.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The value every `platformVersion` member documents as naming no version in particular: "If you
/// didn't specify one, the `LATEST` platform version is used." Spelled out here rather than
/// imported, so a wrong constant in the implementation cannot make this suite pass.
const LATEST_ALIAS: &str = "LATEST";

/// The lowest Fargate LINUX platform version that serves a `pidMode` of `task`, from that
/// member's own documentation ("the `task` value is supported ... on Fargate platform version
/// 1.4.0 or later"): the floor a client reading this member compares against.
const PID_MODE_TASK_FLOOR: [u64; 3] = [1, 4, 0];

/// The lowest Windows platform version Fargate publishes, from the `platformVersion` doc's
/// "Fargate platform versions" page: the one version of that family, and so the floor a Windows
/// placement is at.
const WINDOWS_FLOOR: [u64; 3] = [1, 0, 0];

/// How many components a platform version is written in: `x.y.z`, as every version on that page
/// is spelled.
const VERSION_COMPONENTS: usize = 3;

/// What one row expects of the member.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// A concrete version at or above this floor, in the order a client compares versions in.
    Resolved(&'static [u64; 3]),
    /// No platform version at all: the member is reported only for a Fargate placement.
    Absent,
}

/// One row: the revision registered and the placement made, and what the task must then report.
struct Row {
    case: &'static str,
    family: &'static str,
    /// The `pidMode` the revision registers, if any — the platform-gated feature a client reads
    /// the version to weigh.
    pid_mode: Option<&'static str>,
    /// The `runtimePlatform` the revision declares, if any; the alias resolves against the
    /// operating-system family it names.
    runtime_platform: Option<&'static str>,
    /// The task size the registration carries: Fargate requires one, and the Windows family's
    /// smallest published size is larger than the Linux one.
    cpu: &'static str,
    memory: &'static str,
    /// The launch type the placement names.
    launch_type: &'static str,
    /// The `platformVersion` the placement names, if any.
    platform_version: Option<&'static str>,
    expect: Expect,
}

const ROWS: &[Row] = &[
    Row {
        // The reported class: a Fargate placement that names no version, on a revision whose
        // feature is gated on the version it runs.
        case: "a Fargate placement naming no version, on a pidMode task revision",
        family: "platformalias-omitted",
        pid_mode: Some("task"),
        runtime_platform: None,
        cpu: "256",
        memory: "512",
        launch_type: "FARGATE",
        platform_version: None,
        expect: Expect::Resolved(&PID_MODE_TASK_FLOOR),
    },
    Row {
        // The same placement asking for the alias OUTRIGHT: the alias names no version either
        // way, so the task reports the one it resolved.
        case: "a Fargate placement naming the LATEST alias outright",
        family: "platformalias-named",
        pid_mode: Some("task"),
        runtime_platform: None,
        cpu: "256",
        memory: "512",
        launch_type: "FARGATE",
        platform_version: Some(LATEST_ALIAS),
        expect: Expect::Resolved(&PID_MODE_TASK_FLOOR),
    },
    Row {
        // A published version named outright is the version the task runs, unchanged.
        case: "a Fargate placement naming a published version outright",
        family: "platformalias-published",
        pid_mode: Some("task"),
        runtime_platform: None,
        cpu: "256",
        memory: "512",
        launch_type: "FARGATE",
        platform_version: Some("1.4.0"),
        expect: Expect::Resolved(&PID_MODE_TASK_FLOOR),
    },
    Row {
        // Another operating-system family: the alias resolves against the versions Fargate
        // publishes for THAT family, which are not the Linux ones.
        case: "a Fargate placement on a Windows family naming the LATEST alias",
        family: "platformalias-windowsalias",
        pid_mode: None,
        runtime_platform: Some("WINDOWS_SERVER_2019_CORE"),
        // The smallest Windows task size Fargate publishes.
        cpu: "1024",
        memory: "2048",
        launch_type: "FARGATE",
        platform_version: Some(LATEST_ALIAS),
        expect: Expect::Resolved(&WINDOWS_FLOOR),
    },
    Row {
        case: "a Fargate placement on a Windows family naming no version",
        family: "platformalias-windowsomitted",
        pid_mode: None,
        runtime_platform: Some("WINDOWS_SERVER_2019_CORE"),
        cpu: "1024",
        memory: "2048",
        launch_type: "FARGATE",
        platform_version: None,
        expect: Expect::Resolved(&WINDOWS_FLOOR),
    },
    Row {
        // A placement onto capacity registered to the cluster: no platform version is reported
        // for a task that runs on no managed platform.
        case: "an EC2 placement reports no platform version",
        family: "platformalias-hosted",
        pid_mode: None,
        runtime_platform: None,
        cpu: "256",
        memory: "512",
        launch_type: "EC2",
        platform_version: None,
        expect: Expect::Absent,
    },
];

/// The components of a dotted numeric version, as the tuple a client compares.
fn version_components(reported: &str, case: &str) -> Vec<u64> {
    reported
        .split('.')
        .map(|component| {
            component.parse::<u64>().unwrap_or_else(|_| {
                panic!(
                    "case {case:?}: expected a dotted numeric platform version a client can \
                     compare, got {reported:?}"
                )
            })
        })
        .collect()
}

/// The one task `task_arn` names, as `DescribeTasks` reports it.
async fn describe(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// RULE: a Fargate task reports the concrete platform version its placement resolved — never the
/// alias — and a task on capacity that is not Fargate reports none.
#[tokio::test]
async fn a_fargate_task_reports_the_concrete_platform_version_its_placement_resolved() {
    let router = service();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;
    // A task placed with the `EC2` launch type runs on the capacity registered to its cluster,
    // so the cluster holds one container instance.
    register_capacity(&router, CLUSTER, "the capacity the hosted row is placed onto").await;

    // What each row's task reported, by case, so the rows that differ only in naming the alias
    // can be held to agree with each other.
    let mut reported_versions: Vec<(&str, Option<String>)> = Vec::new();

    for row in ROWS {
        let case = row.case;
        let hosted = row.launch_type == "EC2";
        let mut definition = json!({
            "family": row.family,
            // Every row's task gets its own elastic network interface, so the CAPACITY it is
            // placed onto is the only thing the rows differ in here.
            "networkMode": "awsvpc",
            "cpu": row.cpu,
            "memory": row.memory,
            "containerDefinitions": [{
                "name": "app",
                "image": IMAGE,
                "essential": true,
                "command": ["sh", "-c", "exit 0"],
                "memory": 256,
            }],
        });
        if !hosted {
            definition["requiresCompatibilities"] = json!(["FARGATE"]);
        }
        if let Some(pid_mode) = row.pid_mode {
            definition["pidMode"] = json!(pid_mode);
        }
        if let Some(family) = row.runtime_platform {
            definition["runtimePlatform"] = json!({ "operatingSystemFamily": family });
        }
        let registered = ok(&router, "RegisterTaskDefinition", definition, case).await;
        assert_eq!(
            registered["taskDefinition"]["pidMode"].as_str(),
            row.pid_mode,
            "case {case:?}: expected the revision to read back pidMode {:?}, got {registered}",
            row.pid_mode
        );

        let mut request = json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "launchType": row.launch_type,
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        });
        if let Some(version) = row.platform_version {
            request["platformVersion"] = json!(version);
        }
        let placed = ok(&router, "RunTask", request, case).await;
        assert!(
            list(&placed, "failures", case).is_empty(),
            "case {case:?}: expected the placement to report no failure, got {placed}"
        );
        let tasks = list(&placed, "tasks", case);
        assert_eq!(
            tasks.len(),
            1,
            "case {case:?}: expected RunTask to place one task, got {placed}"
        );
        let task = tasks[0].clone();
        let task_arn = string(&task, "taskArn", case);

        // The placement answers with the record it just wrote, and that record reads back the
        // same through `DescribeTasks`: both are asserted, so a version computed for one answer
        // and not stored cannot pass.
        let read = describe(&router, &task_arn, case).await;
        for (surface, reported) in [("RunTask", &task), ("DescribeTasks", &read)] {
            let version = reported["platformVersion"].as_str();
            assert_ne!(
                version,
                Some(LATEST_ALIAS),
                "case {case:?} ({surface}): expected the resolved platform version rather than \
                 the {LATEST_ALIAS} alias, got {reported}"
            );
            match row.expect {
                Expect::Resolved(floor) => {
                    let version = version.unwrap_or_else(|| {
                        panic!(
                            "case {case:?} ({surface}): expected a platform version for a \
                             Fargate placement, got {reported}"
                        )
                    });
                    let components = version_components(version, case);
                    assert_eq!(
                        components.len(),
                        VERSION_COMPONENTS,
                        "case {case:?} ({surface}): expected a platform version in \
                         {VERSION_COMPONENTS} components, got {version:?}"
                    );
                    assert!(
                        components >= floor.to_vec(),
                        "case {case:?} ({surface}): expected a platform version at or above \
                         {floor:?}, got {version:?}"
                    );
                    // A Fargate task names the family the version belongs to beside it.
                    assert!(
                        reported["platformFamily"].as_str().is_some(),
                        "case {case:?} ({surface}): expected a platformFamily beside the \
                         version, got {reported}"
                    );
                }
                Expect::Absent => {
                    assert!(
                        version.is_none(),
                        "case {case:?} ({surface}): expected no platform version for a \
                         placement onto capacity that is not Fargate, got {reported}"
                    );
                    assert!(
                        reported["platformFamily"].is_null(),
                        "case {case:?} ({surface}): expected no platformFamily either, got \
                         {reported}"
                    );
                }
            }
        }
        reported_versions.push((case, read["platformVersion"].as_str().map(str::to_string)));
    }

    // The alias names no version, so asking for it outright and leaving it out resolve to the
    // SAME version — per operating-system family, which is what the alias resolves against.
    let pairs: [(&str, &str); 2] = [
        (ROWS[0].case, ROWS[1].case),
        (ROWS[3].case, ROWS[4].case),
    ];
    for (omitted, named) in pairs {
        let version_of = |wanted: &str| {
            reported_versions
                .iter()
                .find(|(case, _)| *case == wanted)
                .map(|(_, version)| version.clone())
                .unwrap_or_else(|| panic!("case {wanted:?}: expected a reported version"))
        };
        assert_eq!(
            version_of(omitted),
            version_of(named),
            "cases {omitted:?} and {named:?}: expected naming the {LATEST_ALIAS} alias and \
             naming nothing to resolve to the same platform version"
        );
    }
}
