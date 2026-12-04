Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: d33ce7f6ca007fbefb2af322a5452b4e5cea89e4

# A TrialComponentName containing '/' is ingested into a series no ResourceArn can ever address, so the points are permanently unreadable

_Filed: 2026-12-02T21:55:49Z_
_Operation: BatchPutMetrics | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `d33ce7f6ca007fbefb2af322a5452b4e5cea89e4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`BatchPutMetrics` deliberately does not refuse a `TrialComponentName` outside the modelled pattern — it is named in `skip_validation` and the handler stores it "as sent". The store key is therefore the name verbatim, including a `/` the modelled pattern `^[a-z0-9](-*[a-z0-9]){0,119}$` would have excluded.

But the only way to address a stored series is `BatchGetMetrics`, whose `trial_component_of` takes the ARN's LAST `/`-separated segment. For a key containing a `/` no reference exists that resolves to it: a put of "tc/sub" stores under "tc/sub", while the ARN `…:experiment-trial-component/tc/sub` resolves to "sub". The call answers 200 with an empty `Errors` list — the crate's own signal that every point was ingested — and the points then sit in the store for the life of the process, unreachable by every later request.

That contradicts two statements of the state module: that the map key "is also the final path segment of a `MetricQuery.ResourceArn`" (it cannot be, for a key holding a `/`), and that "a point written by one request is read by every later one". It also diverges from the sibling path for a name this store will not serve: `record` refuses a name past `MAX_NAME_BYTES` with a per-index `METRIC_LIMIT_EXCEEDED` and "stores nothing", rather than accepting it into a series nothing can read.

## Evidence

The name is stored verbatim: `src/ops/batch_put_metrics.rs:249-254` — "// Stored under the name as written: trimming would silently rename a caller's metric." followed by `match state.record(&input.trial_component_name, &raw.metric_name, datum)`, and the handler's own header, `src/ops/batch_put_metrics.rs:17-21`: "The modelled constraints of a batch (… `TrialComponentName` matching `^[a-z0-9](-*[a-z0-9]){0,119}$`, 1..10 data points) are NOT refused in front of this handler (`skip_validation` in `super::types`) … so a point outside one of them is stored as sent." The only name `record` rejects is one past the byte cap — `src/state.rs:162-164`: `if trial_component_name.len() > MAX_NAME_BYTES || metric_name.len() > MAX_NAME_BYTES { return Err(RecordRejection::MetricLimitExceeded); }`.

The read side can never produce such a key — `src/ops/batch_get_metrics.rs:473-476`:
```
fn trial_component_of(resource_arn: &str) -> Option<&str> {
    let (_, name) = resource_arn.rsplit_once('/')?;
    (!crate::service::member_text::states_no_value(name)).then_some(name)
}
```
and the handler doc that states the rule, `src/ops/batch_get_metrics.rs:11-13`: "1. `ResourceArn` resolves to a trial component: the name is the ARN's final `/`-separated segment, matched against the `TrialComponentName` the points were written under."

Both sides of the broken invariant are stated in the state module — `src/state.rs:124-126`: "/// Trial component name (the `BatchPutMetrics.TrialComponentName`, which is also the final path segment of a `MetricQuery.ResourceArn`) -> that component's metrics." and `src/state.rs:5-8`: "`BatchPutMetrics` appends raw data points to a trial component's named series, and `BatchGetMetrics` aggregates those same points. Both operations reach this one struct through [`service_state`], so a point written by one request is read by every later one." The sibling treatment of a name this store will not serve, `src/state.rs:44-48`: "this service does not refuse a name for those bounds … A point naming something longer is refused for its own index with the modelled `PutMetricsErrorCode::METRIC_LIMIT_EXCEEDED`, and stores nothing."

No test covers a name containing `/`: the per-item constraint table `tests/all/metrics_roundtrip.rs:1004-1025` covers only an uppercase name ("uppercase-trial-component-name" -> ServedAs::Ingested) and a negative `Step`.

## Steps to Reproduce

1. PUT /BatchPutMetrics with {"TrialComponentName":"tc/sub","MetricData":[{"MetricName":"loss","Timestamp":1700000000,"Step":0,"Value":1.0}]} — answered 200 with "Errors":[] (nothing refuses the name: src/state.rs:162-164 checks only the byte cap), so the point is stored under the key "tc/sub" (src/ops/batch_put_metrics.rs:254).
2. POST /BatchGetMetrics with {"MetricQueries":[{"MetricName":"loss","ResourceArn":"arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/tc/sub","MetricStat":"Last","Period":"IterationNumber","XAxisType":"IterationNumber"}]} — the ARN passes the pattern check, trial_component_of resolves "sub" (src/ops/batch_get_metrics.rs:474) and the result is Status=Complete with empty XAxisValues/MetricValues.
3. Try any other reference: every ResourceArn resolves to the text after its last '/', so no request can name the key "tc/sub". The accepted point is unreadable for the life of the process, contradicting src/state.rs:7-8 ("a point written by one request is read by every later one") and src/state.rs:124-126 (the key "is also the final path segment of a `MetricQuery.ResourceArn`").
