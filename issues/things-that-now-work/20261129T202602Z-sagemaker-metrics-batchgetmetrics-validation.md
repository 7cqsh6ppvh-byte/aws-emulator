Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 2544fa8e66e7a199d0d006b92d1c7e512916015f

# A body that declares MetricQueries twice can empty the batch past the no-queries refusal, and the handler then takes the IAM decision on ZERO resources

_Filed: 2026-11-29T20:26:02Z_
_Operation: BatchGetMetrics | Class: validation_

> _Note: this issue was identified against the code base at commit `2544fa8e66e7a199d0d006b92d1c7e512916015f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Two paths of this crate decide the resources a `BatchGetMetrics` addresses. The envelope path (`resources_submitted`) explicitly substitutes `ANY_RESOURCE` when the batch addresses nothing, and its doc states the invariant: "every request this service serves is decided on at least one resource". The handler path does NOT: it hands `authorization::refusal` whatever `referenced_resources` returned, and that is an EMPTY vector for an empty `metric_queries` — `authorize_each` walks the resources with `try_for_each`, so zero resources is vacuously `Ok(())` and NO authorization decision is taken at all.

An empty batch is reachable on the handler path because the envelope's unset-member pass reads only the FIRST body key naming a member while the codec assigns the LAST occurrence (same seam as the BatchPutMetrics/validation issue): a body declaring `MetricQueries` twice, the second time as `[]`, is admitted by the envelope (the first occurrence is a non-empty list, so `carries_no_value` is false) and then deserialized to an empty `metric_queries`. The modelled operation runs, skips IAM entirely, and answers HTTP 200 with `MetricQueryResults: []` — for a request whose envelope this service refuses with HTTP 500 and no detail, and which an unauthorized caller must not have served at all (the envelope path answers that same body's IAM decision against `ANY_RESOURCE` before wording any refusal).

## Evidence

The invariant the handler path breaks — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/authorization.rs:167-170` and the code that keeps it at `:215-218`:
```
/// A request that addresses no resource of its own — a batch carrying no item at all — is
/// judged against [`ANY_RESOURCE`], as a query carrying no reference is, so every request this
/// service serves is decided on at least one resource.
...
    if addressed.is_empty() {
        return vec![ANY_RESOURCE.to_string()];
    }
    addressed
```
The handler path with no such fallback — `src/ops/batch_get_metrics.rs:603-613`:
```
        let resources = crate::service::authorization::referenced_resources(
            input
                .metric_queries
                .iter()
                .map(|query| query.resource_arn.as_str()),
        );
        if let Some(denial) =
            crate::service::authorization::refusal(&*self.engine, ctx, Self::NAME, &resources)
```
where `referenced_resources` returns an empty `Vec` for an empty iterator (`src/service/authorization.rs:124-142`, pinned by its own test row `src/service/authorization.rs:358`: `("no element at all", Vec::new(), Vec::new())`), and an empty slice is allowed unconditionally — `services/service-com-amazonaws-sagemaker-sagemaker/src/service/authorization.rs:117-119`:
```
    resources
        .iter()
        .try_for_each(|resource| decide(&caller, &documents, boundary.as_ref(), &action, resource))
```

How an empty batch reaches the handler — the envelope refuses a batch carrying no query (`src/service/envelope.rs:33-34`: "a `BatchGetMetrics` that carries no queries to answer: HTTP 500 with NO detail member at all"; `src/service/envelope.rs:181-182`: `"MetricQueries" => Some(Refusal::NoDetail)`), but it judges only the FIRST key naming the member — `src/service/envelope.rs:598-617`:
```
    declared_members(shape, submitted)
        .find(|(member, _)| member.member_name() == Some(member_name))
        .map(|(_, held)| held)
...
        carries_no_value(submitted_value(input, members, name)).then_some(refusal)
```
against its own claim at `src/service/envelope.rs:569-575` ("A key the body declares twice is walked twice, as the text carries it. ... so every pass of this layer reads a key the way the codec reads it") and the codec's last-wins reading — `vendor/smithy-schema-server/src/json.rs:795-813` (the consumer is called once per `ObjectKey`) with `vendor/smithy-macros/src/lib.rs:2770` (`#slot_ident = ::std::option::Option::Some(...)` per occurrence).

The answer that is produced instead of a refusal — `src/ops/batch_get_metrics.rs:645-670`: the per-query map over an empty `metric_queries` yields `Ok(BatchGetMetricsOutput { metric_query_results: Some(results) })` with `results == []`.

Test coverage: no test sends a duplicated body key (`grep -n 'twice|duplicate'` over `src/` and `tests/` matches only the doc at `src/service/envelope.rs:569`, `src/service/authorization.rs:317` "the same reference twice" — two ARNs in one batch — and `tests/all/metrics_roundtrip.rs:1343` "Written twice"), and the authorization suites always drive a non-empty batch (`tests/all/envelope_refusal_authorization.rs:659`, `:709`). A fix changes no existing assertion.

## Steps to Reproduce

1. Read src/service/authorization.rs:167-170 with :215-218: a request addressing nothing is judged against ANY_RESOURCE, so every served request is decided on at least one resource.
2. Send POST /BatchGetMetrics with the RAW body (duplicate keys do not survive serde_json::json!): {"MetricQueries":[{"MetricName":"loss","ResourceArn":"arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/tc-1","MetricStat":"Last","Period":"OneHour","XAxisType":"Timestamp"}],"MetricQueries":[]}
3. Observed: HTTP 200 with {"MetricQueryResults":[]} — src/service/envelope.rs:603-605 reads the first "MetricQueries" (a non-empty list) so no NoDetail refusal is derived, while vendor/smithy-macros/src/lib.rs:2770 hands the handler the second one ([]).
4. Expected from the quoted rules: either the envelope's no-queries refusal (HTTP 500, no detail member, per src/service/envelope.rs:33-34) or, for a caller IAM does not allow, the 403 AccessDeniedException the envelope path derives from resources_submitted's ANY_RESOURCE fallback.
5. Confirm IAM is skipped: repeat the same request with credentials for a principal whose identity-based policies allow nothing (the setup of tests/all/resource_arn_refusal.rs:1177). The call still answers HTTP 200, because src/ops/batch_get_metrics.rs:609-610 passes an empty resource slice and services/service-com-amazonaws-sagemaker-sagemaker/src/service/authorization.rs:117-119 try_for_each over zero resources returns Ok(()).
