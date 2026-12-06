Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 781c1d37166ef22690f75959b7e8d6c529d40fa3

# The shared Filters validator admits filter values the model documents as invalid for the surface being filtered

_Filed: 2026-12-04T23:03:40Z_
_Operation: GetEC2InstanceRecommendations | Class: validation_

> _Note: this issue was identified against the code base at commit `781c1d37166ef22690f75959b7e8d6c529d40fa3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`Filter$values` documents the valid values of this parameter PER FILTER NAME AND PER RESOURCE TYPE being filtered: `Finding` takes `Underprovisioned`/`Overprovisioned`/`Optimized` when filtering EC2 instance results, `Optimized`/`NotOptimized` when filtering Auto Scaling group results, and `RecommendationSourceType` takes `Ec2Instance` or `AutoScalingGroup` — full stop.

The crate's one validator for this surface (`crate::state::resource_filter_rejection`, called by `GetEC2InstanceRecommendations`, `GetAutoScalingGroupRecommendations` and the two exports of the same recommendations) instead checks each value against the WHOLE enum of the member the name selects on: the four-value `Finding` enum and the sixteen-value `RecommendationSourceType` enum. So a request is accepted and answered 200 with an empty selection — the outcome the crate's own comment says this check exists to prevent ("refused rather than silently matching nothing") — for values the model states are not valid for this parameter at all:

* `GetEC2InstanceRecommendations` with `Finding=NotOptimized` (valid only when filtering Auto Scaling groups),
* `GetAutoScalingGroupRecommendations` with `Finding=Underprovisioned` or `Overprovisioned` (valid only when filtering EC2 instances),
* either reader (and either export) with `RecommendationSourceType` set to any of the other fourteen enum values — `EbsVolume`, `DynamoDBTable`, `WorkSpaces`, … — where the model admits only `Ec2Instance` or `AutoScalingGroup`.

A caller that misspells its intent this way is told "this account has no such recommendations" instead of being told its filter value is not valid, which is exactly what the modelled `InvalidParameterValueException` ("The value supplied for the input parameter is out of range or not valid") is for and what every other filter-vocabulary check in this crate answers.

## Evidence

Smithy model, `Filter$values` documentation (smithy_query query="doc" shape="Filter" member="values"), verbatim:

  "The valid values for this parameter are as follows, depending on what you specify for the `name` parameter and the resource type that you wish to filter results for:
   - Specify `Optimized` or `NotOptimized` if you specify the `name` parameter as `Finding` and you want to filter results for Auto Scaling groups.
   - Specify `Underprovisioned`, `Overprovisioned`, or `Optimized` if you specify the `name` parameter as `Finding` and you want to filter results for EC2 instances.
   - Specify `Ec2Instance` or `AutoScalingGroup` if you specify the `name` parameter as `RecommendationSourceType`."

The enums the crate validates against instead (smithy_query query="shape" shape="Finding,RecommendationSourceType"): `Finding` = [Underprovisioned, Overprovisioned, Optimized, NotOptimized]; `RecommendationSourceType` = [Ec2Instance, AutoScalingGroup, EbsVolume, LambdaFunction, EcsService, License, RdsDBInstance, RdsDBInstanceStorage, AuroraDBClusterStorage, NatGateway, DynamoDBTable, ElastiCacheCluster, MemoryDBCluster, DocumentDBCluster, WorkSpaces, SageMakerEndpoint].

The code — `services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state.rs:2875-2885`:

```
fn resource_filter_vocabulary(name: &str) -> Option<&'static [&'static str]> {
    match name {
        FILTER_FINDING => Some(FINDING_VALUES),
        FILTER_RECOMMENDATION_SOURCE_TYPE => Some(RECOMMENDATION_SOURCE_TYPE_VALUES),
```

used by the one validator, `state.rs:2813-2824`, which refuses only a value outside that whole-enum set — while the same function's own doc states the rule it is meant to apply (`state.rs:2790-2792`): "`name` is a `FilterName` and the values a filter carries are the value set of the member that name selects on. A name or a value outside those sets is refused rather than silently matching nothing".

The handlers that call it with no further value check:
* `src/ops/get_ec2_instance_recommendations.rs:214-218` — `if let Some(reason) = crate::state::resource_filter_rejection(input.filters.as_deref().unwrap_or_default()) { return Err(invalid_parameter(reason)); }`
* `src/ops/get_auto_scaling_group_recommendations.rs:274-278` — the same call.
* `src/ops/export_ec2_instance_recommendations.rs:225` and `src/ops/export_auto_scaling_group_recommendations.rs:229` — `filter_rejection: crate::state::resource_filter_rejection`.

Current behaviour is pinned by the crate's own tests, which assert acceptance rather than refusal — `tests/all/ec2_instance_recommendations.rs:1040-1044` and `:1070-1074`:

```
        (
            "a Finding nothing in the analysis reaches",
            json!([{"name": "Finding", "values": ["NotOptimized"]}]),
            Vec::new(),
        ),
...
        (
            "another RecommendationSourceType",
            json!([{"name": "RecommendationSourceType", "values": ["EbsVolume"]}]),
            Vec::new(),
        ),
```

Those two rows treat the values as "a filter that selects nothing"; the quoted model sentence says they are not valid values of the parameter for this surface, so the reason the rows state ("nothing in the analysis reaches" it / "another" source type) does not hold.

## Steps to Reproduce

1. Opt the account in: UpdateEnrollmentStatus {"status":"Active","includeMemberAccounts":false}.
2. Call GetEC2InstanceRecommendations with {"filters":[{"name":"Finding","values":["NotOptimized"]}]} — observe HTTP 200 with instanceRecommendations: [], where Filter$values documents the valid Finding values for EC2 instance results as Underprovisioned, Overprovisioned or Optimized (expected 400 InvalidParameterValueException).
3. Call GetEC2InstanceRecommendations with {"filters":[{"name":"RecommendationSourceType","values":["EbsVolume"]}]} — observe HTTP 200 with an empty list, where the member documents only Ec2Instance or AutoScalingGroup as valid values for that filter name.
4. Call GetAutoScalingGroupRecommendations with {"filters":[{"name":"Finding","values":["Underprovisioned"]}]} — observe HTTP 200 with an empty list, where the member documents the valid Finding values for Auto Scaling group results as Optimized or NotOptimized.
5. Repeat steps 2-4 against ExportEC2InstanceRecommendations / ExportAutoScalingGroupRecommendations (same shared validator) — the export job is admitted and written with a filter value the model does not admit.
