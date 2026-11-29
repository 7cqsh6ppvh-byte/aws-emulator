Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: aac429aa1f785e48f53d540a18cc437e9038b5c9

# The idle store's own doc says an unanalysed resourceArns entry is what puts that ARN in the response's `errors` list; the reader reports an always-empty `errors` and nothing ever builds an idle error

_Filed: 2026-11-29T19:11:04Z_
_Operation: GetIdleRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `aac429aa1f785e48f53d540a18cc437e9038b5c9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`IdleRecommendationStore::get` documents its `None` answer as the condition that puts a requested ARN into a response's `errors` list. No code in the crate does that: `GetIdleRecommendations` always answers `errors: Some(Vec::new())` and states the opposite rule in its own comment (a resource with no idle analysis "is simply absent from the answer and reported as no failure of this request"), and the only two callers of `get` use it for something else entirely — the EC2 instance reader's `idle` flag (`src/ops/get_ec2_instance_recommendations.rs:357`) and the instance export row (`src/state/export.rs:1221`). So the crate carries two contradictory statements about where an unanalysed `resourceArns` entry of this surface is reported, and a maintainer reading the store cannot tell which one the service implements. This is the same shape as the already-filed ECS issue "Handler comment says a serviceArn of another Region is reported in `errors`; the code and the state helper it calls both say it is reported nowhere", for a different operation.

## Evidence

The store's doc — `src/state/idle.rs:229-234`:
```
    /// The analysis held for the resource `resource_arn` names, or `None` when the service
    /// holds none — which is what puts that ARN in a response's `errors` list. The lookup is
    /// region-free, so an ARN naming the resource at any regional endpoint finds it.
    pub fn get(&self, resource_arn: &str) -> Option<&IdleResourceAnalysis> {
        self.by_identity.get(&identity_of_arn(resource_arn)?)
    }
```
The reader states and implements the opposite — `src/ops/get_idle_recommendations.rs:424-436`:
```
        Ok(GetIdleRecommendationsOutput {
            next_token,
            idle_recommendations: Some(page),
            // `errors` lists the resources an idle analysis REJECTED, not the ones it has not
            // reached: a resource this service holds no idle recommendation for is one
            // Compute Optimizer has not analysed yet, ... so it is simply absent from the
            // answer and reported as no failure of this request ...
            errors: Some(Vec::new()),
        })
```
and the reader never calls `get` at all: its selection is `resource_arns.is_empty() || recommendation.resource_arn ... contains(arn)` (`src/ops/get_idle_recommendations.rs:376-384`), so an ARN the store holds nothing for is dropped silently. The only callers of `get` are `src/ops/get_ec2_instance_recommendations.rs:357` (`let idle = guard.idle_recommendations.get(arn).is_some();`) and `src/state/export.rs:1221` (`let idle = self.idle_recommendations.get(&arn).is_some();`) — neither builds an `errors` entry.

Test coverage: `tests/all/unanalysed_resources_are_empty_results.rs:278` and `:341` pin the reader's behaviour ("an account with nothing analysed reports the empty list, and still no error"), so it is the store's doc sentence that describes nothing the crate does.

## Steps to Reproduce

1. Read `src/state/idle.rs:229-231`: a `None` from the idle store is documented as what puts the ARN in a response's `errors` list.
2. Read `src/ops/get_idle_recommendations.rs:424-436`: the reader hardcodes `errors: Some(Vec::new())` and documents the opposite rule.
3. grep the crate for callers of `idle_recommendations.get(` — only the EC2 instance reader's `idle` flag and the instance export row; no path builds an `IdleRecommendationError`.
4. Call GetIdleRecommendations with {"resourceArns": ["arn:aws:ec2:us-east-1:<account>:natgateway/nat-doesnotexist"]} and observe `idleRecommendations: []` with `errors: []` — no entry for the named ARN, which one of the two quoted statements must be corrected to describe.
