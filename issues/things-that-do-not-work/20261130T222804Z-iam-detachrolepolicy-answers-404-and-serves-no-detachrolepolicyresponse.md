Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
Issue-Step: teardown#14
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
Issue-Shape-Id: com.amazonaws.sagemakerruntime#AmazonSageMakerRuntime
Issue-Key: iam|DetachRolePolicy|2xx->4xx|$.DetachRolePolicyResponse
Issue-Related: 20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md
Issue-Commit: 50fa5deea1667963678e6700647c7a61f993e5d3

# iam DetachRolePolicy answers 404 and serves no DetachRolePolicyResponse body where AWS answers 200

> _Note: this issue was identified against the code base at commit `50fa5deea1667963678e6700647c7a61f993e5d3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetachRolePolicy

## Description
ONE net-new root cause in IAM's managed-policy detach path, reported by the wire corpus on a fixture no open issue carries the replay key for.

=== Cause 1 of 1: DetachRolePolicy answers HTTP 404 with no response body, where AWS answers HTTP 200 carrying the awsQuery DetachRolePolicyResponse wrapper ===

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) — smithy_query(query="operation", operation="DetachRolePolicy") on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json reports input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}, output_shape Unit, errors InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). Detaching a policy that IS attached to a role the account holds is a success: HTTP 200 whose awsQuery body is the operation's response wrapper — a DetachRolePolicyResponse element carrying only ResponseMetadata.RequestId (the RequestId VALUE is minted per call and is not a requirement; the wrapper element and the ResponseMetadata/RequestId structure are). After it, ListAttachedRolePolicies no longer reports the (PolicyArn, PolicyName) pair. 404/NoSuchEntity is the ONLY 404 this operation models, and AWS reserves it for a RoleName the account holds no role under or a PolicyArn that resolves to no policy / is not attached to that role; no message text is modelled for it, so this step asserts the status and the response shape, not wording. The recorded step is AWS answering 200 with that wrapper, detaching the policy an earlier setup step of the same fixture attached to the SageMaker execution role.

Emulator: the step answers HTTP 404 and NO body at all for the response wrapper. Replay detail, verbatim: `status: expected 200, got 404` plus `$.DetachRolePolicyResponse: missing (expected {'ResponseMetadata': {'RequestId': '<shaped-not-asserted>'}}, got None)`. Because 404 is bound to exactly one modeled error here, the emulator is reporting the detach target as a missing entity. Hypothesis: the PolicyArn is resolved through the emulator's partial AWS-managed-policy catalog (services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/state/managed_policy_catalog.rs, `is_published_aws_managed_policy_arn` over AWS_MANAGED_POLICIES in .../managed_policy_catalog/published_policies.rs), so an arn:aws:iam::aws:policy/ ARN AWS publishes but that catalog does not carry resolves to no policy and catalog-absence is reported as entity-absence; a second, independent reason the same 404 is reachable is that the matching attach in this fixture's setup also answered 404, so nothing was attached to detach. Both readings make the same handler wrong in the same place.

Why: a client relying on AWS's behavior cannot unwind its own provisioning. A correct, published policy ARN on a role that exists is reported as nonexistent, which reads to the caller as its own typo; teardown scripts, CloudFormation stack deletes and CDK destroys abort (or must be written to swallow a refusal AWS never gives) and the role is left behind still carrying its attachments. A caller that does tolerate the status still gets no DetachRolePolicyResponse element, so an SDK/XML client parsing the awsQuery success envelope finds no response metadata where every AWS success has one.

Fix: the AWS-managed-policy catalog that DetachRolePolicy's PolicyArn resolution consults, plus the DetachRolePolicy handler's refusal choice and its success serializer — a published arn:aws:iam::aws:policy/ ARN must resolve exactly as the attach path resolves it, the 404/NoSuchEntity branch must not be reached for an existing role holding that attachment, and the success path must serialize the DetachRolePolicyResponse wrapper with ResponseMetadata.RequestId.

Traces: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#teardown#14 (representative; affected_count 1, no other cluster members).

=== Relation to already-open issues ===
Open issue 20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md describes the same catalog/refusal gap for attach and detach, but ONLY on the lambda-core network-connector fixtures: its cluster key is `iam|DetachRolePolicy|2xx->4xx|status` and its replay keys are lambda-core-list-network-connectors-ambient#teardown#15 and siblings. This replay reports THIS cluster with an empty `owned_by` and a different divergence_key (`service=iam|DetachRolePolicy|status=200->404|keys=$.DetachRolePolicyResponse,status` — it additionally asserts the missing response wrapper), so no open issue gates this fixture step and a fixer closing that issue would never re-replay it. Open issues 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md, 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md and 20261130T194213Z-sagemaker-4-net-new-causes-cloudformation-deployed-sagemaker.md (AmazonSageMakerFullAccess) report the same catalog gap for the ATTACH side and other callers; none carries this key either.

## Evidence
One replay of trace_set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true ("/__admin/health answered 200 and the :43583 data listener accepts"), bootstrap_signal false, 13 fixtures replayed, 52 steps total, 40 passed, 4 mismatched, 0 errored, 8 blocked, score 76.9%, 4 divergence clusters. Other iam steps in the same fixture pass, so iam answers and this is a fidelity divergence, not a bootstrap gap (get_bootstrap_status reports nothing pending).

Cluster divergence_key `service=iam|DetachRolePolicy|status=200->404|keys=$.DetachRolePolicyResponse,status`:
  fixture_id: sagemaker-runtime-invoke-endpoint-live-inference-roundtrip
  step_key:   teardown#14
  verdict:    mismatch
  detail:     status: expected 200, got 404
              $.DetachRolePolicyResponse: missing (expected {'ResponseMetadata': {'RequestId': '<shaped-not-asserted>'}}, got None)
  Expected (AWS, recorded): HTTP 200 with the awsQuery DetachRolePolicyResponse wrapper carrying ResponseMetadata.RequestId (the id value itself shaped-not-asserted).
  Actual (emulator):        HTTP 404 and no DetachRolePolicyResponse element. 404 is bound to exactly one modeled error for this operation, NoSuchEntityException (awsQueryError code `NoSuchEntity`, httpResponseCode 404); the fixture captured the status and the body shape, not the emulator's Error/Code/Message text, so no message wording is asserted here.
  affected (1): sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#teardown#14
  owned_by: [] ; stub_path: ""

Model grounding — smithy_query(query="operation", operation="DetachRolePolicy") on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json: input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output_shape Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/UnmodifiableEntity(400)/ServiceFailure(500). No message text modelled for any of them.

Same-fixture context: the matching iam AttachRolePolicy at setup#4 of this fixture also diverges (expected 200, got 404) but is already owned by 20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md and is therefore NOT re-filed here.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout.
2. Replay simparity-wire-aws-v1 (replay_wire_corpus) and observe the cluster `service=iam|DetachRolePolicy|status=200->404|keys=$.DetachRolePolicyResponse,status` at sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#teardown#14.
3. Minimal reproduction: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'sagemaker.amazonaws.com'},Action:'sts:AssumeRole'}]}) -> 200. Then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn=<the arn:aws:iam::aws:policy/ ARN this fixture's setup#4 attaches>) and then iam.DetachRolePolicy with the same RoleName/PolicyArn.
   Expected: HTTP 200 whose awsQuery body is a DetachRolePolicyResponse element containing ResponseMetadata.RequestId; ListAttachedRolePolicies no longer reports the pair.
   Observed: HTTP 404 (NoSuchEntity is the only 404 the operation models) and no DetachRolePolicyResponse element in the body.
4. To see which ARN the catalog is missing, call iam.GetPolicy(PolicyArn=<that ARN>) — the same `is_published_aws_managed_policy_arn` resolution the detach uses reports it absent. Add the published entry (path, friendly name, PolicyId, DefaultVersionId, instants, IsAttachable, document) to AWS_MANAGED_POLICIES and make the detach handler resolve it and serialize the success wrapper.
5. Re-replay simparity-wire-aws-v1 and confirm sagemaker-runtime-invoke-endpoint-live-inference-roundtrip#teardown#14 passes with HTTP 200 and the DetachRolePolicyResponse/ResponseMetadata body. This fixture has 8 blocked steps behind its failing setup, so passing it may expose further divergences; those are separate findings.
