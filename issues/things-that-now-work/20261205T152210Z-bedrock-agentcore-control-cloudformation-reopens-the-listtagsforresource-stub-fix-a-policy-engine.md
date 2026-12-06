Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete
Issue-Key: bedrock-agentcore-control__cloudformation|ListTagsForResource|ValidationException
Issue-Commit: 6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e

# REOPENS the ListTagsForResource stub fix: a policy-engine ARN is refused with ValidationException "tagging is not supported for this resource type" instead of answering the engine's tag set

> _Note: this issue was identified against the code base at commit `6c25c05a28fd5ead79d1b728bec8c2fc8ae3249e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTagsForResource

## Description
REOPENS 20261029T212239Z-bedrock-agentcore-control-listtagsforresource-stub.md: its fix left the call refused.

Cause 1 of 1: bedrock-agentcore-control's tag plane does not classify the `policy-engine` ARN resource type as taggable, so every ListTagsForResource (and, on the same shared classification, TagResource/UntagResource) call addressing a policy engine this account holds is refused with a modelled 400 ValidationException instead of reporting the tag set the engine carries. Failing check: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete.

AWS: ListTagsForResource takes `resourceArn` (TaggableResourcesArn, @required, @httpLabel, len 20..1011, pattern ^arn:(?:[^:]+)?:bedrock-agentcore:[a-z0-9-]+:[0-9]{12}:([a-z-]+/[^/]+)(?:/[a-z-]+/[^/]+)*$) and answers HTTP 200 with `tags` (TagsMap, len 0..50); its modelled errors are AccessDeniedException 403, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400, InternalServerException 500 (Smithy: ListTagsForResource). A policy-engine ARN matches that pattern: PolicyEngineArn is ^arn:aws[-a-z]{0,7}:bedrock-agentcore:[a-z0-9-]{9,15}:[0-9]{12}:policy-engine/[a-zA-Z][a-zA-Z0-9-_]{0,47}-[a-zA-Z0-9_]{10}$ (Smithy: CreatePolicyEngine output policyEngineArn), and CreatePolicyEngine itself takes `tags` (TagsMap, len 0..50), i.e. a policy engine is a tag-carrying resource of this service. The operation's doc prose ("available only for AgentCore Runtime, Browser, Browser Profile, Code Interpreter tool, and Gateway") is the narrower, stale statement — the emulator's own tags.rs already records that for memories and configuration bundles on recorded behaviour. Recorded behavior: the check creates the engine through CloudFormation with stack-level Tags [{Key: sim2real, Value: <stack name>}] and a resource Tags property [{Key: sim2real-pe, Value: <engine name>}], then ListTagsForResource(resourceArn=<policyEngineArn>) answers 200 with the union of the propagated stack tag and the resource's own tag — generally {<stack tag key>: <stack name>, <resource tag key>: <resource tag value>}; the key/value spellings and the generated engine name are per-run values filling that template.

Emulator: ListTagsForResource on the policyEngineArn that GetPolicyEngine/ListPolicyEngines just reported for a CREATE_COMPLETE stack answers HTTP 400 ValidationException with message "resourceArn: tagging is not supported for this resource type" (fixed text; `resourceArn` is the refused member name, nothing of the request is interpolated). Root cause: services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/src/state/tags.rs lists TAGGABLE_ARN_RESOURCES without the policy-engine type (ARN_TYPE_POLICY_ENGINE in src/state/policies.rs), so `tag_target()` falls through to AGENTCORE_RESOURCE_TYPES and returns TagTarget::OutOfScope, which list_tags_for_resource.rs turns into `tagging_unsupported_type()`. The tag set itself exists: PolicyEngineRecord carries a `tags` map populated from CreatePolicyEngine.tags.

Why: a client cannot read, write or remove tags on any policy engine. Tag-driven inventory, cost allocation, ABAC conditions on aws:ResourceTag and any CloudFormation template that declares Tags on AWS::BedrockAgentCore::PolicyEngine all come back refused with a validation error telling the caller the request must change, when against AWS the call succeeds — so the client concludes the resource type is untaggable and drops the tags, or treats the 400 as a bug in its own request.

Fix: the tag plane's one classification in src/state/tags.rs — add the policy-engine ARN type to TAGGABLE_ARN_RESOURCES and resolve it in `tag_target` against the policy-engine store (rejecting an engine whose deletion is already accepted, as the other families do), reach PolicyEngineRecord.tags from `resource_tags`/`resource_tags_mut`, and sweep clock-owed policy-engine removals in `expire_deleted_taggable_resources`. Because the refusal happens first, the rest of the assertion is unverified and must also hold once the call answers: the tags reported are the resource's own Tags property merged with the stack-level tags CloudFormation propagates to AWS::BedrockAgentCore::PolicyEngine, so if that propagation is missing it belongs in the same resource provider in the CloudFormation service's resource registry.

Related but not covering: open issue 20261203T135902Z-bedrock-agentcore-control-cloudformation-ref-of-aws-bedrockagentcore.md carries this check's earlier Ref assertion (that assertion now passes, and the check fails later, here); open issue 20261202T054241Z-bedrock-agentcore-control-cloudformation-7-net-new-causes.md bundles other AgentCore CFN resource types and says nothing about the tag plane. Everything in this check after the ListTagsForResource call — the Policy child's Ref/PolicyId, the policy-removing stack update, the 'Policy with ID <policyId> not found' / 'Policy engine with ID <policyEngineId> not found' refusals after the delete — was never reached and is not claimed here; closing this cause requires the check to pass end to end.

Traces: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete.

## Evidence
Failing check bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete, verdict error:

  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the ListTagsForResource operation: resourceArn: tagging is not supported for this resource type

The call that was refused is, in the check's own terms:
  pe_tags = control.list_tags_for_resource(resourceArn=pe["policyEngineArn"]).get("tags", {})
  assert pe_tags == {"sim2real": stack, "sim2real-pe": pe_name}
It runs AFTER the stack reached CREATE_COMPLETE, after ListPolicyEngines found exactly one engine for the declared Name, and after GetPolicyEngine(policyEngineId=...) reported that engine's policyEngineArn — so the ARN handed to ListTagsForResource is the one this emulator itself just published for a resource it holds.

Expected: HTTP 200 and tags = {<stack-level tag key>: <stack name>, <resource Tags key>: <resource Tags value>} — here the stack tag 'sim2real' that CreateStack(Tags=[{Key: sim2real, Value: <stack name>}]) propagates plus 'sim2real-pe' from the PolicyEngine resource's Tags property. The stack name and engine name are per-run values; the requirement is that both the propagated stack tag and the resource's own tag are reported.
Actual:   HTTP 400, error code ValidationException, message "resourceArn: tagging is not supported for this resource type" (fixed text + the member name 'resourceArn'), no tags reported.

Code path: src/ops/list_tags_for_resource.rs maps TagTarget::OutOfScope to crate::state::tagging_unsupported_type(); src/state/tags.rs:83-93 TAGGABLE_ARN_RESOURCES omits the policy-engine ARN type and src/state/tags.rs:208-221 tag_target() therefore returns OutOfScope for it, while src/state/policies.rs:336-389 PolicyEngineRecord already stores the tag map CreatePolicyEngine.tags persisted.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failure is listed under '### bedrock-agentcore-control__cloudformation' as deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete.
2. cloudformation.CreateStack(StackName=<name>, Tags=[{"Key":"sim2real","Value":<name>}], Capabilities=["CAPABILITY_NAMED_IAM"]) with a template containing an AWS::BedrockAgentCore::PolicyEngine whose Properties are {Name: <alnum name>, Tags: [{Key: sim2real-pe, Value: <alnum name>}]} and Outputs PolicyEngineId = Fn::GetAtt [PolicyEngine, PolicyEngineId], PolicyEngineArn = Fn::GetAtt [PolicyEngine, PolicyEngineArn].
3. Poll DescribeStacks by StackId until CREATE_COMPLETE and read the Outputs.
4. Call bedrock-agentcore-control GetPolicyEngine(policyEngineId=<PolicyEngineId output>) and take its policyEngineArn.
5. Call bedrock-agentcore-control ListTagsForResource(resourceArn=<that policyEngineArn>): the emulator answers HTTP 400 ValidationException 'resourceArn: tagging is not supported for this resource type'; AWS answers HTTP 200 with the engine's tag set (the propagated stack tag plus the resource's own Tags).
6. Equivalently, CreatePolicyEngine(name=..., tags={...}) directly and call ListTagsForResource / TagResource / UntagResource on the returned policyEngineArn — all three share the same classification and all three are refused.
