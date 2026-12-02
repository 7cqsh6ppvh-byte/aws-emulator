// SPDX-License-Identifier: CC0-1.0

//! What the ROWS of the published Kubernetes version calendar carry, read end to
//! end over the same `MultiServiceRouter` the production binary mounts.
//!
//! The RULE under test: a row of a published catalog carries the published values
//! and nothing else — every entry of the provisioned control-plane tier table the
//! service publishes figures for, with those figures, and NO entry it publishes no
//! figures for; and, for each component parameter, the published window an
//! override may be chosen from, whose floor is the smallest value a control plane
//! may be configured with rather than a repetition of the parameter's default. A
//! caller sizes and configures a control plane out of these numbers, so a tier
//! reached by doubling the tier below, or a window whose floor is its own default,
//! tells it a capacity nobody published and a value it may not set.
//!
//! The assertions run over a TABLE: every row the calendar publishes (read both as
//! a client first reads it and widened to the whole publication), crossed with
//! every tier the row publishes and with every parameter the catalog publishes a
//! window for — an integer, and two single-unit durations — so the rule is
//! asserted over the published surface rather than over the one row and the one
//! parameter a recorded request named. `control_plane_scaling_tier_capabilities.rs`
//! and `control_plane_component_constraints.rs` assert the same two tables from
//! the figures' side; this suite asserts them from the ROW's: what a client reads
//! off one `ClusterVersionInformation`, including that the window a tier's
//! overrides state is the window the version states.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, Answer};

/// The Region every read below is served from; a publication is the same in each.
const REGION: &str = "ap-southeast-2";

/// The provisioned control-plane tiers the published tier table states figures
/// for, as `(tierName, apiRequestConcurrency, podSchedulingRatePerSecond,
/// clusterDatabaseSizeGb)`.
///
/// SOURCE: the provisioned control-plane tier table the Amazon EKS User Guide
/// publishes ("Provisioned control plane"), which `crate::state`'s
/// `CONTROL_PLANE_SCALING_TIERS` carries. `tier-4xl` is published at 8,001
/// concurrent requests rather than at a doubling of the tier below, so no row's
/// figures can be computed from its neighbour's.
const PUBLISHED_TIERS: &[(&str, i64, i64, i64)] = &[
    ("tier-xl", 2_000, 167, 16),
    ("tier-2xl", 4_000, 334, 32),
    ("tier-4xl", 8_001, 668, 64),
];

/// A tier name `ProvisionedControlPlaneTier` declares that the published table
/// states no figures for, so no row publishes it
/// (`smithy_query(query="shape", shape="ProvisionedControlPlaneTier")` gives
/// `standard | tier-xl | tier-2xl | tier-4xl | tier-8xl`; `standard` is the tier a
/// cluster runs on when it asks for no provisioned control plane).
const UNPUBLISHED_TIERS: &[&str] = &["standard", "tier-8xl"];

/// The published window of each component parameter, as `(the member path under a
/// component configuration, defaultValue, constraints.min, constraints.max)`, each
/// written as the JSON value the row carries.
///
/// SOURCE: the per-version control-plane configuration limits Amazon EKS publishes
/// for the pod garbage collector, the horizontal pod autoscaler and the API
/// server's event retention (`crate::state`'s `TERMINATED_POD_GC_THRESHOLD_MIN`
/// and the constants beside it). The rows span both kinds of parameter the catalog
/// publishes a window for — an integer and two single-unit durations — and the
/// event-retention row is one no issue cited.
const PUBLISHED_WINDOWS: &[(&[&str], &str, &str, &str)] = &[
    (
        &[
            "kubeControllerManagerConfig",
            "podGcControllerConfig",
            "terminatedPodGcThreshold",
        ],
        "12500",
        "10000",
        "12500",
    ),
    (
        &[
            "kubeControllerManagerConfig",
            "horizontalPodAutoscalerControllerConfig",
            "horizontalPodAutoscalerSyncPeriod",
        ],
        "\"15s\"",
        "\"10s\"",
        "\"15s\"",
    ),
    (&["kubeApiServerConfig", "eventTtl"], "\"60m\"", "\"10m\"", "\"60m\""),
];

async fn get(router: &MultiServiceRouter, uri: &str) -> Answer {
    let answer = call(router, REGION, "GET", uri, "").await;
    assert_eq!(
        answer.status, 200,
        "setup GET {uri}: expected HTTP 200, got {} ({:?})",
        answer.status, answer.body
    );
    answer
}

fn text(value: &serde_json::Value, member: &str) -> String {
    value[member].as_str().unwrap_or_default().to_string()
}

/// The value at a member path inside one component-configuration table.
fn at<'a>(config: &'a serde_json::Value, path: &[&str]) -> &'a serde_json::Value {
    let mut cursor = config;
    for step in path {
        cursor = &cursor[*step];
    }
    cursor
}

/// Every row the calendar publishes for `query`.
async fn version_rows(router: &MultiServiceRouter, query: &str) -> Vec<serde_json::Value> {
    let uri = if query.is_empty() {
        "/cluster-versions".to_string()
    } else {
        format!("/cluster-versions?{query}")
    };
    let answer = get(router, &uri).await;
    let rows = answer.body["clusterVersions"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {query:?}: expected a clusterVersions list, got {:?}",
                answer.body
            )
        })
        .clone();
    assert!(
        !rows.is_empty(),
        "case {query:?}: the calendar must publish its rows, got {:?}",
        answer.body
    );
    rows
}

// ---------------------------------------------------------------------------
// RULE: every row publishes the control-plane scaling tiers the published tier
// table states figures for, with those figures, and no tier it states none for.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_published_version_row_publishes_the_tiers_the_table_states_figures_for() {
    let router = emulator();

    // Rows: the calendar as a client first reads it, and widened to the whole
    // publication — the tier table is the service's, so it is the same on each row
    // either read reports.
    for query in ["", "includeAll=true"] {
        for row in version_rows(&router, query).await {
            let case = format!("{query:?}/{}", text(&row, "clusterVersion"));
            let tiers = row["controlPlaneScalingTiers"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!("case {case}: expected a controlPlaneScalingTiers list, got {row:?}")
                })
                .clone();
            let published: BTreeMap<String, (i64, i64, i64)> = tiers
                .iter()
                .map(|tier| {
                    let read = |member: &str| {
                        tier[member].as_i64().unwrap_or_else(|| {
                            panic!("case {case}: expected an integer {member}, got {tier:?}")
                        })
                    };
                    (
                        text(tier, "tierName"),
                        (
                            read("apiRequestConcurrency"),
                            read("podSchedulingRatePerSecond"),
                            read("clusterDatabaseSizeGb"),
                        ),
                    )
                })
                .collect();
            let expected: BTreeMap<String, (i64, i64, i64)> = PUBLISHED_TIERS
                .iter()
                .map(|(name, concurrency, pods, database)| {
                    ((*name).to_string(), (*concurrency, *pods, *database))
                })
                .collect();
            assert_eq!(
                published, expected,
                "case {case}: expected the tiers the published table states figures for, with \
                 those figures, got {published:?}"
            );
            for unpublished in UNPUBLISHED_TIERS {
                assert!(
                    !published.contains_key(*unpublished),
                    "case {case}/{unpublished}: the published table states no figures for this \
                     tier, so no row publishes it, got {published:?}"
                );
            }
            // The tier list stays inside the bound the model states for it
            // (`ControlPlaneScalingTierList` is @length 0..10).
            assert!(
                tiers.len() <= 10,
                "case {case}: the published tier list stays inside the modelled bound, got {}",
                tiers.len()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// RULE: every row publishes, for each component parameter, the window an
// override may be chosen from — floor, ceiling and the default inside them — and
// a tier's overrides state that same published window, so a caller reads one
// window whichever of the two it looks at.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_published_version_row_publishes_the_component_windows() {
    let router = emulator();

    for query in ["", "includeAll=true"] {
        for row in version_rows(&router, query).await {
            let version = text(&row, "clusterVersion");
            let tiers = row["controlPlaneScalingTiers"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!("case {version}: expected a controlPlaneScalingTiers list, got {row:?}")
                })
                .clone();

            // The tables one row carries: the version's own, and the overrides of
            // every tier it publishes.
            let mut tables: Vec<(String, serde_json::Value)> = vec![(
                "controlPlaneComponentConfig".to_string(),
                row["controlPlaneComponentConfig"].clone(),
            )];
            for tier in &tiers {
                tables.push((
                    text(tier, "tierName"),
                    tier["controlPlaneComponentConfigOverrides"].clone(),
                ));
            }

            for (table, config) in tables {
                for (path, default_value, floor, ceiling) in PUBLISHED_WINDOWS {
                    let parameter = at(&config, path);
                    let case = format!("{query:?}/{version}/{table}/{}", path.join("."));
                    assert_eq!(
                        parameter["defaultValue"].to_string(),
                        *default_value,
                        "case {case}: expected the published default {default_value}, got {:?}",
                        parameter["defaultValue"]
                    );
                    assert_eq!(
                        parameter["constraints"]["min"].to_string(),
                        *floor,
                        "case {case}: expected the published floor {floor}, got {:?}",
                        parameter["constraints"]["min"]
                    );
                    assert_eq!(
                        parameter["constraints"]["max"].to_string(),
                        *ceiling,
                        "case {case}: expected the published ceiling {ceiling}, got {:?}",
                        parameter["constraints"]["max"]
                    );
                    // The floor is the smallest value a control plane may be
                    // configured with, so it is BELOW the value a control plane
                    // runs with unasked rather than that value repeated.
                    assert_ne!(
                        parameter["constraints"]["min"].to_string(),
                        parameter["constraints"]["max"].to_string(),
                        "case {case}: the published window's floor is the smallest value a \
                         cluster may be configured with, not its default, got {:?}",
                        parameter["constraints"]
                    );
                }
            }
        }
    }
}
