Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
Issue-Step: setup#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
Issue-Shape-Id: com.amazonaws.sagemakerruntime#AmazonSageMakerRuntime
Issue-Key: sagemaker|CreateModel|2xx->4xx|status
Issue-Commit: 50fa5deea1667963678e6700647c7a61f993e5d3

# sagemaker CreateModel refuses a recorded model registration with 400 where AWS answers 200 and a ModelArn

> _Note: this issue was identified against the code base at commit `50fa5deea1667963678e6700647c7a61f993e5d3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateModel

## Description
ONE net-new root cause in SageMaker's CreateModel admission path. It is the step that stands the model up for the whole sagemaker-runtime live-inference roundtrip, so everything after it in that fixture is blocked.

=== Cause 1 of 1: CreateModel answers HTTP 400 for a registration AWS accepts with HTTP 200 and a ModelArn ===

AWS: Smithy (sagemaker, com.amazonaws.sagemaker#SageMaker) — smithy_query(query="operation", operation="CreateModel") on services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json reports input {ModelName required @length 0-63 @pattern ^[a-zA-Z0-9]([\-a-zA-Z0-9]*[a-zA-Z0-9])?$, PrimaryContainer, Containers @length 0-15, InferenceExecutionConfig, ExecutionRoleArn @length 20-2048 @pattern ^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$, Tags @length 0-50, VpcConfig, EnableNetworkIsolation} and output {ModelArn required @length 20-2048 @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:model/}. The ONLY modeled error is ResourceLimitExceeded (HTTP 400, client). Registering a model whose ModelName is free, whose container image is a well-formed registry reference and whose ExecutionRoleArn names a role the account holds is a 200 whose body is the minted ModelArn; the ARN's account and region come from the request's credentials and endpoint, and the name segment from ModelName, so no literal ARN from one recording is a requirement. SageMaker is a registration call: it does not require the execution role to already carry any particular identity-based grant, and it does not refuse a registration because a downstream S3 read would be denied — that surfaces later, when an endpoint or transform job deploys the model. The recorded step is AWS answering 200 for exactly this call.

Emulator: the step answers HTTP 400. Replay detail, verbatim: `status: expected 200, got 400`. The fixture asserted the status for this step, so the emulator's error code and message text were not captured; CreateModel models only ResourceLimitExceeded at 400, and this request registers a single model into an empty store, so the 400 is NOT the modeled limit failure — it is one of the handler's unmodelled ValidationException refusals. Hypothesis: the refusal comes from the execution-role admission block of services/service-com-amazonaws-sagemaker-sagemaker/src/ops/create_model.rs lines 203-250, which, for a request that names an ExecutionRoleArn, (a) refuses a HELD role whose stored trust document does not admit SageMaker via `crate::state::admission::held_execution_role_is_unassumable` with `execution_role_arn_is_invalid`, and (b) resolves every container's ModelDataUrl AS that role via `crate::state::first_unreadable_location_as_role` and refuses with `could_not_find_model_data` / `could_not_access_model_data`. The role this fixture passes is the one whose AWS-managed-policy attach answered 404 at setup#4 of the same fixture (a separate, already-filed iam cause), so the role is held but carries no identity-based grant and the read-as-role probe denies it. That makes this refusal a registration-time gate AWS does not apply; it must be re-replayed after the iam attach is fixed rather than assumed closed, which is why it is filed with its own replay key. The malformed-image branch at lines 192-202 (`first_malformed_container_image` / INVALID_IMAGE_PATH) is the other 400 the handler can reach for this input.

Why: a client relying on AWS's behavior cannot register a model at all on this path, and the refusal it gets is a 400 the operation does not model — so an SDK error handler that branches on CreateModel's modeled errors sees an unrecognised ValidationException, and a caller reading the message is told its role or its artifact is wrong when AWS accepted both. Because CreateModel is the first hop of deploy-and-invoke (CreateModel -> CreateEndpointConfig -> CreateEndpoint -> InvokeEndpoint), nothing downstream of it can be exercised: the replay blocks the remaining 8 steps of this fixture, including the sagemaker-runtime inference it exists to prove.

Fix: the CreateModel handler's admission/validation stage in services/service-com-amazonaws-sagemaker-sagemaker/src/ops/create_model.rs — the registration must not be gated on the execution role's identity-based grants or on a successful read-as-role of each container's model data (those belong to the deployment that later stands an endpoint up), and whatever refusal does survive must be one of the operation's modeled errors rather than a bare 400 ValidationException. Confirm by re-replay which of the three branches (`execution_role_arn_is_invalid`, `could_not_find_model_data`, `could_not_access_model_data`, or INVALID_IMAGE_PATH) fires for this request.

Traces: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#setup#5 (representative; affected_count 1, no other cluster members). Immediately preceding divergence in the same fixture: iam AttachRolePolicy at setup#4 (filed separately; already owned by 20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md).

=== Relation to already-open issues ===
20261130T194213Z-sagemaker-4-net-new-causes-cloudformation-deployed-sagemaker.md covers the IAM AmazonSageMakerFullAccess catalog gap as seen through CloudFormation rollbacks and the spent-callback-token refusals; it carries no CreateModel refusal and none of this fixture's replay keys. 20261127T165701Z-sagemaker-constraint-refusals-render-a-count-instead-of.md and 20261127T165701Z-sagemaker-not-found-and-callback-token-refusals-are.md concern other operations' refusal wording. This replay reports this cluster with an empty `owned_by` and an empty `stub_path`, so no open issue gates this step.

## Evidence
One replay of trace_set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ("/__admin/health answered 200 and the :43583 data listener accepts"), bootstrap_signal false, 13 fixtures replayed, 52 steps total, 40 passed, 4 mismatched, 0 errored, 8 blocked, score 76.9%, 4 divergence clusters. sagemaker answers other steps in this corpus, so this is a fidelity divergence, not a bootstrap gap (get_bootstrap_status reports nothing pending).

Cluster divergence_key `service=sagemaker|CreateModel|status=200->400|keys=status`:
  fixture_id: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
  step_key:   setup#5
  verdict:    mismatch
  detail:     status: expected 200, got 400
  Expected (AWS, recorded): HTTP 200 whose body carries the required ModelArn (pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:model/ — account, region and name come from the request, so the literal ARN of one run is not a requirement).
  Actual (emulator):        HTTP 400. The only modeled 400 is ResourceLimitExceeded, which cannot apply to the first model registered into the store, so the status comes from one of the handler's unmodelled `Scaffolded::validation` refusals; the step asserted the status only, so the code/message text was not captured.
  affected (1): sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#setup#5
  owned_by: [] ; stub_path: ""

Model grounding — smithy_query(query="operation", operation="CreateModel"): errors = [ResourceLimitExceeded, client, httpError 400 (defaulted)]; output ModelArn required.

Handler grounding — services/service-com-amazonaws-sagemaker-sagemaker/src/ops/create_model.rs: SUCCESS_STATUS 200 (line 176); the 400-producing branches are `first_malformed_container_image` -> INVALID_IMAGE_PATH (lines 192-202), `admission::held_execution_role_is_unassumable` -> `execution_role_arn_is_invalid` (lines 209-216), `first_unreadable_location_as_role` -> `could_not_find_model_data` / `could_not_access_model_data` (lines 224-249), the models-quota ResourceLimitExceeded (lines 283-293) and the duplicate-name refusal (lines 296-300). The file's own doc comment states the role rule it applies at registration time.

Same-fixture context: setup#4 (iam AttachRolePolicy, expected 200 got 404) diverges immediately before this step, so the execution role this CreateModel names was never granted its AWS-managed policy; that iam cause is already owned by an open issue and is not re-filed here.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout.
2. Replay simparity-wire-aws-v1 (replay_wire_corpus) and observe the cluster `service=sagemaker|CreateModel|status=200->400|keys=status` at sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#setup#5.
3. Minimal reproduction with boto3 pointed at the emulator: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'sagemaker.amazonaws.com'},Action:'sts:AssumeRole'}]}); s3.CreateBucket + s3.PutObject of a model.tar.gz; then sagemaker.create_model(ModelName='m-<unique>', PrimaryContainer={'Image': <a well-formed registry reference>, 'ModelDataUrl': 's3://<bucket>/<key>'}, ExecutionRoleArn=<that role's ARN>).
   Expected: HTTP 200 with ModelArn arn:aws:sagemaker:<region>:<account>:model/m-<unique>; DescribeModel then reports it.
   Observed: HTTP 400.
4. Capture the emulator's error code and message for that 400 and match it against create_model.rs's refusal sentences to identify the branch: INVALID_IMAGE_PATH, `execution_role_arn_is_invalid`, `could_not_find_model_data` or `could_not_access_model_data`.
5. Repeat step 3 with the SAME role after attaching an AWS-managed policy that grants s3:GetObject (or with a bucket policy allowing the role) to confirm whether the refusal is the read-as-role probe downstream of the failing iam AttachRolePolicy at setup#4.
6. Re-replay simparity-wire-aws-v1 and confirm sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#setup#5 answers 200 with a ModelArn. The 8 steps blocked behind it (CreateEndpointConfig/CreateEndpoint/InvokeEndpoint and the teardown) will then run, and may expose further divergences; those are separate findings, not this issue.
