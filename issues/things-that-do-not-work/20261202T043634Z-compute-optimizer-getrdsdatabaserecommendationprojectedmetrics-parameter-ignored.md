Issue-Severity: MEDIUM
Issue-Gap-Class: parameter-ignored
Issue-Commit: 00ad914b78a6054a7e565f266ce720c1d305fdbe

# GetRDSDatabaseRecommendationProjectedMetrics silently drops recommendationPreferences, which its two siblings read

_Filed: 2026-12-02T04:36:34Z_
_Operation: GetRDSDatabaseRecommendationProjectedMetrics | Class: parameter-ignored_

> _Note: this issue was identified against the code base at commit `00ad914b78a6054a7e565f266ce720c1d305fdbe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetRDSDatabaseRecommendationProjectedMetricsRequest` models a `recommendationPreferences` member (target `RecommendationPreferences`, carrying `cpuVendorArchitectures`). The handler never reads `input.recommendation_preferences` at all: it is neither used to select which recommendation option is projected, nor bound into anything the response reports, nor digested anywhere. The value is parsed off the wire and thrown away.

The crate reads the identical member on both of its siblings that the model's own shape documentation names alongside this operation:

* `GetRDSDatabaseRecommendations` (the reader of the very recommendation this operation projects metrics for) reads it and carries it into `RDSEffectiveRecommendationPreferences$cpuVendorArchitectures`, and binds it into the page-token selection fingerprint.
* `GetEC2RecommendationProjectedMetrics` — the other projected-metrics reader — reads it and uses it to narrow which candidate options get a projection (`admitted_options(&preferences, &requested_architectures)`).

So the RDS projected-metrics reader is the one path in the crate that takes this member and does nothing with it: two requests that differ only in `recommendationPreferences` are answered identically, and a client cannot tell that the preference it stated reached the service at all. `grep -n recommendation_preferences src/ops` shows the member named only in the generated input struct for this operation and nowhere in its handler body.

## Evidence

Smithy, shape `RecommendationPreferences` (smithy_query query="doc" shape="RecommendationPreferences"), which names this operation explicitly:

  "Describes the recommendation preferences to return in the response of a GetAutoScalingGroupRecommendations, GetEC2InstanceRecommendations, GetEC2RecommendationProjectedMetrics, GetRDSDatabaseRecommendations, and GetRDSDatabaseRecommendationProjectedMetrics request."

Model signature (smithy_query query="operation" operation="GetRDSDatabaseRecommendationProjectedMetrics"):
  "input": { ..., "recommendationPreferences": "RecommendationPreferences" }

The member exists on the generated input type —
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/types/get_rds_database_recommendation_projected_metrics_types.rs:22:
    pub recommendation_preferences: Option<RecommendationPreferences>,

— and the handler body (lines 192-366 of
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_rds_database_recommendation_projected_metrics.rs)
never mentions it. It reads only `input.resource_arn`, `input.period`, `input.start_time`, `input.end_time` and `input.stat`:
  get_rds_database_recommendation_projected_metrics.rs:221: `let Some(parsed) = crate::state::parse_arn(&input.resource_arn) else {`
  get_rds_database_recommendation_projected_metrics.rs:244: `if input.period <= 0 {`
  get_rds_database_recommendation_projected_metrics.rs:336: `.filter(|metric| metric.statistic.as_deref() == Some(input.stat.as_str()))`

Both siblings DO read it:
services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_rds_database_recommendations.rs:273-282:
    // The CPU vendor architectures the request asks its answer to be computed under:
    // "Describes the recommendation preferences to return in the response". ...
    let requested_architectures: Vec<String> = input
        .recommendation_preferences
        .as_ref()
        .and_then(|preferences| preferences.cpu_vendor_architectures.clone())
        .unwrap_or_default();
...get_rds_database_recommendations.rs:370: `store.rds_recommendation(resource, &region, Some(&requested_architectures))`

services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_ec2_recommendation_projected_metrics.rs:288-292:
    let requested_architectures: Vec<String> = input
        .recommendation_preferences
        .as_ref()
        .and_then(|preferences| preferences.cpu_vendor_architectures.clone())
        .unwrap_or_default();
...get_ec2_recommendation_projected_metrics.rs:356: `.admitted_options(&preferences, &requested_architectures)`

Test coverage: services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/tests/all/rds_database_recommendation_projected_metrics.rs exercises this operation but pins no behaviour for `recommendationPreferences`; grep for `recommendationPreferences` in that file returns nothing.

## Steps to Reproduce

1. Call UpdateEnrollmentStatus with status=Active and wait out the analysis delay so the account's RDS analysis is visible.
2. Call GetRDSDatabaseRecommendations for a database and note that `rdsDBRecommendations[0].effectiveRecommendationPreferences.cpuVendorArchitectures` echoes whatever `recommendationPreferences.cpuVendorArchitectures` the request carried — the member is read on that surface.
3. Call GetRDSDatabaseRecommendationProjectedMetrics with resourceArn = that database's ARN, a valid stat/period/startTime/endTime, and recommendationPreferences={"cpuVendorArchitectures":["AWS_ARM64"]}.
4. Call it again with the member omitted entirely.
5. Compare the two responses: they are byte-identical — the member reached the handler and was discarded (src/ops/get_rds_database_recommendation_projected_metrics.rs never references input.recommendation_preferences), unlike the GetEC2RecommendationProjectedMetrics sibling, where the same member changes which options are projected.
