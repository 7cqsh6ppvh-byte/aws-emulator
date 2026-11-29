// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the two members an endpoint reports off the CONFIGURATION it
//! is serving: the cross-Region traffic cap the configuration sets, and the accelerator
//! partition layout each of its production variants declares.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, on the
//! harness `tests/all/inference_deployment_lifecycle.rs` owns, so what these tests exercise
//! is what a real SDK client gets.
//!
//! The rules under test, each over a TABLE of inputs rather than one recorded call:
//!
//! * `DescribeEndpointConfig` reports the cross-Region traffic cap its create set, and a
//!   configuration that set none reports none;
//! * an endpoint reports the cap of the configuration it is serving, and reports the
//!   accelerator partition layout of each variant as that configuration declared it.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::inference_deployment_lifecycle::{primary_container, str_field, Emulator};

/// How long an endpoint is polled for before a case fails, and how often it is looked at.
/// What is waited for is the CONDITION, re-read in a loop, so a loaded host cannot fail a
/// case the clock would have served; the budget is far longer than any span this state
/// gives a deployment.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
const SETTLE_POLL: Duration = Duration::from_millis(20);

/// The model the variants of this suite host.
const MODEL: &str = "cap-model";

/// `CrossRegionTrafficConfig`'s bounds: `MaxInvocationsPerSecondPerInstance` is
/// `@range(1..10000)` and `MaxCrossRegionPercentPerEndpoint` is `@range(1..100)`
/// (smithy_query shape=CrossRegionTrafficConfig).
const MAX_INVOCATIONS_CEILING: i64 = 10_000;
const MAX_PERCENT_CEILING: i64 = 100;

/// A cross-Region traffic cap of `invocations` per instance and `percent` of the endpoint.
fn cap(invocations: i64, percent: i64) -> Value {
    json!({
        "MaxInvocationsPerSecondPerInstance": invocations,
        "MaxCrossRegionPercentPerEndpoint": percent,
    })
}

/// The caps a row of these rules sets, differing along what the rules generalise over:
/// whether a cap is set at all, and where in each member's modelled range it sits (the
/// published floor, a value between the bounds, and the published ceiling).
fn cap_rows() -> Vec<(&'static str, Option<Value>)> {
    vec![
        ("no-cap", None),
        ("both-at-the-floor", Some(cap(1, 1))),
        ("between-the-bounds", Some(cap(250, 42))),
        (
            "both-at-the-ceiling",
            Some(cap(MAX_INVOCATIONS_CEILING, MAX_PERCENT_CEILING)),
        ),
        (
            "invocations-at-the-ceiling-with-the-floor-percent",
            Some(cap(MAX_INVOCATIONS_CEILING, 1)),
        ),
    ]
}

/// One production variant hosting [`MODEL`], with `extra`'s members laid over it.
fn variant(extra: Value) -> Value {
    let mut built = json!({
        "VariantName": "AllTraffic",
        "ModelName": MODEL,
        "InitialInstanceCount": 1,
        "InstanceType": "ml.m5.large",
    });
    for (member, value) in extra.as_object().expect("a JSON object of extra members") {
        built[member.as_str()] = value.clone();
    }
    built
}

/// Register [`MODEL`], so a configuration naming it is admitted.
async fn given_model(emulator: &Emulator) {
    emulator
        .ok(
            "CreateModel",
            &json!({ "ModelName": MODEL, "PrimaryContainer": primary_container("demo:1") }),
        )
        .await;
}

/// Create the configuration `name` with one variant carrying `variant_extra`, and the cap
/// `cap` when one is set.
async fn given_config(emulator: &Emulator, name: &str, cap: Option<&Value>, variant_extra: Value) {
    let mut body = json!({
        "EndpointConfigName": name,
        "ProductionVariants": [variant(variant_extra)],
    });
    if let Some(cap) = cap {
        body["CrossRegionTrafficConfig"] = cap.clone();
    }
    emulator.ok("CreateEndpointConfig", &body).await;
}

/// Read `endpoint` until it reports `InService`, answering that reading — the wait is on
/// the CONDITION, never on a span, so a slow host cannot fail a case the clock would serve.
async fn serving(emulator: &Emulator, case: &str, endpoint: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    let body = json!({ "EndpointName": endpoint });
    loop {
        let read = emulator.ok("DescribeEndpoint", &body).await;
        if str_field(&read, "EndpointStatus") == "InService" {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the endpoint never reached InService; last read {read}"
        );
        tokio::time::sleep(SETTLE_POLL).await;
    }
}

/// RULE: an endpoint configuration reports the cross-Region traffic cap its create set,
/// member for member, and a configuration whose create set none reports none at all.
#[tokio::test]
async fn an_endpoint_configuration_reports_the_cross_region_cap_its_create_set() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    for (case, cap) in cap_rows() {
        let config = format!("config-{case}");
        given_config(&emulator, &config, cap.as_ref(), json!({})).await;

        let described = emulator
            .ok(
                "DescribeEndpointConfig",
                &json!({ "EndpointConfigName": config }),
            )
            .await;
        assert_eq!(
            described.get("CrossRegionTrafficConfig").cloned(),
            cap,
            "case {case:?}: expected CrossRegionTrafficConfig {cap:?}, got {described:?}"
        );
    }
}

/// RULE: an endpoint reports the cross-Region traffic cap of the configuration it is
/// serving — the one the configuration set, or none when that configuration sets none.
#[tokio::test]
async fn an_endpoint_reports_the_cap_of_the_configuration_it_serves() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    for (case, cap) in cap_rows() {
        let config = format!("served-config-{case}");
        let endpoint = format!("served-{case}");
        given_config(&emulator, &config, cap.as_ref(), json!({})).await;
        emulator
            .ok(
                "CreateEndpoint",
                &json!({ "EndpointName": endpoint, "EndpointConfigName": config }),
            )
            .await;

        let described = serving(&emulator, case, &endpoint).await;
        assert_eq!(
            described.get("CrossRegionTrafficConfig").cloned(),
            cap,
            "case {case:?}: expected CrossRegionTrafficConfig {cap:?}, got {described:?}"
        );
    }
}

/// RULE: a variant's accelerator partition layout is reported "as you provided it when you
/// created the variant, without normalization" — the same profiles, in the same order, and
/// no layout member at all for a variant that declared none.
#[tokio::test]
async fn a_variant_reports_the_accelerator_partition_layout_as_declared() {
    let emulator = Emulator::new();
    given_model(&emulator).await;

    // Rows differ along what the rule generalises over: whether a layout is declared, how
    // many profiles one layout carries, whether a profile is repeated, the order the
    // profiles sit in, and how many layouts the variant declares. The profile names are
    // the ones `AcceleratorPartitionLayout$AcceleratorPartitionTypes` documents
    // (smithy_query shape=AcceleratorPartitionLayout).
    let rows: Vec<(&str, Option<Value>)> = vec![
        ("no-layout", None),
        (
            "one-profile",
            Some(json!([{ "AcceleratorPartitionTypes": ["mig-3g.40gb"] }])),
        ),
        (
            "two-profiles",
            Some(json!([{
                "AcceleratorPartitionTypes": ["mig-3g.40gb", "mig-4g.40gb"],
            }])),
        ),
        (
            "the-same-two-profiles-in-the-other-order",
            Some(json!([{
                "AcceleratorPartitionTypes": ["mig-4g.40gb", "mig-3g.40gb"],
            }])),
        ),
        (
            "a-repeated-profile",
            Some(json!([{
                "AcceleratorPartitionTypes": ["mig-3g.40gb", "mig-3g.40gb"],
            }])),
        ),
        (
            "two-layouts",
            Some(json!([
                { "AcceleratorPartitionTypes": ["mig-3g.40gb"] },
                { "AcceleratorPartitionTypes": ["mig-4g.40gb", "mig-1g.10gb"] },
            ])),
        ),
    ];

    for (case, layouts) in rows {
        let config = format!("layout-config-{case}");
        let endpoint = format!("layout-{case}");
        let extra = match layouts.as_ref() {
            None => json!({}),
            Some(layouts) => json!({ "AcceleratorPartitionLayouts": layouts }),
        };
        given_config(&emulator, &config, None, extra).await;
        emulator
            .ok(
                "CreateEndpoint",
                &json!({ "EndpointName": endpoint, "EndpointConfigName": config }),
            )
            .await;

        let described = serving(&emulator, case, &endpoint).await;
        let reported = described
            .get("ProductionVariants")
            .and_then(Value::as_array)
            .and_then(|variants| variants.first())
            .unwrap_or_else(|| panic!("case {case:?}: expected a production variant in {described}"));
        assert_eq!(
            reported.get("AcceleratorPartitionLayouts").cloned(),
            layouts,
            "case {case:?}: expected AcceleratorPartitionLayouts {layouts:?}, got {reported:?}"
        );
    }
}
