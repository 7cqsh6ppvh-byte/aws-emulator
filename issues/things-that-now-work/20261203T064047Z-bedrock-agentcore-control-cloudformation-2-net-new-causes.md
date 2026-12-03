Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-policy-wildcard-resource-statement-rejected bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-policy-wildcard-resource-statement-rejected|run#22|AssertionError|assert status == "ROLLBACK_COMPLETE", f"rejected stack ended {status!r}"
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete|run#20|AssertionError|assert bundle_tags == {"sim2real": stack, "sim2real-bundle": bundle_name}, (
Issue-Commit: 55d07398abe58481f2ca297a72acc65ba284e769

# bedrock-agentcore-control__cloudformation: 2 net-new causes — CreatePolicy accepts a wildcard-resource Cedar statement, and a CloudFormation-created ConfigurationBundle carries aws:cloudformation:* system tags AWS does not put on it

> _Note: this issue was identified against the code base at commit `55d07398abe58481f2ca297a72acc65ba284e769`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePolicy

## Description
2 net-new causes in the bedrock-agentcore-control surface CloudFormation drives. Neither is covered by the open issue 20261202T054241Z-bedrock-agentcore-control-cloudformation-7-net-new-causes.md, which owns other checks of this service.

Cause 1 of 2: CreatePolicy accepts a Cedar statement whose resource is unconstrained, so a stack that AWS refuses reaches CREATE_COMPLETE.
AWS: CreatePolicy (Smithy: bedrock-agentcore-control CreatePolicy, POST /policy-engines/{policyEngineId}/policies, modeled error ValidationException @httpError 400) refuses a policy definition whose Cedar statement leaves the resource unconstrained — the recording shows the statement `permit(principal, action, resource);` refused with code ValidationException, HTTP 400 and message "When parsing the policy statement, a wildcard resource was detected. To avoid unexpected behavior changes, please constrain the resource either to a specific AgentCore::Gateway resource or to the AgentCore::Gateway resource type." Driven from CloudFormation, the AWS::BedrockAgentCore::Policy handler surfaces exactly that as the resource's CREATE_FAILED reason, in the handler envelope `Resource handler returned message: "<the message above> (Service: Bedrock AgentCore Control; Operation: CreatePolicy; Status Code: 400; Error Code: ValidationException; Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)`, the stack ends ROLLBACK_COMPLETE with no early-validation (VALIDATION_ERROR) row, and the rolled-back policy engine is absent from ListPolicyEngines. Fixed text: the whole sentence pair and the envelope's labels; variable parts: the resource type named in the sentence, the request id and the request token.
Emulator: the same template deploys — the stack ends CREATE_COMPLETE, so CreatePolicy accepted the wildcard-resource statement and no CREATE_FAILED reason exists at all. The positive control (the same statement constrained to `resource is AgentCore::Gateway`) deploys in both, so the divergence is purely the missing refusal.
Why: a client relying on AWS's guard ships a policy that permits every AgentCore resource; the emulator reports success where AWS reports a 400, so policy-authoring tests that assert the refusal pass vacuously and an over-broad authorization policy is treated as valid.
Fix: CreatePolicy's input validation in the bedrock-agentcore-control handler (the Cedar statement parse that must detect an unconstrained resource and raise ValidationException with AWS's wording), so the CloudFormation Policy handler's create fails and the stack rolls back.
Traces: bedrock-agentcore-control__cloudformation.deploy-policy-wildcard-resource-statement-rejected.

Cause 2 of 2: a ConfigurationBundle created by CloudFormation is tagged with CloudFormation's three system tags, which AWS does not apply to it.
AWS: recorded behavior only — ListTagsForResource (Smithy: bedrock-agentcore-control ListTagsForResource, GET /tags/{resourceArn}, output `tags` map) on the bundle a stack created returns exactly the tags that were asked for: the template's own Tags entry plus the stack-level tag CreateStack propagates. The recording shows no aws:cloudformation:stack-name, aws:cloudformation:stack-id or aws:cloudformation:logical-id key on this resource.
Emulator: the same read returns those two expected keys plus `aws:cloudformation:stack-name`, `aws:cloudformation:stack-id` and `aws:cloudformation:logical-id`, i.e. the AWS::BedrockAgentCore::ConfigurationBundle handler stamps CloudFormation's system tags onto the resource.
Why: a client that reads a bundle's tags, or that round-trips them through TagResource/UntagResource, sees three keys AWS never set; tag-equality assertions and tag-driven policies (aws:-prefixed keys cannot be written by a caller) break, and an untag/retag cycle that reproduces the read set is then refused.
Fix: the AWS::BedrockAgentCore::ConfigurationBundle resource handler's tag propagation in the CloudFormation provisioning path — this resource takes the template's Tags and the stack's propagated tags only, not the aws:cloudformation:* system tags.
Traces: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete.

## Evidence
Cause 1 — check deploy-policy-wildcard-resource-statement-rejected: `AssertionError: rejected stack ended 'CREATE_COMPLETE'` where ROLLBACK_COMPLETE with the handler reason (ValidationException / HandlerErrorCode InvalidRequest and the wildcard-resource sentence) was expected.
Cause 2 — check deploy-configuration-bundle-round-trip-then-stack-delete: `AssertionError: bundle tags {'aws:cloudformation:stack-name': ..., 'sim2real': ..., 'aws:cloudformation:stack-id': ..., 'aws:cloudformation:logical-id': 'Bundle', 'sim2real-bundle': ...}` where only the stack tag and the template tag were expected. Stack names, bundle names, stack ids and account ids in that line are per-run fillers; the requirement is the absence of the three aws:cloudformation:* keys.

## Steps to Reproduce
Cause 1: CreateStack (CAPABILITY_NAMED_IAM) with an IAM role, an AWS::BedrockAgentCore::PolicyEngine and an AWS::BedrockAgentCore::Policy whose Cedar statement is `permit(principal, action, resource);`. Poll DescribeStacks: it reaches CREATE_COMPLETE instead of ROLLBACK_COMPLETE, and DescribeStackEvents carries no CREATE_FAILED reason for the Policy. The same template with `permit(principal == AgentCore::IamEntity::"<role arn>", action, resource is AgentCore::Gateway);` deploys in both.
Cause 2: CreateStack with Tags=[{Key: sim2real, Value: <stack>}] and one AWS::BedrockAgentCore::ConfigurationBundle whose Properties.Tags is [{Key: sim2real-bundle, Value: <bundle>}]; after CREATE_COMPLETE call bedrock-agentcore-control ListTagsForResource on the bundle ARN and compare the key set.
