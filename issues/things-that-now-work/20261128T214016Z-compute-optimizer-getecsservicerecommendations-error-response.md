Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: f00d16e8e471e07ac6d35ff544ac03f5d21434a7

# Handler comment says a serviceArn of another Region is reported in `errors`; the code and the state helper it calls both say it is reported nowhere

_Filed: 2026-11-28T21:40:16Z_
_Operation: GetECSServiceRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `f00d16e8e471e07ac6d35ff544ac03f5d21434a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The `GetECSServiceRecommendations` handler states, immediately above the candidate sweep, that a requested `serviceArns` entry naming another Region is given no configuration and that this "is what reports it in `errors`". The code under that comment does the opposite: a candidate with no configuration makes `crate::state::ecs_service_recommendation` return `EcsNoAnalysis::NotAnalysed`, and the handler's match arm for `NotAnalysed` is empty — the service appears in neither `ecsServiceRecommendations` nor `errors`. The helper's own doc, and the `NotAnalysed` variant's doc, state that third behaviour ("reports it as unanalysed", "the resource is absent from every answer and no request has failed"), which is also what the handler's second comment says and what the rest of the crate does for an identifier it holds no recommendation for. So the crate states two mutually exclusive rules for the same input, five lines apart in one file, and a maintainer reading the first one cannot tell what a named-but-absent ARN actually does. Only one of the two can stand; the code, the helper doc and the crate-wide convention agree with each other, so the handler's claim about `errors` is the odd one out.

## Evidence

services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_ecs_service_recommendations.rs:372-374 — "// A requested ARN that names another region names no service of this regional / // endpoint: it is given no configuration here, which is what reports it in `errors` / // exactly as an ARN naming a service that does not exist is reported."

The code under it, same file:467 — `Err(crate::state::EcsNoAnalysis::NotAnalysed) => {}` — with its own comment at :455-457: "A service the analysis has merely not reached — nothing is recorded for it, or no observation of it falls in the look-back period — is no failure of the request at all, so it is absent from the answer either way."

What produces `NotAnalysed` for a configuration-less candidate: services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/state/ecs_recommendations.rs:333-335 — `let Some(config) = &candidate.config else { return Err(EcsNoAnalysis::NotAnalysed); };`

And the helper that builds a named candidate, whose doc contradicts the handler comment: src/state/ecs_recommendations.rs:114-116 — "An ARN that names another region names no service of this regional endpoint, so it is given no configuration — which is what reports it as unanalysed exactly as an ARN naming a service that does not exist is reported." plus the variant doc at :78-82 — "so there is no recommendation yet ... the resource is absent from every answer and no request has failed."

Test coverage: tests/all/ecs_service_recommendations.rs and tests/all/ecs_service_recommendation_projected_metrics.rs:682 `a_service_of_another_region_is_not_this_endpoints` exercise the cross-Region ARN path.

## Steps to Reproduce

1. Read services/.../src/ops/get_ecs_service_recommendations.rs:366-376 — the comment says a requested ARN of another Region ends up in the response's `errors` list.
2. Read the loop body at :446-468 of the same file — `EcsNoAnalysis::NotAnalysed` is mapped to `{}`, so nothing is pushed to `errors` and nothing to `ecsServiceRecommendations`.
3. Read src/state/ecs_recommendations.rs:333-335 — a candidate whose `config` is `None` (which is exactly what `ecs_named_candidate` produces for an ARN of another Region, :122-124) yields `NotAnalysed`.
4. Call GetECSServiceRecommendations with a single `serviceArns` entry whose ARN names another Region: the answer is `{"ecsServiceRecommendations": [], "errors": []}` — not the `errors` entry the handler comment promises.
