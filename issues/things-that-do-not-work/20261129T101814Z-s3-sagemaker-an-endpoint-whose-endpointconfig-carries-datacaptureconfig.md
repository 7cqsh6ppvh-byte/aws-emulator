Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative
Issue-Key: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative|_poll_for_objects#25|Timeout|time.sleep(interval_s)
Issue-Commit: 67a5a87400251f595d39acd4e3ca819cc8784d67

# s3__sagemaker: an endpoint whose EndpointConfig carries DataCaptureConfig still publishes no capture object under DestinationS3Uri, so the capture-delivery IAM boundary stays unobservable

> _Note: this issue was identified against the code base at commit `67a5a87400251f595d39acd4e3ca819cc8784d67`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeEndpoint

## Description
One net-new root cause under the `### s3__sagemaker` suite heading. Cause 1 of 1: an endpoint created from an EndpointConfig that carries DataCaptureConfig (EnableCapture=true, InitialSamplingPercentage=100, CaptureOptions=[{Input},{Output}], DestinationS3Uri=s3://<capture-bucket>/<prefix>/<label>) serves InvokeEndpoint but never publishes any capture object beneath DestinationS3Uri, not even for the POSITIVE control whose execution role explicitly holds s3:PutObject on that prefix. Because the granted side never delivers, the authorization boundary on capture delivery (delivery suppressed only when the execution role lacks s3:PutObject on the destination, with inference still answered 200) cannot be observed at all.

Status of prior filings: the FIXED issue 20261116T013127Z-s3-sagemaker-endpoint-data-capture-never-lands-so.md carried exactly this check's replay key and claimed this cause fixed; the check still fails with the same non-converging capture poll. This failure is NOT a refusal — no error code and no non-2xx is returned anywhere in the flow; the check is killed at the harness budget — so it is filed as the still-present defect rather than as a reopened refusal. Cross-reference, covering nothing here: the open issue 20261126T055909Z-s3-sagemaker-2-net-new-causes-the-train.md describes the same missing side effect as its Cause 2 but carries only the replay keys of s3__sagemaker.sagemaker-endpoint-config-model-data-url-resolution and s3__sagemaker.sagemaker-endpoint-invocation-output-captured-to-s3, not this check's.

AWS: Smithy (com.amazonaws.sagemaker) DataCaptureConfig is "Configuration to control how SageMaker AI captures inference data": EnableCapture (boolean, "Whether data capture should be enabled or disabled (defaults to enabled)"), InitialSamplingPercentage -> SamplingPercentage required @range 0..100 ("The percentage of requests SageMaker AI will capture"), DestinationS3Uri required @length 0..512 @pattern ^(https|s3)://([^/])/?(.*)$ ("The Amazon S3 location used to capture the data"), CaptureOptions -> CaptureOptionList required @length 1..32 with CaptureOption.CaptureMode a required enum (Input | Output | InputAndOutput), optional KmsKeyId and CaptureContentTypeHeader; DescribeEndpoint reports the active configuration as DataCaptureConfigSummary with required EnableCapture, CaptureStatus, CurrentSamplingPercentage and DestinationS3Uri. For the delivery leg the model says nothing — recorded behavior only: with capture enabled at 100% sampling, AWS writes newline-delimited JSON capture objects beneath DestinationS3Uri on a key path that carries the endpoint name and the variant name, each record pairing captureData.endpointInput with the matching captureData.endpointOutput for the configured CaptureOptions; the write is performed by the endpoint AS its ExecutionRoleArn, so an endpoint whose role lacks s3:PutObject on that prefix still answers InvokeEndpoint with HTTP 200 (inference is unaffected) while no capture object appears, and a sibling endpoint whose role does hold the grant does get capture objects for the same payloads. Hosting itself is never gated on the capture grant: both endpoints reach EndpointStatus InService.

Emulator: the check never reaches any capture assertion. Replay detail: "Error: Check timed out after 60.0s" (60 s is the harness budget, not a requirement). After both endpoints are terminal, the check's only unbounded wait is the positive-control poll of ListObjectsV2 under <capture-prefix>/withwrite/ (240 s budget, 15 s interval), which returns early only once at least one key exists — a poll that can only outrun the budget when no object ever lands. No status, error code or error message diverges: InvokeEndpoint is answered 200 as AWS answers it; the divergence is the absent side effect. A capture writer is present in the crate and documents exactly the contract above (services/service-com-amazonaws-sagemaker-sagemaker/src/state/data_capture.rs module docs lines 3-31: records written as newline-delimited JSON under the configured S3 destination, best effort, performed as the deployment's execution role via super::s3_access::object_write_is_unauthorized), so the write path is wired but produces no object for a served invocation on the granted endpoint.

Why: a Model Monitor, audit or drift consumer configures DataCaptureConfig and then reads the capture objects to join the request and response legs of each invocation. Against this emulator that prefix stays empty forever, so the consumer cannot distinguish "capture disabled", "capture configured but silently dropped" and "capture blocked by a missing s3:PutObject grant" — a real IAM misconfiguration on the capture destination and a correct deployment look identical, and because nothing about the write reaches the caller there is no response field that reveals the difference.

Fix: the endpoint data-plane capture path — the DataCaptureConfig recorded by the CreateEndpointConfig/CreateEndpoint handlers and the endpoint state that holds it together with the ExecutionRoleArn, and the capture writer invoked from the sagemaker-runtime InvokeEndpoint handler (services/service-com-amazonaws-sagemaker-sagemaker/src/state/data_capture.rs, reached via src/state/model_serving.rs). For a sampled invocation on an endpoint whose role holds s3:PutObject on the destination it must actually write a capture object beneath DestinationS3Uri under a key carrying the endpoint and variant name, each record pairing endpointInput with endpointOutput per the configured CaptureOptions; and it must withhold exactly that write — leaving the inference answered 200 — when the role lacks the grant.

Traces: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative

## Evidence
Behavioral suite this run: 455/510 passed (89.2%); 30 mismatched, 25 errored, 0 skipped, 0 unloadable. Per-service: s3__sagemaker 114/119 (5 failed). Four of those five are marked OWNED by open issues and skipped; this is the one net-new failure attributable to the emulator in that heading.

[mismatch] s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative
  Expected (AWS): both endpoints reach EndpointStatus 'InService' (the capture grant does not affect hosting); three InvokeEndpoint calls (ContentType text/csv, body "0.5,0.5,0.5,0.5\n") against the nowrite endpoint each answer HTTP 200; ListObjectsV2 under <capture-prefix>/withwrite/ eventually lists >=1 capture object for the positive control; ListObjectsV2 under <capture-prefix>/nowrite/ stays empty for the window calibrated from the positive control's measured delivery latency (>= 60 s, or 3x that latency).
  Actual (emulator): 'Error: Check timed out after 60.0s'. No capture assertion is evaluated. The only unbounded wait past endpoint readiness is `_poll_for_objects(s3, capture_bucket, f"{capture_prefix}/withwrite/", timeout_s=240)` (15 s interval), which returns only once a key exists; no key ever appears, so it spins until the harness kills the check.
  No HTTP status, error code or error message diverges anywhere in the flow — InvokeEndpoint is answered 200 — the divergence is the missing capture object and, consequently, the missing authorization gate on it.

Prior filings for the same replay key: 20261116T013127Z-s3-sagemaker-endpoint-data-capture-never-lands-so.md is marked FIXED and carried Issue-Key s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative|_poll_for_objects#25|Timeout; the check still fails identically and the failure is not a refusal.

Smithy grounding (com.amazonaws.sagemaker):
  DataCaptureConfig.EnableCapture (boolean) — "Whether data capture should be enabled or disabled (defaults to enabled)".
  DataCaptureConfig.InitialSamplingPercentage -> SamplingPercentage, required, @range 0..100.
  DataCaptureConfig.DestinationS3Uri -> required, @length 0..512, @pattern ^(https|s3)://([^/])/?(.*)$.
  DataCaptureConfig.CaptureOptions -> CaptureOptionList, required, @length 1..32; CaptureOption.CaptureMode required enum Input | Output | InputAndOutput.
  DescribeEndpoint output DataCaptureConfigSummary: EnableCapture, CaptureStatus, CurrentSamplingPercentage, DestinationS3Uri, KmsKeyId (all required).

Emulator source consulted for the Fix pointer (file/line citations only):
  services/service-com-amazonaws-sagemaker-sagemaker/src/state/data_capture.rs lines 3-31 — capture is a by-product of serving, written as newline-delimited JSON under the configured destination, best effort, and performed as the deployment's execution role through super::s3_access::object_write_is_unauthorized.

## Steps to Reproduce
Prerequisite: git_clone(), then run_behavioral_suite(); the check below is replayed against the booted emulator.

1. s3:CreateBucket an artifact bucket and a capture bucket (with CreateBucketConfiguration.LocationConstraint when the region is not us-east-1); PutObject an XGBoost model.tar.gz at model/xgboost-model.tar.gz in the artifact bucket.
2. iam:CreateRole two execution roles trusting sagemaker.amazonaws.com, each with an inline policy:
   - "nowrite": s3:GetObject on the artifact object plus logs:CreateLogGroup/CreateLogStream/PutLogEvents on * — NO grant on the capture bucket.
   - "withwrite": the same, plus s3:PutObject on arn:aws:s3:::<capture-bucket>/<capture-prefix>/*.
3. For each role: sagemaker:CreateModel with PrimaryContainer {Image: the region's built-in XGBoost image, ModelDataUrl: s3://<artifact-bucket>/model/xgboost-model.tar.gz} and that ExecutionRoleArn; sagemaker:CreateEndpointConfig with one ProductionVariant (VariantName AllTraffic, ml.m5.large, InitialInstanceCount 1) and DataCaptureConfig {EnableCapture: true, InitialSamplingPercentage: 100, DestinationS3Uri: s3://<capture-bucket>/<capture-prefix>/<label>, CaptureOptions: [{CaptureMode: Input}, {CaptureMode: Output}]}; sagemaker:CreateEndpoint.
4. Poll DescribeEndpoint on both endpoints until EndpointStatus is InService or Failed — both must reach InService.
5. sagemaker-runtime:InvokeEndpoint three times against each endpoint with ContentType text/csv and body "0.5,0.5,0.5,0.5\n"; each answers HTTP 200.
6. ListObjectsV2 under <capture-prefix>/withwrite/ repeatedly: observe that NO capture object ever appears (the positive-control poll never converges and the replayed check is killed at its 60 s budget), instead of >=1 .jsonl object whose key carries the endpoint and variant name and whose record pairs captureData.endpointInput with captureData.endpointOutput.
7. Consequently the absence window for <capture-prefix>/nowrite/ is never reached, so the boundary "delivery suppressed only when the execution role lacks s3:PutObject on the destination, inference still 200" is never demonstrated.
