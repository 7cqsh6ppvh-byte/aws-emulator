// SPDX-License-Identifier: CC0-1.0

//! The provisioned control-plane scaling tiers the Kubernetes version catalog
//! publishes, and the control-plane component configuration each tier reports.

use super::*;

/// The provisioned control-plane scaling tiers this service publishes, as
/// `(tierName, apiRequestConcurrency, podSchedulingRatePerSecond,
/// clusterDatabaseSizeGb)`.
///
/// `ClusterVersionInformation$controlPlaneScalingTiers` is "The available
/// provisioned control plane scaling tiers and their capabilities for this
/// Kubernetes version", bounded by the model at 0..10 entries. The tier NAMES are
/// the members of `ProvisionedControlPlaneTier`
/// (`smithy_query query="shape" shape="ProvisionedControlPlaneTier"`:
/// `standard | tier-xl | tier-2xl | tier-4xl | tier-8xl`) — the same enum
/// `ControlPlaneScalingConfig$tier` accepts, so a caller can feed a tier name
/// this catalog publishes straight back into `CreateCluster`. `standard` is the
/// tier a cluster runs on when it asks for NO provisioned control plane, so it is
/// not one of the provisioned tiers published here; the four provisioned members
/// are published in the enum's own order, which is ascending capability.
///
/// The capabilities come from the provisioned control-plane tier table Amazon EKS
/// publishes for its provisioned control planes: `tier-xl` serves 2,000 concurrent
/// API requests and schedules 167 pods a second, `tier-2xl` 4,000 concurrent
/// requests and 283 pods a second, and `tier-4xl` 8,001 concurrent requests and
/// 400 pods a second — NEITHER the request concurrency NOR the pod-scheduling rate
/// a doubling of the tier below, which is what the recorded wire corpus reports
/// for them (`simparity-wire-aws-v1`, the unfiltered `DescribeClusterVersions`
/// read of the `eks-catalog-describe-cluster-versions` trajectory, quoted in
/// `issues/things-that-now-work/20261127T102354Z-eks-read-only-catalog-reads-regress-add-on.md`).
/// A caller SIZES a control plane from a tier's three numbers, so a rate reached
/// by multiplying the tier below advertises a capacity nobody published.
///
/// That table is what this catalog publishes, so the tiers published here are the
/// ones it states figures for and NO OTHERS. A tier name the model declares beside
/// these (`ProvisionedControlPlaneTier` also carries `tier-8xl`) stays a
/// `ControlPlaneScalingConfig$tier` a cluster may ask for — the enum is the
/// model's, this table is the publication's.
pub(super) const CONTROL_PLANE_SCALING_TIERS: &[(&str, i32, i32, i32)] = &[
    ("tier-xl", 2_000, 167, 16),
    ("tier-2xl", 4_000, 283, 32),
    ("tier-4xl", 8_001, 400, 64),
];

/// The component configuration a PROVISIONED control plane publishes as its
/// tier's `controlPlaneComponentConfigOverrides` ("The control plane component
/// configuration overrides specific to this scaling tier").
///
/// An OVERRIDE is published for the parameters a provisioned control plane
/// changes and for NO OTHERS: a tier that changes nothing about a component
/// publishes no override for that component at all, which is why the API server's
/// and the scheduler's configuration is absent here — a caller on that tier reads
/// the version's own published window for them
/// ([`control_plane_component_config`]). What a provisioned control plane does
/// change is the controller manager's two windows, each WIDENED below the floor
/// the Kubernetes version publishes
/// ([`PROVISIONED_TERMINATED_POD_GC_THRESHOLD_MIN`] and
/// [`PROVISIONED_HPA_SYNC_PERIOD_MIN`]) while keeping the default a control plane
/// runs with and the ceiling the version publishes, so a caller on a provisioned
/// tier may choose from a wider window than one on the standard control plane.
///
/// This override takes no tier: the recorded read states these figures for the
/// smallest provisioned tier, so EVERY tier publishes that same override until a
/// recording states a figure of its own for a larger one. Which parameters a tier
/// overrides is published data, and a per-tier figure reached by scaling this one
/// would be a window nobody published.
pub(super) fn control_plane_tier_overrides() -> ControlPlaneConfigInfo {
    ControlPlaneConfigInfo {
        kube_api_server_config: None,
        kube_scheduler_config: None,
        kube_controller_manager_config: Some(KubeControllerManagerVersionConfig {
            pod_gc_controller_config: Some(PodGcControllerVersionConfig {
                terminated_pod_gc_threshold: Some(IntegerParameterConfig {
                    default_value: Some(DEFAULT_TERMINATED_POD_GC_THRESHOLD),
                    constraints: Some(IntegerConstraints {
                        min: Some(PROVISIONED_TERMINATED_POD_GC_THRESHOLD_MIN),
                        max: Some(TERMINATED_POD_GC_THRESHOLD_MAX),
                    }),
                }),
            }),
            horizontal_pod_autoscaler_controller_config: Some(
                HorizontalPodAutoscalerControllerVersionConfig {
                    horizontal_pod_autoscaler_sync_period: Some(DurationParameterConfig {
                        default_value: Some(DEFAULT_HPA_SYNC_PERIOD.to_string()),
                        constraints: Some(DurationConstraints {
                            min: Some(PROVISIONED_HPA_SYNC_PERIOD_MIN.to_string()),
                            max: Some(HPA_SYNC_PERIOD_MAX.to_string()),
                        }),
                    }),
                },
            ),
        }),
    }
}

/// The provisioned control-plane scaling tiers, as the modelled shape.
///
/// Each tier reports the configuration a control plane on it is configured
/// WITHIN as its `controlPlaneComponentConfigOverrides`
/// ([`control_plane_tier_overrides`]): the parameters that tier changes from the
/// Kubernetes version's own published configuration, and nothing else, so a
/// caller reading a tier learns what moves when a cluster runs on it rather than
/// a second copy of the version's whole table.
pub(super) fn control_plane_scaling_tiers() -> Vec<ControlPlaneScalingTierInfo> {
    CONTROL_PLANE_SCALING_TIERS
        .iter()
        .map(
            |(tier_name, api_request_concurrency, pod_scheduling_rate, database_size_gb)| {
                ControlPlaneScalingTierInfo {
                    tier_name: Some((*tier_name).to_string()),
                    api_request_concurrency: Some(*api_request_concurrency),
                    pod_scheduling_rate_per_second: Some(*pod_scheduling_rate),
                    cluster_database_size_gb: Some(*database_size_gb),
                    control_plane_component_config_overrides: Some(control_plane_tier_overrides()),
                }
            },
        )
        .collect()
}
