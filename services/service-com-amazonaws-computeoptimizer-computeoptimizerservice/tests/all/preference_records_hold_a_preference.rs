// SPDX-License-Identifier: CC0-1.0

//! A stored recommendation preference record always HOLDS a preference.
//!
//! One rule, asserted over the forms a request can take rather than the one a recording
//! happened to use: a `PutRecommendationPreferences` whose merged result sets no preference
//! stores no record at that (resourceType, scope) key — it creates none and it claims none
//! of the store's capacity — so no later read can report or inherit a preference nobody set.
//! A member that states no preference, which a list member with no entries does as much as an
//! absent one, leaves the stored preference for it where it is; removing one is
//! `DeleteRecommendationPreferences`' per-name job, and `tests/all/enrollment_and_preferences.rs`
//! pins that half.
//!
//! Every call goes through the shared wire harness (`tests/all/harness.rs`), i.e. the same
//! `MultiServiceRouter::dispatch` the emulator's front door uses, so what these tests prove
//! is what a client sees.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state::{
    DEFAULT_ENHANCED_INFRASTRUCTURE_METRICS, DEFAULT_LOOK_BACK_PERIOD, MAX_PREFERENCE_RECORDS,
    ORGANIZATION_SCOPE_VALUE, SCOPE_ACCOUNT_ID, SCOPE_ORGANIZATION, SCOPE_RESOURCE_ARN,
};

use crate::harness::{
    auto_scaling_group_arn, call, effective_for, emulator, get_preferences, instance_arn,
    management_account_emulator, opt_in, put_preference, ACCOUNT,
};

/// One row per form a request that names no preference can take: a different resource type,
/// a different scope level (the three `ScopeName` values the model admits, an empty `Scope`
/// object, and no scope at all), and a different way of carrying a member that sets nothing
/// (absent, or a list with no entries — which neither of the two list preferences is set by).
fn requests_that_set_no_preference() -> Vec<(&'static str, Value)> {
    vec![
        ("resourceType alone", json!({"resourceType": "EbsVolume"})),
        (
            "an empty scope object",
            json!({"resourceType": "LambdaFunction", "scope": {}}),
        ),
        (
            "an account-level scope",
            json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": SCOPE_ACCOUNT_ID, "value": ACCOUNT},
            }),
        ),
        (
            "an organization-level scope",
            json!({
                "resourceType": "RdsDBInstance",
                "scope": {"name": SCOPE_ORGANIZATION, "value": ORGANIZATION_SCOPE_VALUE},
            }),
        ),
        (
            "a resource-level scope",
            json!({
                "resourceType": "AutoScalingGroup",
                "scope": {"name": SCOPE_RESOURCE_ARN, "value": auto_scaling_group_arn("batch")},
            }),
        ),
        (
            "an empty utilizationPreferences list",
            json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": SCOPE_RESOURCE_ARN, "value": instance_arn("i-0123456789abcdef0")},
                "utilizationPreferences": [],
            }),
        ),
        (
            "an empty preferredResources list",
            json!({"resourceType": "EcsService", "preferredResources": []}),
        ),
        (
            "both preference lists empty",
            json!({
                "resourceType": "Idle",
                "utilizationPreferences": [],
                "preferredResources": [],
            }),
        ),
    ]
}

/// How many preference records a `GetRecommendationPreferences` response reports.
fn reported(read: &Value) -> usize {
    read["recommendationPreferencesDetails"]
        .as_array()
        .map_or(0, Vec::len)
}

/// A request that sets no preference is accepted and stores nothing: the read of its own
/// key reports no record, the read of its whole resource type reports none either, and the
/// effective preferences of a resource resolve to the documented defaults.
#[tokio::test]
async fn a_put_that_sets_no_preference_stores_no_record() {
    for (case, request) in requests_that_set_no_preference() {
        // A fresh emulator per row: what the reads report is this row's write alone. One row
        // addresses the organization-level scope, which the model admits "for management
        // accounts of an organization only" (`PutRecommendationPreferences$scope`), so every
        // row's caller manages an organization.
        let (router, _engine) = management_account_emulator();
        opt_in(&router).await;

        let resource_type = request["resourceType"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the row names a resourceType"))
            .to_string();
        let scope = request.get("scope").cloned();

        let (status, body) = call(&router, "PutRecommendationPreferences", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {request} to be accepted, got {status}: {body}"
        );
        assert_eq!(
            body,
            json!({}),
            "case {case:?}: PutRecommendationPreferences has an empty output, got {body}"
        );

        for (what, at) in [
            ("the key it addressed", scope.as_ref()),
            ("the whole resource type", None),
        ] {
            let read = get_preferences(&router, &resource_type, at).await;
            assert_eq!(
                reported(&read),
                0,
                "case {case:?}: a request that sets no preference must leave nothing for a \
                 read of {what} to report, got {read}"
            );
        }

        // And nothing to inherit either: every member resolves to the service's documented
        // default ("When this preference isn't specified, we use the default value
        // DAYS_14"), with no value reported for a preference that has no default.
        let effective = effective_for(&router, &instance_arn("i-0123456789abcdef0")).await;
        assert_eq!(
            effective["lookBackPeriod"],
            json!(DEFAULT_LOOK_BACK_PERIOD),
            "case {case:?}: expected the default lookBackPeriod, got {effective}"
        );
        assert_eq!(
            effective["enhancedInfrastructureMetrics"],
            json!(DEFAULT_ENHANCED_INFRASTRUCTURE_METRICS),
            "case {case:?}: no record sets enhancedInfrastructureMetrics, so the documented \
             default status is in effect, got {effective}"
        );
    }
}

/// One row per preference member kind — two scalars, an object, and the two lists — written
/// at a resource type and scope the service supports it for, with what a read reports back.
fn stored_preferences() -> Vec<(&'static str, Value, Value, Option<Value>)> {
    vec![
        (
            "enhancedInfrastructureMetrics",
            json!("Active"),
            json!("Ec2Instance"),
            Some(json!({"name": SCOPE_ACCOUNT_ID, "value": ACCOUNT})),
        ),
        (
            "lookBackPeriod",
            json!("DAYS_93"),
            json!("EbsVolume"),
            None,
        ),
        (
            "savingsEstimationMode",
            json!("AfterDiscounts"),
            json!("LambdaFunction"),
            Some(json!({"name": SCOPE_ORGANIZATION, "value": ORGANIZATION_SCOPE_VALUE})),
        ),
        (
            "externalMetricsPreference",
            json!({"source": "Datadog"}),
            json!("Ec2Instance"),
            Some(json!({"name": SCOPE_RESOURCE_ARN, "value": instance_arn("i-00a0b0c0d0e0f0001")})),
        ),
        (
            "utilizationPreferences",
            json!([{
                "metricName": "CpuUtilization",
                "metricParameters": {"threshold": "P95", "headroom": "PERCENT_20"},
            }]),
            json!("Ec2Instance"),
            None,
        ),
        (
            "preferredResources",
            json!([{"name": "Ec2InstanceTypes", "includeList": ["m5.large"]}]),
            json!("AutoScalingGroup"),
            Some(json!({"name": SCOPE_RESOURCE_ARN, "value": auto_scaling_group_arn("web-tier")})),
        ),
    ]
}

/// A request that sets no preference is a no-op on a key that already holds one: the stored
/// record survives untouched, whichever member kind it holds.
#[tokio::test]
async fn a_put_that_sets_no_preference_leaves_a_stored_record_alone() {
    for (member, value, resource_type, scope) in stored_preferences() {
        let resource_type = resource_type.as_str().expect("the row names a resourceType");
        let case = format!("{member} on {resource_type} at {scope:?}");

        // One row stores at the organization-level scope, which only a management account may
        // create a preference at.
        let (router, _engine) = management_account_emulator();
        opt_in(&router).await;

        let mut request = json!({"resourceType": resource_type});
        if let Some(scope) = &scope {
            request["scope"] = scope.clone();
        }
        let mut setting = request.clone();
        setting[member] = value.clone();
        put_preference(&router, &setting).await;

        // The same key, with no preference member at all.
        let (status, body) = call(&router, "PutRecommendationPreferences", request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {request} to be accepted, got {status}: {body}"
        );

        let read = get_preferences(&router, resource_type, scope.as_ref()).await;
        assert_eq!(
            reported(&read),
            1,
            "case {case:?}: expected the one stored preference to survive, got {read}"
        );
        let detail = &read["recommendationPreferencesDetails"][0];
        if member == "preferredResources" {
            // Reported as `EffectivePreferredResource`: the stored lists plus the
            // `effectiveIncludeList` expansion, so the stored lists are what survives.
            for field in ["name", "includeList"] {
                assert_eq!(
                    detail[member][0][field], value[0][field],
                    "case {case:?}: expected the stored {field} {value}, got {read}"
                );
            }
            continue;
        }
        assert_eq!(
            detail[member], value,
            "case {case:?}: expected the stored {member} to be read back, got {read}"
        );
    }
}

/// One row of [`empty_list_updates`]: a record written with a list preference, the member a
/// later request carries with no entries, and the member that must still be set afterwards.
struct EmptyListUpdate {
    /// What this row is, for the assertion messages.
    case: &'static str,
    /// The `PutRecommendationPreferences` request the record is written with.
    written: Value,
    /// The list member the second request sends as a list with no entries.
    empty_member: &'static str,
    /// The member that must still be set on the record afterwards, and the value a read
    /// reports for it.
    survivor: (&'static str, Value),
    /// What the record holds once `DeleteRecommendationPreferences` names the preference
    /// [`Self::empty_member`] carries — `None` when that leaves the record holding nothing,
    /// so it is dropped. Set on the row, so each case pins the one outcome it expects.
    after_deletion: Option<(&'static str, Value)>,
}

/// One row per way a later request can carry a list member with no entries against a key
/// that already holds a preference: either list member as the record's ONLY preference, the
/// same with another preference beside it, both list members at once, and a list member
/// emptied at a scope level other than the account default.
fn empty_list_updates() -> Vec<EmptyListUpdate> {
    let utilization = json!([{
        "metricName": "MemoryUtilization",
        "metricParameters": {"headroom": "PERCENT_30"},
    }]);
    let preferred = json!([{"name": "Ec2InstanceTypes", "excludeList": ["t2"]}]);
    vec![
        EmptyListUpdate {
            case: "utilizationPreferences was the only preference",
            written: json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": SCOPE_ACCOUNT_ID, "value": ACCOUNT},
                "utilizationPreferences": utilization,
            }),
            empty_member: "utilizationPreferences",
            survivor: ("utilizationPreferences", utilization.clone()),
            after_deletion: None,
        },
        EmptyListUpdate {
            case: "preferredResources was the only preference",
            written: json!({"resourceType": "EbsVolume", "preferredResources": preferred}),
            empty_member: "preferredResources",
            survivor: ("preferredResources", preferred.clone()),
            after_deletion: None,
        },
        EmptyListUpdate {
            case: "another preference is on the record too",
            written: json!({
                "resourceType": "Ec2Instance",
                "utilizationPreferences": utilization,
                "lookBackPeriod": "DAYS_32",
            }),
            empty_member: "utilizationPreferences",
            survivor: ("utilizationPreferences", utilization.clone()),
            after_deletion: Some(("lookBackPeriod", json!("DAYS_32"))),
        },
        EmptyListUpdate {
            case: "the other list member is emptied",
            written: json!({
                "resourceType": "Ec2Instance",
                "preferredResources": preferred,
                "utilizationPreferences": utilization,
            }),
            empty_member: "preferredResources",
            survivor: ("preferredResources", preferred.clone()),
            after_deletion: Some(("utilizationPreferences", utilization.clone())),
        },
        EmptyListUpdate {
            case: "a preference at the resource level",
            written: json!({
                "resourceType": "Ec2Instance",
                "scope": {"name": SCOPE_RESOURCE_ARN, "value": instance_arn("i-00a0b0c0d0e0f0002")},
                "preferredResources": preferred,
            }),
            empty_member: "preferredResources",
            survivor: ("preferredResources", preferred.clone()),
            after_deletion: None,
        },
    ]
}

/// A list member carrying NO entries states no preference, so it leaves the stored one where
/// it is: the record survives, its list preference reads back unchanged, and the preference
/// goes only when `DeleteRecommendationPreferences` names it.
#[tokio::test]
async fn an_empty_list_leaves_a_stored_list_preference_alone() {
    for EmptyListUpdate {
        case,
        written,
        empty_member,
        survivor: (member, value),
        after_deletion,
    } in empty_list_updates()
    {
        let router = emulator();
        opt_in(&router).await;
        put_preference(&router, &written).await;

        let resource_type = written["resourceType"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the row names a resourceType"))
            .to_string();
        let scope = written.get("scope").cloned();

        let mut emptying = json!({"resourceType": resource_type});
        if let Some(scope) = &scope {
            emptying["scope"] = scope.clone();
        }
        emptying[empty_member] = json!([]);
        let (status, body) = call(&router, "PutRecommendationPreferences", emptying.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {emptying} to be accepted, got {status}: {body}"
        );

        let read = get_preferences(&router, &resource_type, scope.as_ref()).await;
        assert_eq!(
            reported(&read),
            1,
            "case {case:?}: a member stating no preference must leave the stored record \
             where it is, got {read}"
        );
        let detail = &read["recommendationPreferencesDetails"][0];
        assert_stored_list(case, detail, member, &value);
        // And nothing else on the record moved: a member stating no preference is not a
        // write of any kind, so every other preference reads back as it was written.
        if let Some((other, other_value)) = &after_deletion {
            assert_stored_list(case, detail, other, other_value);
        }

        // The documented deletion path is the other operation, and it is what takes the
        // preference off the record.
        let mut deletion = json!({
            "resourceType": resource_type,
            "recommendationPreferenceNames": [preference_name_of(member)],
        });
        if let Some(scope) = &scope {
            deletion["scope"] = scope.clone();
        }
        let (status, body) = call(&router, "DeleteRecommendationPreferences", deletion).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the named deletion to be accepted, got {status}: {body}"
        );
        let read = get_preferences(&router, &resource_type, scope.as_ref()).await;
        let Some((other, other_value)) = after_deletion else {
            assert_eq!(
                reported(&read),
                0,
                "case {case:?}: the named deletion left the record holding no preference, so \
                 it must be dropped, got {read}"
            );
            continue;
        };
        assert_eq!(
            reported(&read),
            1,
            "case {case:?}: the record still holds {other}, so it must survive the named \
             deletion, got {read}"
        );
        let detail = &read["recommendationPreferencesDetails"][0];
        assert!(
            detail[member].is_null(),
            "case {case:?}: expected the named deletion to remove {member}, got {read}"
        );
        assert_stored_list(case, detail, other, &other_value);
    }
}

/// The `RecommendationPreferenceName` that names the preference a request member carries,
/// as `DeleteRecommendationPreferences` takes it: the model's own names for the two list
/// preferences (`RecommendationPreferenceName`: `PreferredResources`,
/// `UtilizationPreferences`).
fn preference_name_of(member: &str) -> &'static str {
    match member {
        "preferredResources" => "PreferredResources",
        "utilizationPreferences" => "UtilizationPreferences",
        other => panic!("{other:?} is not one of this suite's list preference members"),
    }
}

/// Assert that `detail` reports the stored list preference `member` as `value`.
///
/// `preferredResources` is reported as `EffectivePreferredResource` — the stored lists plus
/// the `effectiveIncludeList` expansion — so the stored lists are what is compared.
fn assert_stored_list(case: &str, detail: &Value, member: &str, value: &Value) {
    if member != "preferredResources" {
        assert_eq!(
            detail[member], *value,
            "case {case:?}: expected the stored {member} {value} to be read back, got {detail}"
        );
        return;
    }
    for field in ["name", "includeList", "excludeList"] {
        assert_eq!(
            detail[member][0][field], value[0][field],
            "case {case:?}: expected the stored {field} of {value}, got {detail}"
        );
    }
}

/// A request that stores no record claims none of the store's capacity: repeating it at
/// `MAX_PREFERENCE_RECORDS` distinct scopes leaves the store empty, so a real preference at
/// a new key is still accepted and read back.
#[tokio::test]
async fn a_put_that_sets_no_preference_claims_no_capacity() {
    let router = emulator();
    opt_in(&router).await;

    for index in 0..MAX_PREFERENCE_RECORDS {
        let request = json!({
            "resourceType": "Ec2Instance",
            "scope": {"name": SCOPE_RESOURCE_ARN, "value": instance_arn(&format!("i-{index:016x}"))},
        });
        let (status, body) = call(&router, "PutRecommendationPreferences", request).await;
        assert_eq!(
            status, 200,
            "no-preference put {index} of {MAX_PREFERENCE_RECORDS}: expected 200, got \
             {status}: {body}"
        );
    }

    let scope = json!({"name": SCOPE_RESOURCE_ARN, "value": instance_arn("i-ffffffffffffffff")});
    put_preference(
        &router,
        &json!({
            "resourceType": "Ec2Instance",
            "scope": scope.clone(),
            "enhancedInfrastructureMetrics": "Active",
        }),
    )
    .await;

    let read = get_preferences(&router, "Ec2Instance", None).await;
    assert_eq!(
        reported(&read),
        1,
        "the store must hold only the one real preference after \
         {MAX_PREFERENCE_RECORDS} no-preference puts, got {read}"
    );
    let detail = &read["recommendationPreferencesDetails"][0];
    assert_eq!(
        detail["enhancedInfrastructureMetrics"],
        json!("Active"),
        "expected the stored preference to be read back, got {read}"
    );
    assert_eq!(
        detail["scope"], scope,
        "expected the detail to carry the scope written, got {read}"
    );
}
