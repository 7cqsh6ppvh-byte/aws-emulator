Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative
Issue-Key: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative|_poll_for_objects#25|Timeout|time.sleep(interval_s)
Issue-Commit: 02684c8ea2dc063947b518bde616b31ef7fb83ff

# s3__sagemaker: an endpoint with DataCaptureConfig never settles — neither endpoint reaches a terminal status and no capture objects are delivered, so the capture-permission check gets no verdict

> _Note: this issue was identified against the code base at commit `02684c8ea2dc063947b518bde616b31ef7fb83ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEndpoint

## Description
Cause 1 of 1: a SageMaker endpoint created from an endpoint config that enables DataCaptureConfig never settles, so the whole capture-permission comparison is unreachable. Failing check: s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative (verdict: mismatch, "Check timed out after 60.0s").

AWS: recorded behavior only (the SageMaker model does not state the hosting lifecycle). A CreateEndpoint over an EndpointConfig whose single ProductionVariant hosts a model and whose DataCaptureConfig sets EnableCapture=true, InitialSamplingPercentage=100, CaptureOptions Input+Output and DestinationS3Uri s3://<bucket>/<prefix>/<label> reaches DescribeEndpoint EndpointStatus `InService` whether or not the execution role can write that destination — capture permissions do not gate hosting. InvokeEndpoint against it then answers HTTP 200, and capture objects appear under DestinationS3Uri only for the endpoint whose execution role holds s3:PutObject on that prefix; the endpoint whose role has no grant on the capture bucket writes nothing there while still answering inference 200.

Emulator: the check never settles and is cut at the runner's 60 s budget, so no assertion in it is ever reached. The two endpoints (one role with s3:PutObject on the capture prefix, one without) are created and then polled with DescribeEndpoint; the run is terminated before either reports a terminal EndpointStatus and before any ListObjectsV2 on the capture prefix returns a key. The emulator therefore produces neither the InService hosting state nor any DataCaptureConfig delivery, and the permission distinction the check exists to observe cannot be exercised at all.

Why: a client that waits for DescribeEndpoint to report InService before invoking never proceeds, and a client that relies on data capture to land request/response records in S3 sees an empty prefix with no error anywhere — the absence is indistinguishable from a correctly-denied write, which is exactly the signal this surface is used for.

Fix: the SageMaker endpoint hosting lifecycle (CreateEndpoint / DescribeEndpoint state progression to InService) and the DataCaptureConfig delivery path that writes capture objects to DestinationS3Uri under the endpoint's execution role, including the role's s3:PutObject check on that prefix.

Related but not covering this: open issue 20261024T160943Z-sagemaker-runs-no-job-work-processing-pipeline-step.md is about processing/pipeline/tuning/AutoML job execution, and 20261130T062117Z-s3-sagemaker-createprocessingjob-never-enumerates-its-s3prefix-input.md is about CreateProcessingJob S3Prefix enumeration; neither names endpoint hosting or DataCaptureConfig delivery, so this cause is net-new.

## Evidence
Expected (recorded AWS): both endpoints reach DescribeEndpoint EndpointStatus 'InService'; InvokeEndpoint on each answers HTTPStatusCode 200; ListObjectsV2 under <capture-prefix>/withwrite/ returns at least one capture key; ListObjectsV2 under <capture-prefix>/nowrite/ stays empty for the calibrated absence window.

Actual (emulator): the check is terminated with "Check timed out after 60.0s" during the DescribeEndpoint poll — no endpoint reports a terminal EndpointStatus, so the InService assertion, the InvokeEndpoint 200 assertion and both capture-prefix listings are never reached. The 60 s figure is the runner's budget, not a requirement; the requirement is that the endpoint settles and that capture delivery is observable.

## Steps to Reproduce
1. Build and boot the emulator, then replay the behavioral suite.
2. Create an artifact bucket and a capture bucket; upload a model tarball to the artifact bucket.
3. Create two IAM execution roles trusting sagemaker.amazonaws.com: one granted only s3:GetObject on the model artifact, one additionally granted s3:PutObject on arn:aws:s3:::<capture-bucket>/<prefix>/*.
4. For each role: CreateModel, then CreateEndpointConfig with one ProductionVariant and DataCaptureConfig {EnableCapture: true, InitialSamplingPercentage: 100, CaptureOptions: [Input, Output], DestinationS3Uri: s3://<capture-bucket>/<prefix>/<label>}, then CreateEndpoint.
5. Poll DescribeEndpoint on both endpoints and observe that neither reaches InService (or Failed); the check is cut at its 60 s budget before any invocation or capture listing happens.
6. Replay check s3__sagemaker.sagemaker-endpoint-data-capture-missing-s3-write-permission-negative to reproduce.
