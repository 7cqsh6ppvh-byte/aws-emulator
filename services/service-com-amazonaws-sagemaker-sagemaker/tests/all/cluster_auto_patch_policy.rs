// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for how a HyperPod instance group's AUTOMATIC PATCHING is
//! reported: the window patching waits for an instance to become idle, and the policy it
//! evicts an instance's pods under before patching it.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `tests/all/inference_deployment_lifecycle.rs` owns, so what these tests exercise
//! is what a real SDK client gets.
//!
//! The rule under test, over a TABLE of inputs rather than one recorded call: a group's
//! auto-patching detail reports each member as the group's own configuration resolves it —
//! the value it declared, else the default that member documents — and reports nothing for
//! the member the group's patching strategy does not govern.

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{Emulator, ACCOUNT};

/// `ClusterAutoPatchConfig$IdleWaitWindowInSeconds`: `@range(3600..2160000)`, "the default
/// is 86400 (24 hours). This setting applies only to the `WhenIdle` and `WhenAllIdle`
/// strategies."
const IDLE_WAIT_WINDOW_FLOOR: i64 = 3_600;
const IDLE_WAIT_WINDOW_CEILING: i64 = 2_160_000;
const IDLE_WAIT_WINDOW_DEFAULT: i64 = 86_400;

/// `ClusterDrainPolicy`'s two members: `DrainTimeoutInSeconds` is `@range(0..5400)` with
/// "the default is 3600 (1 hour)", and `OnDrainTimeout` is one of `Skip` and `Force` with
/// "the default is `Skip`" (smithy_query shape=ClusterDrainPolicy).
const DRAIN_TIMEOUT_FLOOR: i64 = 0;
const DRAIN_TIMEOUT_CEILING: i64 = 5_400;
const DRAIN_TIMEOUT_DEFAULT: i64 = 3_600;
const ON_DRAIN_TIMEOUT_DEFAULT: &str = "Skip";

/// One instance group of a HyperPod cluster carrying the auto-patching configuration
/// `auto_patch`. `InstanceGroupName`, `InstanceCount`, `InstanceType` and `ExecutionRole`
/// are the group's required members (smithy_query
/// shape=ClusterInstanceGroupSpecification).
fn instance_group(name: &str, auto_patch: Value) -> Value {
    json!({
        "InstanceGroupName": name,
        "InstanceCount": 1,
        "InstanceType": "ml.c5.xlarge",
        "ExecutionRole": format!("arn:aws:iam::{ACCOUNT}:role/hyperpod-{name}"),
        "AutoPatchConfig": auto_patch,
    })
}

/// A deployment configuration carrying the `MaximumBatchSize` the `DrainFirst` strategy
/// requires.
fn deployment_config() -> Value {
    json!({
        "RollingUpdatePolicy": {
            "MaximumBatchSize": { "Type": "INSTANCE_COUNT", "Value": 1 },
        },
    })
}

/// The auto-patching detail the one group of `described` reports.
fn auto_patch_detail(case: &str, described: &Value) -> Value {
    described
        .get("InstanceGroups")
        .and_then(Value::as_array)
        .and_then(|groups| groups.first())
        .and_then(|group| group.get("AutoPatchConfig"))
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an AutoPatchConfig in {described}"))
}

/// RULE: the window automatic patching waits for an instance to become idle is reported for
/// the strategies that wait — the window the group declared, or the documented default when
/// it declared none — and is reported for no other strategy.
#[tokio::test]
async fn the_idle_wait_window_is_reported_for_the_strategies_that_wait_for_an_idle_instance() {
    let emulator = Emulator::new();

    // Rows differ along what the rule generalises over: which strategy the group patches
    // under, and where the declared window sits in its modelled range (absent, the
    // published floor, between the bounds, the published ceiling).
    let rows: Vec<(&str, Value, Option<i64>)> = vec![
        (
            "when-idle-no-window",
            json!({ "PatchingStrategy": "WhenIdle" }),
            Some(IDLE_WAIT_WINDOW_DEFAULT),
        ),
        (
            "when-idle-at-the-floor",
            json!({
                "PatchingStrategy": "WhenIdle",
                "IdleWaitWindowInSeconds": IDLE_WAIT_WINDOW_FLOOR,
            }),
            Some(IDLE_WAIT_WINDOW_FLOOR),
        ),
        (
            "when-all-idle-between-the-bounds",
            json!({
                "PatchingStrategy": "WhenAllIdle",
                "IdleWaitWindowInSeconds": 7_200,
            }),
            Some(7_200),
        ),
        (
            "when-all-idle-at-the-ceiling",
            json!({
                "PatchingStrategy": "WhenAllIdle",
                "IdleWaitWindowInSeconds": IDLE_WAIT_WINDOW_CEILING,
            }),
            Some(IDLE_WAIT_WINDOW_CEILING),
        ),
        (
            "when-all-idle-no-window",
            json!({ "PatchingStrategy": "WhenAllIdle" }),
            Some(IDLE_WAIT_WINDOW_DEFAULT),
        ),
        (
            // The strategy that drains an instance rather than waiting for it to go idle
            // is not governed by the window, even when a request declares one.
            "drain-first-with-a-declared-window",
            json!({
                "PatchingStrategy": "DrainFirst",
                "IdleWaitWindowInSeconds": IDLE_WAIT_WINDOW_FLOOR,
                "DeploymentConfig": deployment_config(),
            }),
            None,
        ),
    ];

    for (case, auto_patch, expected) in rows {
        let cluster = format!("idle-{case}");
        emulator
            .ok(
                "CreateCluster",
                &json!({
                    "ClusterName": cluster,
                    "InstanceGroups": [instance_group("workers", auto_patch)],
                }),
            )
            .await;

        let described = emulator
            .ok("DescribeCluster", &json!({ "ClusterName": cluster }))
            .await;
        let detail = auto_patch_detail(case, &described);
        let reported = detail.get("IdleWaitWindowInSeconds").and_then(Value::as_i64);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected IdleWaitWindowInSeconds {expected:?}, got {detail:?}"
        );
    }
}

/// RULE: the policy an instance's pods are evicted under is reported for the strategy that
/// drains them — each member as the group declared it, or that member's documented default
/// when it declared none — and is reported for no other strategy.
#[tokio::test]
async fn the_drain_policy_is_reported_for_the_strategy_that_evicts_pods() {
    let emulator = Emulator::new();

    // Rows differ along what the rule generalises over: which strategy the group patches
    // under, which members of the policy it declared, and where a declared timeout sits in
    // its modelled range (the published floor, between the bounds, the published ceiling).
    let rows: Vec<(&str, Value, Option<Value>)> = vec![
        (
            "drain-first-no-policy",
            json!({
                "PatchingStrategy": "DrainFirst",
                "DeploymentConfig": deployment_config(),
            }),
            Some(json!({
                "DrainTimeoutInSeconds": DRAIN_TIMEOUT_DEFAULT,
                "OnDrainTimeout": ON_DRAIN_TIMEOUT_DEFAULT,
            })),
        ),
        (
            "drain-first-at-the-timeout-floor-forcing",
            json!({
                "PatchingStrategy": "DrainFirst",
                "DeploymentConfig": deployment_config(),
                "DrainPolicy": {
                    "DrainTimeoutInSeconds": DRAIN_TIMEOUT_FLOOR,
                    "OnDrainTimeout": "Force",
                },
            }),
            Some(json!({
                "DrainTimeoutInSeconds": DRAIN_TIMEOUT_FLOOR,
                "OnDrainTimeout": "Force",
            })),
        ),
        (
            "drain-first-at-the-timeout-ceiling-without-an-action",
            json!({
                "PatchingStrategy": "DrainFirst",
                "DeploymentConfig": deployment_config(),
                "DrainPolicy": { "DrainTimeoutInSeconds": DRAIN_TIMEOUT_CEILING },
            }),
            Some(json!({
                "DrainTimeoutInSeconds": DRAIN_TIMEOUT_CEILING,
                "OnDrainTimeout": ON_DRAIN_TIMEOUT_DEFAULT,
            })),
        ),
        (
            "drain-first-with-an-action-and-no-timeout",
            json!({
                "PatchingStrategy": "DrainFirst",
                "DeploymentConfig": deployment_config(),
                "DrainPolicy": { "OnDrainTimeout": "Force" },
            }),
            Some(json!({
                "DrainTimeoutInSeconds": DRAIN_TIMEOUT_DEFAULT,
                "OnDrainTimeout": "Force",
            })),
        ),
        (
            "when-idle-declares-a-policy-that-governs-nothing",
            json!({
                "PatchingStrategy": "WhenIdle",
                "DrainPolicy": { "OnDrainTimeout": "Force" },
            }),
            None,
        ),
        (
            "when-all-idle-declares-no-policy",
            json!({ "PatchingStrategy": "WhenAllIdle" }),
            None,
        ),
    ];

    for (case, auto_patch, expected) in rows {
        let cluster = format!("drain-{case}");
        emulator
            .ok(
                "CreateCluster",
                &json!({
                    "ClusterName": cluster,
                    "InstanceGroups": [instance_group("workers", auto_patch)],
                    // "Available only for clusters that use Amazon EKS as the
                    // orchestrator" (`ClusterPatchingStrategy`'s `DrainFirst`).
                    "Orchestrator": {
                        "Eks": {
                            "ClusterArn": format!(
                                "arn:aws:eks:us-east-1:{ACCOUNT}:cluster/hyperpod-eks"
                            ),
                        },
                    },
                }),
            )
            .await;

        let described = emulator
            .ok("DescribeCluster", &json!({ "ClusterName": cluster }))
            .await;
        let detail = auto_patch_detail(case, &described);
        assert_eq!(
            detail.get("DrainPolicy").cloned(),
            expected,
            "case {case:?}: expected DrainPolicy {expected:?}, got {detail:?}"
        );
    }
}
