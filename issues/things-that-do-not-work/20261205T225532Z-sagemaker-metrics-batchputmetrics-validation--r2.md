Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 11317d2b98ea2aadb619127d62064d6261538a34

# BatchPutMetrics ingests a TrialComponentName the model says must be entirely lowercase, reporting nothing

_Filed: 2026-12-05T22:55:32Z_
_Operation: BatchPutMetrics | Class: validation_

> _Note: this issue was identified against the code base at commit `11317d2b98ea2aadb619127d62064d6261538a34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`BatchPutMetrics` takes the modelled constraints of its input OFF the request boundary (`skip_validation`) and then judges none of them, so a request whose `TrialComponentName` is not entirely lowercase — the one thing the model's own documentation sentence states about that member — is answered HTTP 200 with an empty `Errors` list and the series is persisted under that name.

The crate removes the framework's constraint walk from `TrialComponentName` (`@length 1..120`, `@pattern ^[a-z0-9](-*[a-z0-9]){0,119}$`) on the stated grounds that this service reports a batch's faults per item inside a 200 instead; the envelope layer then refuses only a name that states NO value, and the handler explicitly declares that the modelled `PutMetricsErrorCode::VALIDATION_ERROR` is reported for no point at all. The net effect is that the requirement is enforced in no layer: not at the boundary (skip_validation), not by the envelope (which only refuses an unset name), and not per index (the handler reports `INTERNAL_ERROR`, `CONFLICT_ERROR` and `METRIC_LIMIT_EXCEEDED` only). The same hole swallows `RawMetricData.Step`'s `@range min 0` and `MetricName`'s `@length 1..255`, which the types module says are "reported at its own index inside a 200 response" but which the handler stores as sent.

The defect is that a documented input rule is accepted silently and written into persistent state; the issue does not prescribe where the refusal must be worded.

## Evidence

MODEL (the sentence that itself states the behaviour) — smithy_query(query="doc",shape="BatchPutMetricsRequest",member="TrialComponentName"): "The name of the Trial Component to associate with the metrics. The Trial Component name must be entirely lowercase." The member is `@length 1..120` with `@pattern ^[a-z0-9](-*[a-z0-9]){0,119}$` (OPERATIONS.md:36).

CODE — the boundary check is removed: services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/ops/types/batch_put_metrics_types.rs:14-21: "`skip_validation` names both members: `ExperimentEntityName`'s `@length 1..120` and `@pattern` ... everything else about a batch is reported per data point inside a 200 response." / `skip_validation = ["TrialComponentName", "MetricData"]`.

CODE — nothing is reported per item either: src/ops/batch_put_metrics.rs:48-49: "`VALIDATION_ERROR`, the fourth modelled code, is reported for no point: this service judges nothing about a point it can store." and src/ops/batch_put_metrics.rs:17-20: "The modelled constraints of a batch (`MetricName` 1..255 matching `^.+$`, `Step` >= 0, `TrialComponentName` matching `^[a-z0-9](-*[a-z0-9]){0,119}$`, 1..10 data points) are NOT refused in front of this handler ... so a point outside one of them is stored as sent."

CODE — the name is written into state as sent: src/ops/batch_put_metrics.rs:260-265: "// Stored under the name as written: trimming would silently rename a caller's metric." / `match state.record(&input.trial_component_name, &raw.metric_name, datum)`.

CODE — the only envelope refusal for this member is an UNSET one: src/service/envelope.rs:205-212 `fn unset_member_refusal_for(...)` → `"TrialComponentName" => Some(Refusal::InvalidResource)`, reached only when `carries_no_value(...)` is true (src/service/envelope.rs:723-748: "absent, JSON `null`, an empty list or blank text").

REPO INCONSISTENCY — the same types module claims the point-level constraints it unhooks ARE reported per index: src/ops/types/batch_put_metrics_types.rs:29-32: "`skip_validation` names the constrained members of one data point: `MetricName`'s `@length 1..255`/`@pattern` and `Step`'s `@range min 0`. A point's fate is reported at its own index inside a 200 response (`BatchPutMetricsError.Code`/`MetricIndex`)" — while src/ops/batch_put_metrics.rs:48-55 says a `Step` "is stored as sent" and no index ever carries `VALIDATION_ERROR`.

TEST COVERAGE — the current behaviour is pinned: tests/all/metrics_roundtrip.rs:1004-1014 row "uppercase-trial-component-name" sends `"TrialComponentName": "TC-Boundary"` and asserts `ServedAs::Ingested` ("// ExperimentEntityName must be entirely lowercase; the point is still ingested."), and tests/all/metrics_roundtrip.rs:1015-1025 row "negative-step" ("// Step is modelled @range min 0.") asserts the same. The stated reason for those rows (metrics_roundtrip.rs:932-936: "this service judges its own members, per item, inside a 200 response") does not hold for these rows: no per-item verdict is produced for them at all.

## Steps to Reproduce

1. PUT /BatchPutMetrics with body {"TrialComponentName":"TC-Boundary","MetricData":[{"MetricName":"loss","Timestamp":1700000000,"Step":0,"Value":1.0}]}
2. Observe HTTP 200 with "Errors": [] — the name is neither refused nor reported at any index, although the model documents "The Trial Component name must be entirely lowercase" and constrains the member with @pattern ^[a-z0-9](-*[a-z0-9]){0,119}$
3. POST /BatchGetMetrics with one query {"MetricName":"loss","ResourceArn":"arn:aws:sagemaker:us-east-1:123456789012:experiment-trial-component/TC-Boundary","MetricStat":"Last","Period":"IterationNumber","XAxisType":"IterationNumber"} — the point reads back, proving the non-lowercase name was persisted as a store key (src/state.rs:188-195)
4. Repeat step 1 with "Step": -1 (model @range min 0) and with a "MetricName" of 400 characters (model @length 1..255): both are ingested with an empty Errors list, so the modelled PutMetricsErrorCode::VALIDATION_ERROR is produced by no code path in the crate (src/ops/batch_put_metrics.rs:114-121 defines only the other three codes)
