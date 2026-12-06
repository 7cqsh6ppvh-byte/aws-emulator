// SPDX-License-Identifier: CC0-1.0

//! What this service REPORTS when nothing was written, and what it REFUSES to write.
//!
//! Two rules, each asserted over a table of inputs rather than one recorded call:
//!
//! 1. A response member the service always reports — a COUNT or a LIST — is reported
//!    whatever its value: `GetEnrollmentStatus$numberOfMemberAccountsOptedIn` is `0` when
//!    no member account is opted in, and `GetEffectiveRecommendationPreferences`'
//!    `utilizationPreferences` / `preferredResources` are lists carrying the service's
//!    documented default when no stored preference sets them, exactly as `lookBackPeriod`
//!    carries `DAYS_14`.
//! 2. `PutRecommendationPreferences` refuses, with `InvalidParameterValueException`
//!    (HTTP 400) and BEFORE touching the store, a preference set for a `resourceType` the
//!    service does not support that preference for — so nothing a refused request named is
//!    readable afterwards.
//! 3. The same refusal, for a utilization preference whose metric parameter is not one the
//!    model lists for the `metricName` it is set on: `headroom` publishes a value list per
//!    metric and `threshold` publishes one metric only, so which values a parameter is
//!    admitted from depends on the metric it customizes.
//! 4. The same refusal, for a `ResourceArn` scope whose value names a resource of a resource
//!    type other than the one the request asks for: a resource-level preference is the
//!    preference OF the resource its scope value names, so a scope naming some other type's
//!    resource states a preference nothing can inherit.
//!
//! Every call goes through the shared wire harness (`tests/all/harness.rs`), i.e. the same
//! `MultiServiceRouter::dispatch` the emulator's front door uses, so what is asserted here
//! is what a client sees.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::ops::types::{
    CUSTOMIZABLE_METRIC_HEADROOM_VALUES, CUSTOMIZABLE_METRIC_NAME_VALUES,
    CUSTOMIZABLE_METRIC_THRESHOLD_VALUES,
};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state::{
    DEFAULT_LOOK_BACK_PERIOD, RESOURCE_ARN_SCOPE_RESOURCE_TYPE_MESSAGE,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;

use crate::harness::{
    auto_scaling_group_arn, call, effective_for, emulator, error_code, instance_arn, opt_in,
};

/// The documented default utilization preferences, from
/// `PutRecommendationPreferences$utilizationPreferences`: "When this preference isn't
/// specified, we use the following default values. CPU utilization: `P99_5` for threshold,
/// `PERCENT_20` for headroom. Memory utilization: `PERCENT_20` for headroom" — and "the
/// threshold setting isn't available for memory utilization".
fn default_utilization_preferences() -> Value {
    json!([
        {
            "metricName": "CpuUtilization",
            "metricParameters": {"threshold": "P99_5", "headroom": "PERCENT_20"},
        },
        {"metricName": "MemoryUtilization", "metricParameters": {"headroom": "PERCENT_20"}},
    ])
}

/// Every Amazon EC2 instance type whose name begins with `prefix`, read from the Amazon EC2
/// model's own `InstanceType` value set — the catalog a preferred-resource value is resolved
/// against — in the order the service reports candidates in. The empty prefix therefore names
/// every instance type.
fn instance_types_starting_with(prefix: &str) -> Vec<String> {
    let mut named: Vec<String> = ec2::ops::types::INSTANCE_TYPE_VALUES
        .iter()
        .filter(|instance_type| instance_type.starts_with(prefix))
        .map(|instance_type| (*instance_type).to_string())
        .collect();
    named.sort();
    named
}

/// Every Amazon EC2 instance type except the ones named — the candidates an exclude-only
/// preference leaves.
fn every_instance_type_except(excluded: &[&str]) -> Vec<String> {
    instance_types_starting_with("")
        .into_iter()
        .filter(|instance_type| !excluded.contains(&instance_type.as_str()))
        .collect()
}

/// The documented default preferred resources: the one name the service supports
/// ("Compute Optimizer only supports the customization of `Ec2InstanceTypes`") including
/// every candidate and excluding none, because `PreferredResource$excludeList` documents
/// that "if this isn't specified, all supported resources are included by default" — whose
/// `effectiveIncludeList`, "the expanded version of your preferred resource's include
/// list", is that catch-all resolved against the instance-type catalog.
fn default_preferred_resources() -> Value {
    json!([{
        "name": "Ec2InstanceTypes",
        "includeList": ["*"],
        "effectiveIncludeList": instance_types_starting_with(""),
        "excludeList": [],
    }])
}

/// `GetEnrollmentStatus` reports the opted-in member-account COUNT in every enrollment
/// state the account can be left in: zero member accounts opted in is the number `0`, not
/// an absent member a client cannot tell from "not reported".
#[tokio::test]
async fn enrollment_status_always_reports_the_opted_in_member_account_count() {
    let router = emulator();

    // Row 0 is the untouched account; the rest are every (status, includeMemberAccounts)
    // combination a client can send `UpdateEnrollmentStatus` (`Status` is settable only to
    // `Active` or `Inactive`), with the status that write answers for this emulator's
    // STANDALONE account: `includeMemberAccounts` enrolls "member accounts of the organization
    // if the account is the management account of an organization", which it is not, so those
    // rows are refused with 400 — and the count is reported after a refused write exactly as
    // after an accepted one.
    let rows: Vec<(&str, Option<&str>, bool, u16)> = vec![
        ("never enrolled", None, false, 0),
        ("Active with member accounts", Some("Active"), true, 400),
        ("Active without member accounts", Some("Active"), false, 200),
        ("Inactive with member accounts", Some("Inactive"), true, 400),
        (
            "Inactive without member accounts",
            Some("Inactive"),
            false,
            200,
        ),
    ];

    for (case, status, include_member_accounts, wanted) in rows {
        if let Some(status) = status {
            let (code, body) = call(
                &router,
                "UpdateEnrollmentStatus",
                json!({"status": status, "includeMemberAccounts": include_member_accounts}),
            )
            .await;
            assert_eq!(
                code, wanted,
                "case {case:?}: expected the update to answer {wanted}, got {code}: {body}"
            );
        }

        let (code, body) = call(&router, "GetEnrollmentStatus", json!({})).await;
        assert_eq!(code, 200, "case {case:?}: expected 200, got {code}: {body}");
        let count = &body["numberOfMemberAccountsOptedIn"];
        assert!(
            count.is_i64(),
            "case {case:?}: expected numberOfMemberAccountsOptedIn to be reported as an \
             integer, got {body}"
        );
        assert_eq!(
            count,
            &json!(0),
            "case {case:?}: no member account is opted in, so the count is 0, got {body}"
        );
    }
}

/// With nothing stored, the effective-preferences read still reports every list member,
/// carrying the service's documented default — for both ARN forms the operation accepts.
#[tokio::test]
async fn effective_preferences_report_documented_defaults_when_nothing_is_stored() {
    let router = emulator();
    opt_in(&router).await;

    // `utilizationPreferences` is "only available for the Amazon EC2 instance resource
    // type", so an Auto Scaling group has no default to report and gets an empty list;
    // `preferredResources` is available for both, so both get its default.
    let rows: Vec<(&str, String, Value)> = vec![
        (
            "ec2 instance",
            instance_arn("i-0123456789abcdef0"),
            default_utilization_preferences(),
        ),
        (
            "auto scaling group",
            auto_scaling_group_arn("web-tier"),
            json!([]),
        ),
    ];

    for (case, arn, wanted_utilization) in rows {
        let effective = effective_for(&router, &arn).await;
        assert!(
            effective["utilizationPreferences"].is_array(),
            "case {case:?}: utilizationPreferences must be reported as a list, got {effective}"
        );
        assert_eq!(
            effective["utilizationPreferences"], wanted_utilization,
            "case {case:?}: expected {wanted_utilization}, got {effective}"
        );
        assert_eq!(
            effective["preferredResources"],
            default_preferred_resources(),
            "case {case:?}: expected the default preferred resources, got {effective}"
        );
        assert_eq!(
            effective["lookBackPeriod"], "DAYS_14",
            "case {case:?}: expected the default look-back period, got {effective}"
        );
    }
}

/// A stored preference replaces the default it covers, and `effectiveIncludeList` is the
/// expansion of the include list against the instance-type catalog: the identity for a list
/// of concrete values, every candidate for the catch-all wildcard, the named family for a
/// narrower wildcard, and every candidate but the excluded ones when only an exclude list is
/// written.
#[tokio::test]
async fn a_stored_preference_replaces_the_default_the_effective_read_reports() {
    let instance = instance_arn("i-0abcdef1234567890");

    // (case, the preference written at the resource scope, the expected effective
    // projection of the member it sets)
    let rows: Vec<(&str, Value, &str, Value)> = vec![
        (
            "one utilization preference",
            json!({"utilizationPreferences": [{
                "metricName": "CpuUtilization",
                "metricParameters": {"threshold": "P90", "headroom": "PERCENT_30"},
            }]}),
            "utilizationPreferences",
            json!([{
                "metricName": "CpuUtilization",
                "metricParameters": {"threshold": "P90", "headroom": "PERCENT_30"},
            }]),
        ),
        (
            "two utilization preferences",
            json!({"utilizationPreferences": [
                {"metricName": "CpuUtilization", "metricParameters": {"threshold": "P95"}},
                {"metricName": "MemoryUtilization", "metricParameters": {"headroom": "PERCENT_10"}},
            ]}),
            "utilizationPreferences",
            json!([
                {"metricName": "CpuUtilization", "metricParameters": {"threshold": "P95"}},
                {"metricName": "MemoryUtilization", "metricParameters": {"headroom": "PERCENT_10"}},
            ]),
        ),
        (
            "concrete include list",
            json!({"preferredResources": [{
                "name": "Ec2InstanceTypes",
                "includeList": ["m5.large", "m5.xlarge"],
            }]}),
            "preferredResources",
            json!([{
                "name": "Ec2InstanceTypes",
                "includeList": ["m5.large", "m5.xlarge"],
                // Each exact value resolves to itself, in the catalog's own order.
                "effectiveIncludeList": ["m5.large", "m5.xlarge"],
            }]),
        ),
        (
            "catch-all wildcard include list",
            json!({"preferredResources": [{
                "name": "Ec2InstanceTypes",
                "includeList": ["*"],
            }]}),
            "preferredResources",
            json!([{
                "name": "Ec2InstanceTypes",
                "includeList": ["*"],
                "effectiveIncludeList": instance_types_starting_with(""),
            }]),
        ),
        (
            "narrower wildcard include list",
            json!({"preferredResources": [{
                "name": "Ec2InstanceTypes",
                "includeList": ["m5*"],
            }]}),
            "preferredResources",
            // `m5*` resolves to every instance type the catalog names under it.
            json!([{
                "name": "Ec2InstanceTypes",
                "includeList": ["m5*"],
                "effectiveIncludeList": instance_types_starting_with("m5"),
            }]),
        ),
        (
            "exclude list only",
            json!({"preferredResources": [{
                "name": "Ec2InstanceTypes",
                "excludeList": ["t2.micro"],
            }]}),
            "preferredResources",
            // No include list includes every candidate by default; the excluded exact type
            // is the one candidate taken out of it.
            json!([{
                "name": "Ec2InstanceTypes",
                "excludeList": ["t2.micro"],
                "effectiveIncludeList": every_instance_type_except(&["t2.micro"]),
            }]),
        ),
    ];

    for (case, preference, member, wanted) in rows {
        // A fresh emulator per row: what is asserted is this row's write, not the last.
        let router = emulator();
        opt_in(&router).await;

        let mut request = json!({
            "resourceType": "Ec2Instance",
            "scope": {"name": "ResourceArn", "value": instance},
        });
        for (field, value) in preference.as_object().expect("an object of preferences") {
            request[field] = value.clone();
        }
        let (status, body) = call(&router, "PutRecommendationPreferences", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {request} to be accepted, got {status}: {body}"
        );

        let effective = effective_for(&router, &instance).await;
        assert_eq!(
            effective[member], wanted,
            "case {case:?}: expected {member} {wanted}, got {effective}"
        );
        // The member this row did not write still reports its default, so one stored
        // preference does not blank the others.
        let untouched = if member == "preferredResources" {
            ("utilizationPreferences", default_utilization_preferences())
        } else {
            ("preferredResources", default_preferred_resources())
        };
        assert_eq!(
            effective[untouched.0], untouched.1,
            "case {case:?}: expected {} to keep its default {}, got {effective}",
            untouched.0, untouched.1
        );
    }
}

/// `PutRecommendationPreferences` refuses a preference the requested `resourceType` does
/// not support — with HTTP 400 and `InvalidParameterValueException` — and stores nothing;
/// the same preference for a resource type that supports it is accepted and readable back.
///
/// The rows below span every preference member whose documentation restricts the resource
/// types it may be set for, each on a type that supports it and on types that do not. The
/// `ResourceType` values are the model's own enum: AuroraDBClusterStorage |
/// AutoScalingGroup | EbsVolume | Ec2Instance | EcsService | Idle | LambdaFunction |
/// License | NotApplicable | RdsDBInstance.
#[tokio::test]
async fn put_refuses_a_preference_the_resource_type_does_not_support_and_stores_nothing() {
    let group = auto_scaling_group_arn("batch-tier");
    let group_scope = json!({"name": "ResourceArn", "value": group});

    // (case, accepted, the member the row sets, the request)
    let rows: Vec<(&str, bool, &str, Value)> = vec![
        // `inferredWorkloadTypes` is a status switch whose documentation states no
        // resource-type restriction and whose refusal names none, so the service accepts
        // it for every `ResourceType` — see
        // `a_status_switch_preference_is_settable_for_every_resource_type` in
        // `tests/all/unrestricted_preference_resource_types.rs` for the whole enum.
        // `enhancedInfrastructureMetrics` is restricted to the resource types whose
        // effective-preferences shape in the model carries it: the instance / Auto Scaling
        // group one and the Amazon Aurora and RDS database one.
        (
            "enhanced metrics on Ec2Instance",
            true,
            "enhancedInfrastructureMetrics",
            json!({"resourceType": "Ec2Instance", "enhancedInfrastructureMetrics": "Active"}),
        ),
        (
            "enhanced metrics on AutoScalingGroup",
            true,
            "enhancedInfrastructureMetrics",
            json!({
                "resourceType": "AutoScalingGroup",
                "scope": group_scope,
                "enhancedInfrastructureMetrics": "Active",
            }),
        ),
        (
            "enhanced metrics on RdsDBInstance",
            true,
            "enhancedInfrastructureMetrics",
            json!({"resourceType": "RdsDBInstance", "enhancedInfrastructureMetrics": "Inactive"}),
        ),
        (
            "enhanced metrics on AuroraDBClusterStorage",
            true,
            "enhancedInfrastructureMetrics",
            json!({
                "resourceType": "AuroraDBClusterStorage",
                "enhancedInfrastructureMetrics": "Active",
            }),
        ),
        (
            "enhanced metrics on EbsVolume",
            false,
            "enhancedInfrastructureMetrics",
            json!({"resourceType": "EbsVolume", "enhancedInfrastructureMetrics": "Inactive"}),
        ),
        (
            "enhanced metrics on Idle",
            false,
            "enhancedInfrastructureMetrics",
            json!({"resourceType": "Idle", "enhancedInfrastructureMetrics": "Active"}),
        ),
        (
            "inferred workload types on Ec2Instance",
            true,
            "inferredWorkloadTypes",
            json!({"resourceType": "Ec2Instance", "inferredWorkloadTypes": "Inactive"}),
        ),
        (
            "inferred workload types on NotApplicable",
            true,
            "inferredWorkloadTypes",
            json!({"resourceType": "NotApplicable", "inferredWorkloadTypes": "Active"}),
        ),
        // `savingsEstimationMode` is restricted to no resource type at all.
        (
            "savings estimation mode on License",
            true,
            "savingsEstimationMode",
            json!({"resourceType": "License", "savingsEstimationMode": "AfterDiscounts"}),
        ),
        // `externalMetricsPreference` "can only be set for the Ec2Instance resource type".
        (
            "external metrics on Ec2Instance",
            true,
            "externalMetricsPreference",
            json!({
                "resourceType": "Ec2Instance",
                "externalMetricsPreference": {"source": "Datadog"},
            }),
        ),
        (
            "external metrics on RdsDBInstance",
            false,
            "externalMetricsPreference",
            json!({
                "resourceType": "RdsDBInstance",
                "externalMetricsPreference": {"source": "Datadog"},
            }),
        ),
        // `utilizationPreferences`: "You can only set CPU and memory utilization
        // preferences for the Amazon EC2 instance resource type."
        (
            "utilization preferences on Ec2Instance",
            true,
            "utilizationPreferences",
            json!({
                "resourceType": "Ec2Instance",
                "utilizationPreferences": [{
                    "metricName": "CpuUtilization",
                    "metricParameters": {"headroom": "PERCENT_20"},
                }],
            }),
        ),
        (
            "utilization preferences on EcsService",
            false,
            "utilizationPreferences",
            json!({
                "resourceType": "EcsService",
                "utilizationPreferences": [{
                    "metricName": "CpuUtilization",
                    "metricParameters": {"headroom": "PERCENT_20"},
                }],
            }),
        ),
        // `preferredResources`: settable for the EC2 instance, Auto Scaling group, EBS
        // volume, ECS service, RDS DB instance and Aurora DB cluster storage types.
        (
            "preferred resources on EbsVolume",
            true,
            "preferredResources",
            json!({
                "resourceType": "EbsVolume",
                "preferredResources": [{"name": "Ec2InstanceTypes", "includeList": ["m5.large"]}],
            }),
        ),
        (
            "preferred resources on AuroraDBClusterStorage",
            true,
            "preferredResources",
            json!({
                "resourceType": "AuroraDBClusterStorage",
                "preferredResources": [{"name": "Ec2InstanceTypes", "excludeList": ["t2.micro"]}],
            }),
        ),
        (
            "preferred resources on LambdaFunction",
            false,
            "preferredResources",
            json!({
                "resourceType": "LambdaFunction",
                "preferredResources": [{"name": "Ec2InstanceTypes", "includeList": ["m5.large"]}],
            }),
        ),
        (
            "preferred resources on License",
            false,
            "preferredResources",
            json!({
                "resourceType": "License",
                "preferredResources": [{"name": "Ec2InstanceTypes", "includeList": ["m5.large"]}],
            }),
        ),
        // `lookBackPeriod`: the same six types, and nothing else.
        (
            "look-back period on RdsDBInstance",
            true,
            "lookBackPeriod",
            json!({"resourceType": "RdsDBInstance", "lookBackPeriod": "DAYS_32"}),
        ),
        (
            "look-back period on NotApplicable",
            false,
            "lookBackPeriod",
            json!({"resourceType": "NotApplicable", "lookBackPeriod": "DAYS_32"}),
        ),
        (
            "look-back period on License",
            false,
            "lookBackPeriod",
            json!({"resourceType": "License", "lookBackPeriod": "DAYS_93"}),
        ),
    ];

    for (case, accepted, member, request) in rows {
        // A fresh emulator per row, so what a later read reports is this row's request
        // alone — which is what proves a refused request wrote nothing.
        let router = emulator();
        opt_in(&router).await;

        let (status, body) = call(&router, "PutRecommendationPreferences", request.clone()).await;
        let resource_type = request["resourceType"].as_str().expect("a resourceType");
        let mut read_request = json!({"resourceType": resource_type});
        if let Some(scope) = request.get("scope") {
            read_request["scope"] = scope.clone();
        }
        let (read_status, read) =
            call(&router, "GetRecommendationPreferences", read_request.clone()).await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: expected 200 from {read_request}, got {read_status}: {read}"
        );
        let details = read["recommendationPreferencesDetails"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a list of details, got {read}"));

        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: expected {request} to be accepted, got {status}: {body}"
            );
            assert_eq!(
                details.len(),
                1,
                "case {case:?}: expected the accepted preference to be stored, got {read}"
            );
            if member == "preferredResources" {
                // Reported as `EffectivePreferredResource`: the stored lists plus the
                // `effectiveIncludeList` expansion, so the stored lists are what a
                // read-back must carry.
                for (index, written) in request[member]
                    .as_array()
                    .expect("a list of preferred resources")
                    .iter()
                    .enumerate()
                {
                    let got = &details[0][member][index];
                    for field in ["name", "includeList", "excludeList"] {
                        assert_eq!(
                            got[field], written[field],
                            "case {case:?}: expected the stored {field} {written}, got {got}"
                        );
                    }
                }
            } else {
                assert_eq!(
                    details[0][member], request[member],
                    "case {case:?}: expected the stored {member} to be read back, got {read}"
                );
            }
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected {request} to be refused, got {status}: {body}"
            );
            assert!(
                error_code(&body).contains("InvalidParameterValueException"),
                "case {case:?}: expected InvalidParameterValueException, got {body}"
            );
            let message = body["message"].as_str().unwrap_or_default();
            assert!(
                message.starts_with("The specified resource type is not valid for "),
                "case {case:?}: the refusal must be the service's sentence for a preference \
                 the resource type does not support, got {body}"
            );
            assert!(
                !message.contains(resource_type) && !message.contains(member),
                "case {case:?}: that sentence names neither the rejected resource type nor \
                 the member the preference arrived on, got {body}"
            );
            assert!(
                details.is_empty(),
                "case {case:?}: a refused request must store nothing, got {read}"
            );
        }
    }
}

/// The `ResourceType` a utilization preference may be set for: "you can only set CPU and
/// memory utilization preferences for the Amazon EC2 instance resource type"
/// (`PutRecommendationPreferences$utilizationPreferences`).
const UTILIZATION_RESOURCE_TYPE: &str = "Ec2Instance";

/// The two `CustomizableMetricName` values, as the model's own value set spells them.
const METRIC_CPU: &str = "CpuUtilization";
/// See [`METRIC_CPU`].
const METRIC_MEMORY: &str = "MemoryUtilization";

/// The `CustomizableMetricHeadroom` values the model lists for CPU utilization, from
/// `CustomizableMetricParameters$headroom`: "the following lists the valid values for CPU and
/// memory utilization … CPU utilization: `PERCENT_30 | PERCENT_20 | PERCENT_0`".
const CPU_HEADROOM_VALUES: &[&str] = &["PERCENT_30", "PERCENT_20", "PERCENT_0"];

/// The values the same member lists for memory utilization: "Memory utilization:
/// `PERCENT_30 | PERCENT_20 | PERCENT_10`".
const MEMORY_HEADROOM_VALUES: &[&str] = &["PERCENT_30", "PERCENT_20", "PERCENT_10"];

/// The headroom values the metric `metric_name` admits, per the member's own lists above.
fn admitted_headroom(metric_name: &str) -> &'static [&'static str] {
    match metric_name {
        METRIC_CPU => CPU_HEADROOM_VALUES,
        METRIC_MEMORY => MEMORY_HEADROOM_VALUES,
        other => panic!("case {other:?}: the model declares no such CustomizableMetricName"),
    }
}

/// A `PutRecommendationPreferences` request setting one metric parameter on one metric.
fn utilization_request(metric_name: &str, parameter: &str, value: &str) -> Value {
    json!({
        "resourceType": UTILIZATION_RESOURCE_TYPE,
        "utilizationPreferences": [{
            "metricName": metric_name,
            "metricParameters": {parameter: value},
        }],
    })
}

/// The `metricParameters` of the one stored utilization preference, or `None` when the
/// resource type holds no preference record at all.
async fn stored_metric_parameters(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
) -> Option<Value> {
    let (status, read) = call(
        router,
        "GetRecommendationPreferences",
        json!({"resourceType": UTILIZATION_RESOURCE_TYPE}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetRecommendationPreferences, got {status}: {read}"
    );
    let details = read["recommendationPreferencesDetails"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of details, got {read}"))
        .clone();
    details.first().map(|detail| {
        let entries = detail["utilizationPreferences"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected stored preferences, got {detail}"));
        assert_eq!(
            entries.len(),
            1,
            "case {case:?}: expected exactly the entry just written, got {detail}"
        );
        entries[0]["metricParameters"].clone()
    })
}

/// Every `CustomizableMetricHeadroom` the model declares, set on every
/// `CustomizableMetricName` it declares: the pair is accepted exactly when the member lists
/// that value for that metric, an accepted one is readable back and in force for the
/// account's resources, and a refused one stores nothing.
#[tokio::test]
async fn a_headroom_is_admitted_only_on_the_metric_the_model_lists_it_for() {
    // The cross product of the model's own value sets, so a metric or a headroom value the
    // model adds is covered the day it appears.
    for metric_name in CUSTOMIZABLE_METRIC_NAME_VALUES {
        for headroom in CUSTOMIZABLE_METRIC_HEADROOM_VALUES {
            let case = format!("{headroom} on {metric_name}");
            let admitted = admitted_headroom(metric_name);
            // A fresh emulator per case, so what a later read reports is this case's request
            // alone — which is what proves a refused request wrote nothing.
            let router = emulator();
            opt_in(&router).await;
            let request = utilization_request(metric_name, "headroom", headroom);
            let (status, body) = call(&router, "PutRecommendationPreferences", request).await;

            if admitted.contains(headroom) {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a headroom the metric lists must be accepted, got {status}: \
                     {body}"
                );
                let stored = stored_metric_parameters(&router, &case).await;
                assert_eq!(
                    stored,
                    Some(json!({"headroom": headroom})),
                    "case {case:?}: expected the headroom just written to be readable back, got \
                     {stored:?}"
                );
                let effective = effective_for(&router, &instance_arn("i-0123456789abcdef0")).await;
                let in_force = effective["utilizationPreferences"]
                    .as_array()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected effective preferences, got {effective}")
                    })
                    .iter()
                    .find(|entry| entry["metricName"] == json!(metric_name))
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: expected an entry for {metric_name}, {effective}")
                    })
                    .clone();
                assert_eq!(
                    in_force["metricParameters"]["headroom"],
                    json!(headroom),
                    "case {case:?}: expected the written headroom to be in force, got {in_force}"
                );
                continue;
            }

            assert_eq!(
                status, 400,
                "case {case:?}: a headroom the metric does not list must be refused, got \
                 {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidParameterValueException",
                "case {case:?}: expected InvalidParameterValueException, got {body}"
            );
            let expected = format!(
                "The value supplied for parameter utilizationPreferences is not valid: \
                 {headroom} is not a valid headroom for {metric_name}. The valid values are {}.",
                admitted.join(" | "),
            );
            assert_eq!(
                body["message"],
                json!(expected),
                "case {case:?}: expected {expected:?}, got {body}"
            );
            let stored = stored_metric_parameters(&router, &case).await;
            assert_eq!(
                stored, None,
                "case {case:?}: a refused request must store nothing, got {stored:?}"
            );
        }
    }
}

/// Every `CustomizableMetricThreshold` the model declares, set on every
/// `CustomizableMetricName`: the same rule's other side — "you can only specify the threshold
/// value for CPU utilization", so memory utilization lists no threshold value at all and a
/// threshold set on it is refused as a setting that is not available for it, whichever value
/// it carries.
#[tokio::test]
async fn a_threshold_is_settable_on_the_metric_the_model_lists_it_for_only() {
    for metric_name in CUSTOMIZABLE_METRIC_NAME_VALUES {
        for threshold in CUSTOMIZABLE_METRIC_THRESHOLD_VALUES {
            let case = format!("{threshold} on {metric_name}");
            let router = emulator();
            opt_in(&router).await;
            let request = utilization_request(metric_name, "threshold", threshold);
            let (status, body) = call(&router, "PutRecommendationPreferences", request).await;

            if *metric_name == METRIC_CPU {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a threshold is settable on {metric_name}, got {status}: {body}"
                );
                let stored = stored_metric_parameters(&router, &case).await;
                assert_eq!(
                    stored,
                    Some(json!({"threshold": threshold})),
                    "case {case:?}: expected the threshold just written to be readable back, got \
                     {stored:?}"
                );
                continue;
            }

            assert_eq!(
                status, 400,
                "case {case:?}: a threshold is not settable on {metric_name}, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidParameterValueException",
                "case {case:?}: expected InvalidParameterValueException, got {body}"
            );
            let expected = format!(
                "The value supplied for parameter utilizationPreferences is not valid: the \
                 threshold setting is not available for {metric_name}."
            );
            assert_eq!(
                body["message"],
                json!(expected),
                "case {case:?}: expected {expected:?}, got {body}"
            );
            let stored = stored_metric_parameters(&router, &case).await;
            assert_eq!(
                stored, None,
                "case {case:?}: a refused request must store nothing, got {stored:?}"
            );
        }
    }
}

/// The rule holds over the FORMS a request carries its entries in, not only a single entry
/// setting a single parameter: the first pair the metric does not admit is what the request is
/// refused for, however many entries and parameters it carries, and a request whose every
/// pair is admitted is stored whole.
#[tokio::test]
async fn the_metric_parameter_rule_holds_over_every_form_a_request_takes() {
    // (case, the entries sent, the refusal expected, or None where the request is admitted)
    let rows: Vec<(&str, Value, Option<String>)> = vec![
        (
            "both metrics, every pair admitted",
            json!([
                {
                    "metricName": METRIC_CPU,
                    "metricParameters": {"threshold": "P90", "headroom": "PERCENT_0"},
                },
                {"metricName": METRIC_MEMORY, "metricParameters": {"headroom": "PERCENT_10"}},
            ]),
            None,
        ),
        (
            "a cpu entry carrying the memory-only headroom beside an admitted threshold",
            json!([{
                "metricName": METRIC_CPU,
                "metricParameters": {"threshold": "P99_5", "headroom": "PERCENT_10"},
            }]),
            Some(format!(
                "The value supplied for parameter utilizationPreferences is not valid: \
                 PERCENT_10 is not a valid headroom for {METRIC_CPU}. The valid values are {}.",
                CPU_HEADROOM_VALUES.join(" | "),
            )),
        ),
        (
            "a memory entry carrying both an unavailable threshold and a cpu-only headroom",
            json!([{
                "metricName": METRIC_MEMORY,
                "metricParameters": {"threshold": "P95", "headroom": "PERCENT_0"},
            }]),
            Some(format!(
                "The value supplied for parameter utilizationPreferences is not valid: the \
                 threshold setting is not available for {METRIC_MEMORY}."
            )),
        ),
        (
            "an admitted cpu entry followed by a memory one that is not",
            json!([
                {"metricName": METRIC_CPU, "metricParameters": {"headroom": "PERCENT_30"}},
                {"metricName": METRIC_MEMORY, "metricParameters": {"headroom": "PERCENT_0"}},
            ]),
            Some(format!(
                "The value supplied for parameter utilizationPreferences is not valid: \
                 PERCENT_0 is not a valid headroom for {METRIC_MEMORY}. The valid values are {}.",
                MEMORY_HEADROOM_VALUES.join(" | "),
            )),
        ),
        (
            "an entry naming no metric, so no metric's list applies to it",
            json!([{"metricParameters": {"headroom": "PERCENT_0"}}]),
            None,
        ),
        (
            "an entry carrying no parameter at all",
            json!([{"metricName": METRIC_MEMORY}]),
            None,
        ),
    ];

    for (case, entries, refusal) in rows {
        let router = emulator();
        opt_in(&router).await;
        let request = json!({
            "resourceType": UTILIZATION_RESOURCE_TYPE,
            "utilizationPreferences": entries.clone(),
        });
        let (status, body) = call(&router, "PutRecommendationPreferences", request).await;
        let (read_status, read) = call(
            &router,
            "GetRecommendationPreferences",
            json!({"resourceType": UTILIZATION_RESOURCE_TYPE}),
        )
        .await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: expected 200 from GetRecommendationPreferences, got {read_status}: \
             {read}"
        );
        let details = read["recommendationPreferencesDetails"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a list of details, got {read}"));

        let Some(expected) = refusal else {
            assert_eq!(
                status, 200,
                "case {case:?}: every pair is one the model lists, got {status}: {body}"
            );
            assert_eq!(
                details.len(),
                1,
                "case {case:?}: expected the accepted preference to be stored, got {read}"
            );
            assert_eq!(
                details[0]["utilizationPreferences"], entries,
                "case {case:?}: expected the entries just written, got {read}"
            );
            continue;
        };

        assert_eq!(
            status, 400,
            "case {case:?}: expected a refusal, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameterValueException",
            "case {case:?}: expected InvalidParameterValueException, got {body}"
        );
        assert_eq!(
            body["message"],
            json!(expected),
            "case {case:?}: expected {expected:?}, got {body}"
        );
        assert!(
            details.is_empty(),
            "case {case:?}: a refused request must store nothing, got {read}"
        );
    }
}

/// `PutRecommendationPreferences` refuses a `ResourceArn` scope whose value names a resource
/// of a resource type OTHER than the one the request asks for — with HTTP 400 and
/// `InvalidParameterValueException` — and stores nothing.
///
/// A resource-level preference is the preference OF the resource its scope value names: the
/// model's `Scope` note writes an Auto Scaling group one "by specifying a scope name of
/// `ResourceArn` and a scope value of the Auto Scaling group Amazon Resource Name (ARN)", and
/// the sentence after it has a resource-level instance preference naming an instance ("You can
/// create recommendation preferences at the resource level only for standalone instances"). So
/// the ARN has to name a resource of the request's `resourceType`, which is also the type the
/// record is stored and resolved under — otherwise the record is reported back as a preference
/// that no resource can ever inherit.
///
/// The rows pair each ARN form the scope value admits — "Only EC2 instance and Auto Scaling
/// group ARNs are currently supported" (`Scope$value`) — with a resource type it names and with
/// resource types it does not, including two that no supported ARN form can name at all.
/// `lookBackPeriod` is settable for every resource type below ("You can only set this
/// preference for the Amazon EC2 instance, Auto Scaling group, Amazon EBS volume, Amazon ECS
/// service on Fargate, Amazon RDS DB instance, and Aurora DB cluster storage resource types",
/// `PutRecommendationPreferences$lookBackPeriod`), and the rows differ in the period they
/// write, so no row's verdict can come from the preference it carried.
#[tokio::test]
async fn put_refuses_a_resource_level_scope_naming_another_resource_types_resource() {
    let instance = instance_arn("i-0123456789abcdef0");
    let group = auto_scaling_group_arn("batch-tier");

    // (case, the requested `ResourceType`, the ARN the scope names, the period written,
    // whether the pair is accepted)
    let rows: Vec<(&str, &str, &str, &str, bool)> = vec![
        (
            "an Auto Scaling group at its own group's ARN",
            "AutoScalingGroup",
            group.as_str(),
            "DAYS_93",
            true,
        ),
        (
            "an Auto Scaling group at an instance ARN",
            "AutoScalingGroup",
            instance.as_str(),
            "DAYS_93",
            false,
        ),
        (
            "an instance at its own instance ARN",
            "Ec2Instance",
            instance.as_str(),
            "DAYS_32",
            true,
        ),
        (
            "an instance at a group ARN",
            "Ec2Instance",
            group.as_str(),
            "DAYS_32",
            false,
        ),
        (
            "an EBS volume at an instance ARN",
            "EbsVolume",
            instance.as_str(),
            "DAYS_93",
            false,
        ),
        (
            "an EBS volume at a group ARN",
            "EbsVolume",
            group.as_str(),
            "DAYS_14",
            false,
        ),
        (
            "Aurora DB cluster storage at an instance ARN",
            "AuroraDBClusterStorage",
            instance.as_str(),
            "DAYS_32",
            false,
        ),
        (
            "an ECS service at a group ARN",
            "EcsService",
            group.as_str(),
            "DAYS_93",
            false,
        ),
    ];

    for (case, resource_type, arn, period, accepted) in rows {
        // A fresh emulator per row: what is asserted is this row's write, not the last.
        let router = emulator();
        opt_in(&router).await;

        let scope = json!({"name": "ResourceArn", "value": arn});
        let (status, body) = call(
            &router,
            "PutRecommendationPreferences",
            json!({
                "resourceType": resource_type,
                "scope": scope.clone(),
                "lookBackPeriod": period,
            }),
        )
        .await;

        let (read_status, read) = call(
            &router,
            "GetRecommendationPreferences",
            json!({"resourceType": resource_type}),
        )
        .await;
        assert_eq!(
            read_status, 200,
            "case {case:?}: reading the preferences back: got {read_status}: {read}"
        );
        let details = read["recommendationPreferencesDetails"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a list of details, got {read}"));

        if accepted {
            assert_eq!(
                status, 200,
                "case {case:?}: the ARN names a resource of this type, got {status}: {body}"
            );
            assert_eq!(
                details.len(),
                1,
                "case {case:?}: expected the written record to be stored, got {read}"
            );
            assert_eq!(
                details[0]["scope"], scope,
                "case {case:?}: expected the record at the scope it was written at, got {read}"
            );
            assert_eq!(
                details[0]["lookBackPeriod"],
                json!(period),
                "case {case:?}: expected the written lookBackPeriod, got {read}"
            );
            // And the resource that ARN names really inherits it, which is what makes the
            // stored record a preference rather than unreachable state.
            let effective = effective_for(&router, arn).await;
            assert_eq!(
                effective["lookBackPeriod"],
                json!(period),
                "case {case:?}: expected the stored lookBackPeriod in force, got {effective}"
            );
            continue;
        }

        assert_eq!(
            status, 400,
            "case {case:?}: expected a refusal, got {status}: {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameterValueException",
            "case {case:?}: expected InvalidParameterValueException, got {body}"
        );
        assert_eq!(
            body["message"],
            json!(RESOURCE_ARN_SCOPE_RESOURCE_TYPE_MESSAGE),
            "case {case:?}: expected the service's sentence for the condition, got {body}"
        );
        assert!(
            details.is_empty(),
            "case {case:?}: a refused request must store nothing, got {read}"
        );
        // Nothing was stored for either supported ARN form either, so both keep the
        // documented default look-back period.
        for resource_arn in [instance.as_str(), group.as_str()] {
            let effective = effective_for(&router, resource_arn).await;
            assert_eq!(
                effective["lookBackPeriod"],
                json!(DEFAULT_LOOK_BACK_PERIOD),
                "case {case:?}: {resource_arn} must keep the documented default, got {effective}"
            );
        }
    }
}
