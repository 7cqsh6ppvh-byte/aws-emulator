Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative
Issue-Key: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative|_poll_for_objects#25|Timeout|time.sleep(interval_s)
Issue-Commit: f622684eedfa11ef2b84b7ae890b52bc32f39257

# s3__sagemaker: an endpoint with DataCaptureConfig never completes the capture round trip — the check stalls with no capture objects under DestinationS3Uri

> _Note: this issue was identified against the code base at commit `f622684eedfa11ef2b84b7ae890b52bc32f39257`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeEndpoint

## Description
1 net-new cause.

Cause 1 of 1: an endpoint created from an EndpointConfig that carries DataCaptureConfig never completes the data-capture round trip, so the check never gets a verdict — it runs out its wall clock instead (failing check: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative).

AWS: CreateEndpointConfig accepts DataCaptureConfig (Smithy: DataCaptureConfig.EnableCapture boolean; InitialSamplingPercentage required, @range min 0 max 100; DestinationS3Uri required, @length max 512, pattern ^(https|s3)://([^/])/?(.*)$; CaptureOptions required, @length 1..32 of CaptureOption.CaptureMode). The capture WRITE itself is not modeled — recorded/documented behavior only: with EnableCapture=true and InitialSamplingPercentage=100, each InvokeEndpoint call makes SageMaker write JSON-Lines capture objects under DestinationS3Uri using the endpoint's execution role, and the endpoint still reaches EndpointStatus InService regardless of whether that role can write there. Capture is best effort: InvokeEndpoint answers HTTP 200 with the model's body even when the capture write is denied, and in that denied case no object appears under the destination prefix. The requirement is therefore two-sided — capture objects appear for a role holding s3:PutObject on the destination prefix, and no capture objects appear for a role without it — while both endpoints host normally.

Emulator: the check creates two models/endpoint-configs/endpoints that differ only in whether the execution role grants s3:PutObject on the capture prefix, then waits for both endpoints to be terminal (DescribeEndpoint, 20 s interval) and polls the positive-control prefix for capture objects (ListObjectsV2, 15 s interval). It never reaches either assertion: the replay ends with `Check timed out after 60.0s`, i.e. no DescribeEndpoint/ListObjectsV2 sequence ever satisfied its predicate within the budget, even though every call in this flow is served locally and should settle immediately. Hypothesis: either the endpoints never leave Creating for a terminal EndpointStatus when DataCaptureConfig is present, or InvokeEndpoint performs no capture write at all, so the positive control's object poll spins until the budget ends. Both stages are emulator-side effects; nothing in the check waits on an external resource.

Why: a client that enables data capture to feed Model Monitor sees no captured inference data and, worse, cannot even observe its endpoint settling — a describe-until-InService loop never terminates. The permission boundary is also unobservable: an application cannot tell an execution role that may write capture data from one that may not, because neither case produces the documented effect (objects present vs. objects absent).

Fix: the sagemaker endpoint state/lifecycle (CreateEndpoint → DescribeEndpoint status progression to InService for configs carrying DataCaptureConfig) and the data-plane invoke path's capture writer (sagemaker-runtime InvokeEndpoint), which must emit capture objects under DataCaptureConfig.DestinationS3Uri through the endpoint's execution role and silently skip the write — still answering 200 — when that role lacks s3:PutObject on the destination.

Not covered by the open s3__sagemaker issues 20261126T213548Z-s3-sagemaker-2-net-new-causes-a-bin.md (processing-job entrypoints) or 20261130T062117Z-s3-sagemaker-createprocessingjob-never-enumerates-its-s3prefix-input.md (processing-job S3Prefix listing); both concern CreateProcessingJob, not endpoint hosting or inference data capture.

## Evidence
Failing check s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative, verdict mismatch, detail: `Check timed out after 60.0s`.

Expected (AWS): both endpoints reach EndpointStatus "InService" (capture permission does not affect hosting); three InvokeEndpoint calls against the no-write endpoint each return HTTPStatusCode 200; ListObjectsV2 on `<capture-bucket>/<prefix>/withwrite/` returns at least one capture object; ListObjectsV2 on `<capture-bucket>/<prefix>/nowrite/` returns none.

Actual (emulator): no assertion is ever reached — the replay consumed its whole budget inside the DescribeEndpoint terminal-status wait and/or the ListObjectsV2 poll for the positive control's capture objects, so neither the endpoint reaching InService nor any capture object was ever observed. Bucket/role/model/endpoint-config/endpoint creation all returned before the stall (the check's xgboost tarball build and create calls completed), so the stall is in the endpoint lifecycle or the capture write, not in setup.

## Steps to Reproduce
1. Create two S3 buckets (artifacts, capture) and upload a model tarball to the artifacts bucket.
2. Create two SageMaker execution roles trusted by sagemaker.amazonaws.com: role A with s3:GetObject on the artifact only; role B with s3:GetObject on the artifact plus s3:PutObject on `arn:aws:s3:::<capture-bucket>/<prefix>/*`.
3. For each role, CreateModel, then CreateEndpointConfig with ProductionVariants=[{VariantName=AllTraffic, ModelName, InstanceType=ml.m5.large, InitialInstanceCount=1}] and DataCaptureConfig={EnableCapture=true, InitialSamplingPercentage=100, DestinationS3Uri=s3://<capture-bucket>/<prefix>/<label>, CaptureOptions=[{CaptureMode=Input},{CaptureMode=Output}]}, then CreateEndpoint.
4. Poll DescribeEndpoint on both endpoints: expect both to reach EndpointStatus "InService". Observe they do not settle.
5. InvokeEndpoint three times on each endpoint with ContentType=text/csv: expect HTTP 200 from both.
6. ListObjectsV2 on `<capture-bucket>/<prefix>/withwrite/`: expect one or more capture objects. Observe none appear.
7. ListObjectsV2 on `<capture-bucket>/<prefix>/nowrite/`: expect zero objects (write denied by the role).
