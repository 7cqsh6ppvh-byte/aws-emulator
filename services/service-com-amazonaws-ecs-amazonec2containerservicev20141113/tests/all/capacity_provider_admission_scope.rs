// SPDX-License-Identifier: CC0-1.0

//! Where a placement routed through a `capacityProviderStrategy` is ADMITTED, on a cluster
//! that holds capacity providers of BOTH classes at once — driven end to end over the shared
//! wire harness in [`crate::ecs_wire`].
//!
//! The rule under test: the admission of a placement is decided per the capacity provider the
//! placement is ROUTED THROUGH, not per the cluster. A provider over an Auto Scaling group of
//! the caller's stands its capacity up as container instances of the cluster, so a placement
//! routed through one whose group has registered none is refused `InvalidParameterException`
//! (HTTP 400) with the sentence that NAMES that provider, and places nothing — while a
//! placement of the same revision through a provider whose capacity Amazon Web Services
//! manages ("The Fargate capacity providers are available to all accounts and only need to be
//! associated with a cluster to be used in a capacity provider strategy") is served through
//! the SAME cluster at the same instant. A served task reports the half of the placement pair
//! it was placed by: `Task$capacityProviderName` ("The capacity provider that's associated
//! with the task") plus the `Task$launchType` ("The infrastructure where your task runs on",
//! `smithy_query(query="doc", shape="Task", member="launchType")`) that provider's capacity
//! implies, while a run that named a `launchType` reports the launch type and NO
//! `capacityProviderName` at all.
//!
//! Why a suite of its own rather than a row of a sibling's: every cluster of
//! [`crate::capacity_provider_surface`]'s empty-provider table holds exactly ONE provider, so
//! a cluster holds one class of capacity at a time there and the per-provider scope of the
//! decision cannot be read off it; [`crate::capacity_provider_task_hosts`] and
//! [`crate::default_capacity_provider_strategy_placement`] pin which capacity a SERVED
//! placement lands on and the pair it reports, with no empty provider in sight. This is the
//! one cluster that carries both at once.
//!
//! The rows differ along what the rule generalises over: the CLASS of capacity provider the
//! placement is routed through, the provider's NAME (two differently named groups, so the
//! refusal's one variable part is read off the request), and the form the placement takes (a
//! strategy over either class, and a launch type).
//!
//! Nothing here reaches into the state struct: every value asserted comes back through
//! `RunTask`'s own answer and then through `DescribeTasks`, and the Auto Scaling groups the
//! providers bind onto are created through that service's own API.

use serde_json::{json, Value};

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, create_auto_scaling_group, list, ok, refusal,
    service, string,
};

/// The one cluster of this suite, which holds providers of both classes at once.
const CLUSTER: &str = "admissionscope";

/// The revision every placement below runs: `awsvpc` with one of the published task sizes, so
/// the one revision is valid for Fargate and for the Amazon EC2 instances a group registers
/// alike and the rows differ only in the placement.
const FAMILY: &str = "admissionapp";

/// The two providers over Auto Scaling groups of the caller's. Differently named, because the
/// refusal's one variable part is the name the REQUEST carried.
const EMPTY_PROVIDERS: [&str; 2] = ["emptyonegroup", "emptytwogroup"];

/// The capacity providers Amazon ECS holds for every account, in every Region
/// (`CapacityProviderStrategyItem`: "the only valid capacity provider values are FARGATE or
/// FARGATE_SPOT"). Nothing creates them.
const FARGATE_PROVIDERS: [&str; 2] = ["FARGATE", "FARGATE_SPOT"];

/// The launch type a placement through either Fargate provider runs on, as `LaunchType` spells
/// it (`smithy_query(query="shape", shape="LaunchType")` -> EC2, FARGATE, EXTERNAL,
/// MANAGED_INSTANCES).
const FARGATE: &str = "FARGATE";

/// The whole sentence a placement routed through a capacity provider whose capacity holds no
/// container instance is refused with, spelled out here rather than read off the
/// implementation: fixed text whose one variable part is the provider the request named, which
/// is the provider whose capacity has to grow.
fn no_container_instances(provider: &str) -> String {
    format!("The specified capacity provider '{provider}' contains no container instances.")
}

/// One row: the capacity provider a strategy routes the run through (or `None` for the run that
/// names a launch type instead), and what the row earns.
struct Row {
    case: &'static str,
    provider: Option<&'static str>,
    launch_type: Option<&'static str>,
    /// The `launchType` the placed task must report, or `None` for a row that is refused.
    expect_launch_type: Option<&'static str>,
}

#[tokio::test]
async fn an_empty_provider_is_refused_while_the_same_clusters_other_providers_are_served() {
    let router = service();
    let case = "setup";

    // Each group the harness creates holds no instance (`MinSize`/`MaxSize` zero) and neither
    // create asks for managed scaling, whose documented default is off, so the only capacity
    // behind either provider is what its group registers into the cluster: none.
    for provider in EMPTY_PROVIDERS {
        let group = format!("asg-{provider}");
        create_auto_scaling_group(&router, &group, case).await;
        ok(
            &router,
            "CreateCapacityProvider",
            json!({
                "name": provider,
                "autoScalingGroupProvider": { "autoScalingGroupArn": group },
            }),
            case,
        )
        .await;
    }
    // "A capacity provider must be associated with the cluster to be used in a capacity
    // provider strategy": all four are, so every row below names a provider the cluster holds
    // and the only thing left to decide is the capacity behind it.
    ok(
        &router,
        "CreateCluster",
        json!({
            "clusterName": CLUSTER,
            "capacityProviders": [
                EMPTY_PROVIDERS[0],
                EMPTY_PROVIDERS[1],
                FARGATE_PROVIDERS[0],
                FARGATE_PROVIDERS[1],
            ],
            "defaultCapacityProviderStrategy": [
                { "capacityProvider": FARGATE_PROVIDERS[0], "weight": 1 },
            ],
        }),
        case,
    )
    .await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": "web",
                "image": "public.ecr.aws/nginx/nginx:latest",
                "cpu": 0,
                "memory": 128,
            }],
        }),
        case,
    )
    .await;

    let rows = [
        Row {
            case: "a strategy naming a group provider whose group registered nothing",
            provider: Some(EMPTY_PROVIDERS[0]),
            launch_type: None,
            expect_launch_type: None,
        },
        Row {
            case: "a strategy naming the other group provider, equally empty",
            provider: Some(EMPTY_PROVIDERS[1]),
            launch_type: None,
            expect_launch_type: None,
        },
        Row {
            case: "a strategy naming the Fargate provider of the same cluster",
            provider: Some(FARGATE_PROVIDERS[0]),
            launch_type: None,
            expect_launch_type: Some(FARGATE),
        },
        Row {
            case: "a strategy naming the Fargate Spot provider of the same cluster",
            provider: Some(FARGATE_PROVIDERS[1]),
            launch_type: None,
            expect_launch_type: Some(FARGATE),
        },
        Row {
            case: "a run that names the Fargate launch type instead of a strategy",
            provider: None,
            launch_type: Some(FARGATE),
            expect_launch_type: Some(FARGATE),
        },
    ];

    let mut placed = 0usize;
    for row in &rows {
        let case = row.case;
        let mut request = json!({
            "cluster": CLUSTER,
            "taskDefinition": FAMILY,
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        });
        if let Some(provider) = row.provider {
            request["capacityProviderStrategy"] =
                json!([{ "capacityProvider": provider, "weight": 1 }]);
        }
        if let Some(launch_type) = row.launch_type {
            request["launchType"] = json!(launch_type);
        }

        let Some(expect_launch_type) = row.expect_launch_type else {
            let provider = row.provider.expect("a refused row is routed by a strategy");
            let (code, message) = refusal(&router, "RunTask", request, case).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (
                    "InvalidParameterException",
                    no_container_instances(provider).as_str(),
                ),
                "case {case:?}: expected the empty-provider refusal naming {provider}, got \
                 {code:?} with {message:?}"
            );
            continue;
        };

        let body = ok(&router, "RunTask", request, case).await;
        assert_eq!(
            body["failures"],
            json!([]),
            "case {case:?}: a served run fails nothing, got {body}"
        );
        let tasks = list(&body, "tasks", case);
        assert_eq!(
            tasks.len(),
            1,
            "case {case:?}: expected exactly one placed task, got {body}"
        );
        // The pair is STORED with the task, so the later read reports it too: a write whose
        // answer and whose store disagree is its own defect.
        let arn = string(&tasks[0], "taskArn", case);
        let read = ok(
            &router,
            "DescribeTasks",
            json!({ "cluster": CLUSTER, "tasks": [arn] }),
            case,
        )
        .await;
        let read = list(&read, "tasks", case);
        for reported in [&tasks[0], &read[0]] {
            match row.provider {
                Some(provider) => assert_eq!(
                    reported["capacityProviderName"].as_str(),
                    Some(provider),
                    "case {case:?}: expected the placing provider {provider:?}, got {reported}"
                ),
                None => assert_absent(reported, "capacityProviderName", case),
            }
            assert_eq!(
                reported["launchType"].as_str(),
                Some(expect_launch_type),
                "case {case:?}: expected the launchType {expect_launch_type:?} the placement \
                 implies, got {reported}"
            );
        }
        placed += 1;
    }

    // A refused run places NOTHING, which is what tells the refusal apart from a placement
    // that failed later: the cluster holds exactly the tasks the served rows placed.
    let case = "a refused run leaves no task behind";
    let body: Value = ok(&router, "ListTasks", json!({ "cluster": CLUSTER }), case).await;
    assert_eq!(
        list(&body, "taskArns", case).len(),
        placed,
        "case {case:?}: expected the {placed} served placements and no more, got {body}"
    );
}
