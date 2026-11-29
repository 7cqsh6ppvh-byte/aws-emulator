// SPDX-License-Identifier: CC0-1.0

//! A registered revision's `volumes` list, read back through every operation that
//! projects a task definition.
//!
//! The rule: `TaskDefinition$volumes` reports each volume as the registration declared
//! it, structure for structure — a nested configuration whose own members were all left
//! out stays PRESENT as an empty object, and a volume that declared no configuration at
//! all reads back as the bind-mount host volume Amazon ECS defaults it to. `Volume`'s
//! doc: each entry "may only specify a `name` and one of either `configuredAtLaunch`,
//! `dockerVolumeConfiguration`, `efsVolumeConfiguration`, `s3filesVolumeConfiguration`,
//! `fsxWindowsFileServerVolumeConfiguration`, or `host`. If an empty volume configuration
//! is specified, by default Amazon ECS uses a host volume"; `Volume$host`: "If the `host`
//! parameter is empty, then the Docker daemon assigns a host path for your data volume",
//! and `HostVolumeProperties`' only member, `sourcePath`, is optional (`smithy_query`
//! query="shape" shape="Volume,HostVolumeProperties,DockerVolumeConfiguration").
//!
//! Asserted on all four projections — `RegisterTaskDefinition`,
//! `DescribeTaskDefinition`, `DeregisterTaskDefinition` and `DeleteTaskDefinitions` —
//! since one projection is shared by all of them, over a table that spans the forms a
//! volume list takes: an empty nested structure, a populated one, both together in each
//! order, a nested structure other than `host`, a volume that declares no configuration
//! at all, one whose only declaration is a cleared `configuredAtLaunch`, and no volumes
//! at all.

use serde_json::{json, Value};

use crate::ecs_wire::{list, ok, service};
use crate::task_lifecycle::container;

/// The image every container here starts from; irrelevant to this rule, so one value.
const IMAGE: &str = "public.ecr.aws/docker/library/nginx:latest";

/// One row: a volume list a registration declares, and the list every projection of the
/// stored revision must report for it.
struct Row {
    case: &'static str,
    /// What the registration sends as `volumes` (absent when `None`).
    declared: Option<Value>,
    /// The list every projection must report.
    expected: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bind mount whose host names no path",
            declared: Some(json!([{ "name": "scratch", "host": {} }])),
            expected: json!([{ "name": "scratch", "host": {} }]),
        },
        Row {
            case: "a bind mount whose host names a path",
            declared: Some(json!([{ "name": "state", "host": { "sourcePath": "/var/lib/app" } }])),
            expected: json!([{ "name": "state", "host": { "sourcePath": "/var/lib/app" } }]),
        },
        Row {
            case: "an empty host beside a populated one, in the declared order",
            declared: Some(json!([
                { "name": "scratch", "host": {} },
                { "name": "state", "host": { "sourcePath": "/data" } },
            ])),
            expected: json!([
                { "name": "scratch", "host": {} },
                { "name": "state", "host": { "sourcePath": "/data" } },
            ]),
        },
        Row {
            case: "a populated host before an empty one, in the declared order",
            declared: Some(json!([
                { "name": "state", "host": { "sourcePath": "/data" } },
                { "name": "scratch", "host": {} },
            ])),
            expected: json!([
                { "name": "state", "host": { "sourcePath": "/data" } },
                { "name": "scratch", "host": {} },
            ]),
        },
        Row {
            // The nested structure a volume may declare INSTEAD of `host`, all of whose
            // members are optional too, so it has an empty form of its own.
            case: "a docker volume configuration with no members",
            declared: Some(json!([{ "name": "shared", "dockerVolumeConfiguration": {} }])),
            expected: json!([{ "name": "shared", "dockerVolumeConfiguration": {} }]),
        },
        Row {
            case: "a docker volume configuration with members",
            declared: Some(json!([{
                "name": "shared",
                "dockerVolumeConfiguration": { "scope": "task", "driver": "local" },
            }])),
            expected: json!([{
                "name": "shared",
                "dockerVolumeConfiguration": { "scope": "task", "driver": "local" },
            }]),
        },
        Row {
            // `configuredAtLaunch` is itself one of the six configurations a volume may
            // specify, so nothing is defaulted onto a volume that asks for one.
            case: "a volume configured at launch",
            declared: Some(json!([{ "name": "data", "configuredAtLaunch": true }])),
            expected: json!([{ "name": "data", "configuredAtLaunch": true }]),
        },
        Row {
            // The flag SET is the configuration; cleared, it configures nothing, so the
            // volume's configuration is empty and the host volume is defaulted onto it.
            // Derived from the two doc sentences above rather than read off a recorded
            // response, which is what makes it the row to revisit first if a recording
            // ever shows ECS echoing the cleared flag alone.
            case: "a volume explicitly not configured at launch",
            declared: Some(json!([{ "name": "data", "configuredAtLaunch": false }])),
            expected: json!([{ "name": "data", "configuredAtLaunch": false, "host": {} }]),
        },
        Row {
            // The empty volume configuration: a name and nothing else, which ECS stores
            // as a bind-mount host volume naming no path on the instance.
            case: "a volume that declares no configuration at all",
            declared: Some(json!([{ "name": "plain" }])),
            expected: json!([{ "name": "plain", "host": {} }]),
        },
        Row {
            case: "a volume with no configuration beside one with a populated host",
            declared: Some(json!([
                { "name": "plain" },
                { "name": "state", "host": { "sourcePath": "/data" } },
            ])),
            expected: json!([
                { "name": "plain", "host": {} },
                { "name": "state", "host": { "sourcePath": "/data" } },
            ]),
        },
        Row {
            // An EFS volume carries its own configuration, so it is not defaulted either.
            case: "an efs volume configuration",
            declared: Some(json!([{
                "name": "shared",
                "efsVolumeConfiguration": { "fileSystemId": "fs-0123456789abcdef0" },
            }])),
            expected: json!([{
                "name": "shared",
                "efsVolumeConfiguration": { "fileSystemId": "fs-0123456789abcdef0" },
            }]),
        },
        Row {
            case: "an empty volume list",
            declared: Some(json!([])),
            expected: json!([]),
        },
        Row {
            case: "no volumes member at all",
            declared: None,
            expected: json!([]),
        },
    ]
}

/// The `volumes` of a projected task definition, as a JSON list.
fn volumes(definition: &Value, case: &str) -> Value {
    Value::Array(list(definition, "volumes", case))
}

#[tokio::test]
async fn every_task_definition_projection_echoes_the_declared_volume_configuration() {
    let router = service();

    for (index, row) in rows().into_iter().enumerate() {
        let family = format!("volumeprojection{index}");
        let mut request = json!({
            "family": family,
            "networkMode": "bridge",
            "containerDefinitions": [container("app", IMAGE)],
        });
        if let Some(declared) = &row.declared {
            request["volumes"] = declared.clone();
        }

        let registered = ok(&router, "RegisterTaskDefinition", request, row.case).await;
        let described = ok(
            &router,
            "DescribeTaskDefinition",
            json!({ "taskDefinition": family }),
            row.case,
        )
        .await;
        let deregistered = ok(
            &router,
            "DeregisterTaskDefinition",
            json!({ "taskDefinition": format!("{family}:1") }),
            row.case,
        )
        .await;
        let deleted = ok(
            &router,
            "DeleteTaskDefinitions",
            json!({ "taskDefinitions": [format!("{family}:1")] }),
            row.case,
        )
        .await;
        let deleted_definitions = list(&deleted, "taskDefinitions", row.case);
        assert_eq!(
            deleted_definitions.len(),
            1,
            "case {case:?}: expected DeleteTaskDefinitions to report the one revision, got \
             {deleted}",
            case = row.case,
        );

        let projections = [
            ("RegisterTaskDefinition", registered["taskDefinition"].clone()),
            ("DescribeTaskDefinition", described["taskDefinition"].clone()),
            (
                "DeregisterTaskDefinition",
                deregistered["taskDefinition"].clone(),
            ),
            ("DeleteTaskDefinitions", deleted_definitions[0].clone()),
        ];

        for (operation, definition) in projections {
            let reported = volumes(&definition, row.case);
            assert_eq!(
                reported, row.expected,
                "case {case:?}: expected {operation} to report volumes {expected}, got \
                 {reported}",
                case = row.case,
                expected = row.expected,
            );
        }
    }
}
