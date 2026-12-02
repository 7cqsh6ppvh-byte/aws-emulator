Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 7d589b45ea2eafceab376fe727f450f5aba918cf

# ListEfficiencyMetrics groups by any recommendation dimension instead of the two its model documents

_Filed: 2026-12-02T13:12:18Z_
_Operation: ListEfficiencyMetrics | Class: validation_

> _Note: this issue was identified against the code base at commit `7d589b45ea2eafceab376fe727f450f5aba918cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ListEfficiencyMetrics` resolves its `groupBy` member through `crate::state::parse_group_dimension`, the helper written for `ListRecommendationSummaries`. That helper admits the ten categorical recommendation dimensions (`AccountId`, `Region`, `CurrentResourceType`/`ResourceType`, `RecommendedResourceType`, `ActionType`, `ImplementationEffort`, `Source`, `CurrencyCode`, `RestartNeeded`, `RollbackPossible`). The Smithy model, however, states the valid values of THIS operation's `groupBy` as account ID and Amazon Web Services Region, in two separate sentences (the operation doc and the member doc).

So a request such as `{"granularity":"Monthly","timePeriod":{...},"groupBy":"CurrencyCode"}` (or `RollbackPossible`, `Source`, `ActionType`, ...) is served 200 with one efficiency series per value of that dimension, rather than refused as a value outside the member's documented set. The handler has the refusal machinery for this already (`unknown_group_by`, which states "{group_by} is not a dimension cost efficiency metrics can be grouped by") — it is simply never reached for those values, because the set it judges against is the one the crate itself documents as the SUMMARY's set, not this operation's.

## Evidence

Model (quoted verbatim), `smithy_query(query="doc", shape="ListEfficiencyMetricsRequest", member="groupBy")`:
  "The dimension by which to group the cost efficiency metrics. Valid values include account ID, Amazon Web Services Region. When no grouping is specified, metrics are aggregated across all resources in the specified time period."
and the operation doc, reproduced in the handler header at src/ops/list_efficiency_metrics.rs:101-104:
  "//! and allows grouping results by account ID, Amazon Web Services Region. Results are"

Handler, src/ops/list_efficiency_metrics.rs:270-277:
```
        let dimension = match &input.group_by {
            None => None,
            Some(group_by) if group_by.trim().is_empty() => return Err(no_group_dimension()),
            Some(group_by) => match crate::state::parse_group_dimension(group_by) {
                Some(dimension) => Some(dimension),
                None => return Err(unknown_group_by(group_by)),
            },
        };
```

The set that helper admits is this crate's SUMMARY set, src/state.rs:799-800 and src/state.rs:775-797:
```
/// Resolve a `groupBy` value, or `None` when it names no dimension a summary can
/// be grouped by.
```
```
/// The dimensions a recommendation summary can be grouped by: the CATEGORICAL
/// recommendation dimensions, ...
pub const GROUP_DIMENSIONS: &[Dimension] = &[
    Dimension::AccountId,
    Dimension::Region,
    Dimension::CurrentResourceType,
    Dimension::RecommendedResourceType,
    Dimension::ActionType,
    Dimension::ImplementationEffort,
    Dimension::Source,
    Dimension::CurrencyCode,
    Dimension::RestartNeeded,
    Dimension::RollbackPossible,
];
```
and the same helper is what `ListRecommendationSummaries` calls, src/ops/list_recommendation_summaries.rs:214:
```
        let dimension = match crate::state::parse_group_dimension(&input.group_by) {
```

Test coverage of the current (over-wide) acceptance: tests/all/unspecified_dimension_refusal.rs:81-89 pins `ListEfficiencyMetrics` + `groupBy: "RollbackPossible"` as a NAMED (served) dimension, and its stated reason is only "The accepted values each row names a dimension from are the categorical recommendation dimensions for a grouping (`state::GROUP_DIMENSIONS`)" (tests/all/unspecified_dimension_refusal.rs:64-66) — i.e. the summaries' set, not this operation's documented one. tests/all/efficiency_metrics.rs:474-480 drives the same read over every entry of `GROUPINGS` (tests/all/recommendation_summaries.rs:37-53).

## Steps to Reproduce

1. Boot the emulator and opt the account into AWS Compute Optimizer (the precondition this read states, see src/ops/list_efficiency_metrics.rs:306-314).
2. POST / with X-Amz-Target: CostOptimizationHubService.ListEfficiencyMetrics and body {"granularity":"Monthly","timePeriod":{"start":"<this month>","end":"<next month>"},"groupBy":"CurrencyCode"}.
3. Observe HTTP 200 with one `efficiencyMetricsByGroup` entry per currency code, i.e. a grouping dimension the member's model documentation does not list as valid.
4. Repeat with groupBy "RollbackPossible", "Source", "ActionType" — all served; only "AccountId" and "Region" are the values the model names.
