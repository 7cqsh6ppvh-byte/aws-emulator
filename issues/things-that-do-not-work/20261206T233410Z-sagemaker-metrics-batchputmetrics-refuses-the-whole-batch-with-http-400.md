Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-metrics-batch-put-metrics-structural-rejections
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-metrics-batch-put-metrics-structural-rejections sagemaker-metrics-batch-put-validation-envelope
Issue-Shape-Id: com.amazonaws.sagemakermetrics#SageMakerMetricsService
Issue-Key: sagemaker-metrics|BatchPutMetrics|2xx->4xx|$.Errors
Issue-Key: sagemaker-metrics|BatchPutMetrics|2xx->4xx|status
Issue-Commit: 5261d09e1d737efe5518168778f9b6b033056fd2

# BatchPutMetrics refuses the whole batch with HTTP 400 where AWS answers HTTP 200 with an empty Errors list

> _Note: this issue was identified against the code base at commit `5261d09e1d737efe5518168778f9b6b033056fd2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchPutMetrics

## Description
Cause 1 of 1: a BatchPutMetrics call that AWS ingests successfully is refused whole, before any data point is ingested, with an HTTP 400 error envelope instead of the modelled 200 success envelope.

AWS: BatchPutMetrics is a PARTIAL-SUCCESS batch operation. Smithy (services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/smithy-model/com-amazonaws-sagemakermetrics-sagemakermetricsservice.json): BatchPutMetrics http {method: PUT, uri: /BatchPutMetrics, code: 200}, input BatchPutMetricsRequest {TrialComponentName: ExperimentEntityName @required @length(1,120) @pattern ^[a-z0-9](-*[a-z0-9]){0,119}$, MetricData: RawMetricDataList @required @length(1,10)}, output BatchPutMetricsResponse {Errors: BatchPutMetricsErrorList of BatchPutMetricsError {Code: PutMetricsErrorCode enum [METRIC_LIMIT_EXCEEDED, INTERNAL_ERROR, VALIDATION_ERROR, CONFLICT_ERROR], MetricIndex: Integer}}; the operation models NO errors at all, so the fate of an individual MetricData item is reported INSIDE the 200 at that item's own index and never as a refusal of the call. Beyond that, recorded behavior only: for the requests these two steps carry, the recording shows HTTP 200 with the response member `Errors` present as the empty list (`{"Errors": []}`) — every point was ingested and nothing was reported at any index. Nothing in the 200 body is a per-run value: `Errors` is a list whose entries are `Code` (one of the four modelled enum values) and `MetricIndex` (the 0-based position of the offending entry in the request's own MetricData list); for these steps that list is empty.

Emulator: both replayed steps answer HTTP 400 and the response carries NO `Errors` member at all (replay detail: "status: expected 200, got 400" / "$.Errors: missing (expected [], got None)"), i.e. an error envelope is serialized in place of BatchPutMetricsResponse. The refusal happens in front of the operation, since the handler (src/ops/batch_put_metrics.rs) can only ever answer 200 with `errors: Some(..)`. The pre-dispatch envelope layer (src/service/envelope.rs) is the layer that can answer 400: it words exactly two of them — `ValidationException` with the constant lowercase `message` "Invalid resource." (`INVALID_RESOURCE`, for a call it reads as naming no trial component) and `SerializationException` with `Message` = the JSON class that arrived followed by the fixed text " is not an expected Json type" (e.g. "STRING_VALUE is not an expected Json type"), where the fixed half is that sentence and the variable half is only the class name of the submitted value. Hypothesis: one of those two fires for these requests — either the trial-component grammar check (`names_a_trial_component`) or the unreadable-value walk that descends INTO batch items (`unreadable_value`/`unreadable_in_items`/`reads_into`, which treat a float member holding text other than a non-finite literal, and a timestamp member holding text its bound @timestampFormat does not parse, as values that never became values) rejects a body AWS reads and ingests. The replay output states the status and the missing member only, so the exact code/sentence the emulator emitted is not asserted here.

Why: a client ingesting training metrics gets a 4xx failure for a batch AWS accepts. Because the operation models no errors, the SDK surfaces this as an unmodelled/service error rather than as a BatchPutMetricsError entry, so retry and reporting logic built on the documented partial-success contract (read `Errors`, retry INTERNAL_ERROR, drop VALIDATION_ERROR) never runs; the metrics are silently never stored and a caller cannot tell which point, if any, was at fault because there is no `MetricIndex` in a 400 body.

Fix: the request-boundary/envelope refusal path for this operation — `crate::service::envelope`'s refusal_of walk (the item-descending unreadable-value pass and the trial-component/unset-member refusals) — must stop refusing the whole call for what these bodies carry and let the generated operation reach `BatchPutMetrics::handle`, which already owns the per-index verdict and always emits `Errors` (the empty list when nothing failed). Only a request whose envelope AWS itself refuses may be answered in front of the operation.

Traces: sagemaker-metrics-batch-put-metrics-structural-rejections#task#6 (representative) and sagemaker-metrics-batch-put-validation-envelope#task#5 — one divergence cluster, divergence_key service=sagemaker-metrics|BatchPutMetrics|status=200->400|keys=$.Errors,status. Not covered by the one open sagemaker-metrics issue, 20261205T173955Z-sagemaker-metrics-batchgetmetrics-maintainability--r3.md, which is a BatchGetMetrics maintainability finding about where the MetricQueries item-shape pairing is stated.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up: /__admin/health 200, data listener accepting; 26 steps, 24 passed, 2 mismatched, score 92.3%).

Cluster (verdict: mismatch, service sagemaker-metrics, operation BatchPutMetrics, affected_count 2, stub_path empty, owned_by empty):
  expected_status: 200
  actual_status:   400
  detail: "status: expected 200, got 400" / "$.Errors: missing (expected [], got None)"
  affected: sagemaker-metrics-batch-put-metrics-structural-rejections#task#6, sagemaker-metrics-batch-put-validation-envelope#task#5

Expected (AWS, recorded): HTTP 200 with BatchPutMetricsResponse carrying `Errors` as the empty list — no per-index BatchPutMetricsError entry.
Actual (emulator): HTTP 400 with an error envelope; the response contains no `Errors` member, so the modelled success shape is not served at all.

Model evidence (smithy_query, model_path services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/smithy-model/com-amazonaws-sagemakermetrics-sagemakermetricsservice.json): BatchPutMetrics declares `errors: []` and http code 200; BatchPutMetricsResponse.Errors targets BatchPutMetricsErrorList of BatchPutMetricsError{Code: PutMetricsErrorCode, MetricIndex: Integer} — i.e. item faults are reported inside the 200, not as a call-level 4xx.

Code evidence: src/ops/batch_put_metrics.rs can only return Ok(BatchPutMetricsOutput{errors: Some(..)}) (SUCCESS_STATUS = 200) or the IAM/INVALID_RESOURCE refusal, and src/service/envelope.rs is the pre-dispatch layer that answers 400 (`VALIDATION_EXCEPTION` + "Invalid resource."; `SERIALIZATION_EXCEPTION` + "<CLASS>_VALUE is not an expected Json type").

## Steps to Reproduce
1. git clone the project repo and build/boot the emulator from the checkout.
2. Replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Inspect fixture sagemaker-metrics-batch-put-metrics-structural-rejections, step task#6: it issues PUT /BatchPutMetrics against the sagemaker-metrics endpoint with the body that step records.
4. Observe the emulator answers HTTP 400 with an error envelope and no `Errors` member, while the recording for that step is HTTP 200 with `{"Errors": []}`.
5. Same divergence at fixture sagemaker-metrics-batch-put-validation-envelope, step task#5.
6. After a fix, re-replay both fixture steps: each must return HTTP 200 and a BatchPutMetricsResponse whose `Errors` member is present and empty.
