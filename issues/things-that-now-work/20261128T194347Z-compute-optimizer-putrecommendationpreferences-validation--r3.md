Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: aa8a4cbb9508d607ab1059cd60fb77b61494e0f1

# PutRecommendationPreferences accepts a utilization-preference headroom that is not valid for the metric it is set on

_Filed: 2026-11-28T19:43:47Z_
_Operation: PutRecommendationPreferences | Class: validation_

> _Note: this issue was identified against the code base at commit `aa8a4cbb9508d607ab1059cd60fb77b61494e0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UtilizationPreference$metricParameters$headroom` has a per-metric value list in the model: CPU utilization admits `PERCENT_30 | PERCENT_20 | PERCENT_0`, memory utilization admits `PERCENT_30 | PERCENT_20 | PERCENT_10`. The modelled enum `CustomizableMetricHeadroom` carries the UNION of the four values, so the request boundary cannot enforce the per-metric split — it is a relation between `metricName` and `headroom`, exactly like the threshold rule the handler DOES enforce one branch below.

`request_rejection` in `src/ops/put_recommendation_preferences.rs` checks only the threshold rule ("the threshold setting is not available for MemoryUtilization"). It never looks at `headroom` at all, so `{"metricName":"MemoryUtilization","metricParameters":{"headroom":"PERCENT_0"}}` and `{"metricName":"CpuUtilization","metricParameters":{"headroom":"PERCENT_10"}}` are accepted with 200, stored in the preference record, reported back by `GetRecommendationPreferences` / `GetEffectiveRecommendationPreferences`, and then used as a real sizing headroom by `EffectivePreferences::metric_headroom` (`src/state/utilization_preferences.rs:114`), which resolves every one of the four enum values for either metric (`headroom_fraction`, same file, line 50). There is no comment, const or test in the crate that states a reason for admitting the combinations the model excludes — and the crate's own sizing test deliberately uses only per-metric-valid pairs.

## Evidence

Model (smithy_query doc, CustomizableMetricParameters$headroom): "The headroom value in percentage used for the specified metric parameter." / "The following lists the valid values for CPU and memory utilization." / "CPU utilization: PERCENT_30 | PERCENT_20 | PERCENT_0" / "Memory utilization: PERCENT_30 | PERCENT_20 | PERCENT_10".
Model enum carries the union, so the boundary cannot split it — smithy_query shape com.amazonaws.computeoptimizer#CustomizableMetricHeadroom: values ["PERCENT_30", "PERCENT_20", "PERCENT_10", "PERCENT_0"]; mirrored in src/ops/types/shared_types.rs:268 `pub const CUSTOMIZABLE_METRIC_HEADROOM_VALUES: &[&str] = &["PERCENT_0", "PERCENT_10", "PERCENT_20", "PERCENT_30"];`.

The sibling cross-member rule from the same shape IS implemented, the headroom one is not — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/put_recommendation_preferences.rs:413-432:
```
    // `utilizationPreferences`: "The threshold setting isn't available for memory
    // utilization."
    if let Some(preferences) = input
        .utilization_preferences
...
            if preference.metric_name.as_deref() == Some(MEMORY_UTILIZATION) && carries_threshold {
                return Some(format!(
                    "The value supplied for parameter utilizationPreferences is not valid: the \
                     threshold setting is not available for {MEMORY_UTILIZATION}.",
                ));
            }
```
That loop is the only place `utilization_preferences` entries are inspected; `headroom` appears nowhere in `src/ops/put_recommendation_preferences.rs` (grep for `headroom` over the crate's `src/` returns only `state/utilization_preferences.rs`, `state/volumes.rs`, `state/instances.rs` and `ops/types/shared_types.rs`).

The stored value is then used as a sizing headroom whichever metric it was set on — src/state/utilization_preferences.rs:114-117:
```
    pub fn metric_headroom(&self, metric_name: &str) -> f64 {
        self.metric_setting(metric_name, |parameters| parameters.headroom.clone())
            ...
            .and_then(headroom_fraction)
```

Test coverage: the sizing test deliberately keeps to the per-metric-valid pairs (tests/all/ec2_instance_recommendations.rs:1438 `utilization_entry("CpuUtilization", Some("P99_5"), "PERCENT_0")`, :1514 `utilization_entry("MemoryUtilization", None, "PERCENT_10")`), while two preference tests happen to send combinations the model excludes and expect success: tests/all/enrollment_and_preferences.rs:190-193 `"metricName": "CpuUtilization", "metricParameters": {"threshold": "P95", "headroom": "PERCENT_10"}` and tests/all/enrollment_and_preferences.rs:681-684 `"metricName": "MemoryUtilization", "metricParameters": {"headroom": "PERCENT_0"}` — neither states a reason for using a headroom outside its metric's list.

## Steps to Reproduce

1. Call UpdateEnrollmentStatus with {"status":"Active","includeMemberAccounts":false} so the account is opted in.
2. Call PutRecommendationPreferences with {"resourceType":"Ec2Instance","utilizationPreferences":[{"metricName":"MemoryUtilization","metricParameters":{"headroom":"PERCENT_0"}}]}.
3. Observe HTTP 200 instead of InvalidParameterValueException, although the model lists memory-utilization headroom as PERCENT_30 | PERCENT_20 | PERCENT_10 only.
4. Call GetRecommendationPreferences with {"resourceType":"Ec2Instance"} and see the PERCENT_0 memory headroom reported back as a stored preference.
5. Repeat with {"metricName":"CpuUtilization","metricParameters":{"headroom":"PERCENT_10"}} — also accepted, although CPU-utilization headroom is listed as PERCENT_30 | PERCENT_20 | PERCENT_0.
