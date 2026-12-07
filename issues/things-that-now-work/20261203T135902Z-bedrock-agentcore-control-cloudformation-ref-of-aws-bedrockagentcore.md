Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete|run#13|AssertionError|assert out["PolicyEngineRef"] == listed_pe[0]["policyEngineArn"], (
Issue-Commit: ea996eb8b374c09abecbc74cf0c4b4e68ff15053

# bedrock-agentcore-control + cloudformation: Ref of AWS::BedrockAgentCore::PolicyEngine resolves to the policy-engine ID instead of its policyEngineArn

## Resolution

Closed: the CloudFormation registry arm publishes the policy engine's `policyEngineArn` as
the resource's identity — the value `Ref` resolves to — with the minted `policyEngineId`
exposed only through the `PolicyEngineId` read-only attribute, and the AgentCore tag plane
serves a policy engine's own tag set, so the `ListTagsForResource` call the check makes with
that ARN is answered with the set the create persisted. The named check replays end to end.

What this change adds on top of that: `core/router/tests/all/cloudformation_agentcore_policy_engine_ref_is_its_arn.rs`
pins the rule across declared names — the stack's `Ref` output equals the `policyEngineArn`
`ListPolicyEngines` reports for the declared name and the one `GetPolicyEngine` answers for
the published id, while `PolicyEngineId` carries the minted identifier, which is not an ARN —
and the tag plane's ARN resolution is read in one place, so the resolution that admits a tag
call and the tag set it is served against cannot drift apart.


> _Note: this issue was identified against the code base at commit `ea996eb8b374c09abecbc74cf0c4b4e68ff15053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: the CloudFormation resource type AWS::BedrockAgentCore::PolicyEngine publishes the wrong physical identity, so {"Ref": "<PolicyEngine>"} resolves to the policy engine's ID rather than to its ARN. Failing check: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete.

AWS: recorded behavior only for the CFN resource schema. The recording's template declares Outputs PolicyEngineRef = {"Ref": "PolicyEngine"}, PolicyEngineId = {"Fn::GetAtt": ["PolicyEngine", "PolicyEngineId"]} and PolicyEngineArn = {"Fn::GetAtt": ["PolicyEngine", "PolicyEngineArn"]}, and the recorded run has Ref == the policyEngineArn that bedrock-agentcore-control's ListPolicyEngines/GetPolicyEngine report for the declared Name — i.e. the resource's Ref/physical id is the policy-engine ARN, while the separate PolicyEngineId attribute carries the id. Smithy (bedrock-agentcore-control): CreatePolicyEngine/GetPolicyEngine output carries BOTH policyEngineId (ResourceId, @required, @pattern ^[A-Za-z][A-Za-z0-9_]*-[a-z0-9_]{10}$) and policyEngineArn (PolicyEngineArn, @required, @pattern ^arn:aws[-a-z]{0,7}:bedrock-agentcore:[a-z0-9-]{9,15}:[0-9]{12}:policy-engine/[a-zA-Z][a-zA-Z0-9-_]{0,47}-[a-zA-Z0-9_]{10}$); ListPolicyEngines reports the same pair per engine. These are two distinct values and only the second is an ARN.

Emulator: for a CREATE_COMPLETE stack containing one AWS::BedrockAgentCore::PolicyEngine, the PolicyEngineRef output carries the engine's ID — general form <declaredName>-<10-char suffix>, matching the ResourceId pattern — while ListPolicyEngines for that same declared name reports policyEngineArn = arn:<partition>:bedrock-agentcore:<region>:<account>:policy-engine/<declaredName>-<10-char suffix>. So Ref != policyEngineArn; the emulator has published the id where AWS publishes the ARN. (The check asserts the Ref first and stops there, so the remaining assertions of that check — GetAtt PolicyEngineArn, the Policy child's Ref/PolicyId, the policy-removing update, and the ResourceNotFoundException messages 'Policy with ID <policyId> not found' / 'Policy engine with ID <policyEngineId> not found' after the stack delete — were never reached and are not claimed here; closing this cause requires that check to pass end to end.)

Why: a client that wires {"Ref": "PolicyEngine"} into a place that requires an ARN — an IAM policy Resource, a cross-stack Export consumed as an ARN, a ListTagsForResource/TagResource call, or any AgentCore property typed as a policy-engine ARN — receives a bare identifier. Every such downstream call is refused or mis-targeted even though the stack reports CREATE_COMPLETE, and a template that works against AWS silently produces a broken estate here.

Fix: the AWS::BedrockAgentCore::PolicyEngine resource provider in the CloudFormation service's resource registry — its primary identifier (the value Ref resolves to) must be the policyEngineArn from the CreatePolicyEngine response, with policyEngineId exposed only through the PolicyEngineId read-only attribute. No change is needed in bedrock-agentcore-control itself: ListPolicyEngines already returns both values in the modelled shapes.

Related but not covering: the open issue 20261202T054241Z-bedrock-agentcore-control-cloudformation-7-net-new-causes.md bundles the same class of defect for other AgentCore resource types (Dataset, OAuth2CredentialProvider, RuntimeEndpoint) but does not name PolicyEngine and does not carry this check's replay key.

Traces: bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete.

## Evidence
Failing check bedrock-agentcore-control__cloudformation.deploy-policyengine-and-policy-round-trip-then-child-and-stack-delete, verdict mismatch:

  File "check_bedrock_agentcore_control__cloudformation_deploy_policyengine_and_policy_round_trip_then_child_and_stack_delete.py", line 269, in run
    assert out["PolicyEngineRef"] == listed_pe[0]["policyEngineArn"], (
  AssertionError: Ref 'sim2realPolEng81b90e677c3e-lur4d26ur4' != ListPolicyEngines arn 'arn:aws:bedrock-agentcore:us-west-2:000000000000:policy-engine/sim2realPolEng81b90e677c3e-lur4d26ur4'

The stack had already settled CREATE_COMPLETE and ListPolicyEngines found exactly one engine for the declared Name. The two values above are, generally: Ref = <declaredName>-<10-char suffix> (the policyEngineId) vs the required arn:<partition>:bedrock-agentcore:<region>:<account>:policy-engine/<declaredName>-<10-char suffix>. The name 'sim2realPolEng81b90e677c3e', the suffix 'lur4d26ur4', the region, the account id and the stack id are per-run values filling that template, not part of the requirement; the requirement is that Ref equals the policyEngineArn the service reports for the same engine.

Expected: out["PolicyEngineRef"] == ListPolicyEngines(...)['policyEngines'][i]['policyEngineArn'] == GetPolicyEngine(policyEngineId=out["PolicyEngineId"])['policyEngineArn'].
Actual:   out["PolicyEngineRef"] == the policyEngineId (equal to out["PolicyEngineId"]), not the ARN.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failure is the check listed in trace_ids under '### bedrock-agentcore-control__cloudformation'.
2. cloudformation.CreateStack with Capabilities=["CAPABILITY_NAMED_IAM"] and a template containing: an AWS::IAM::Role assumable by bedrock-agentcore.amazonaws.com; an AWS::BedrockAgentCore::PolicyEngine with Properties {Name: <alnum name>, Tags: [...]}; an AWS::BedrockAgentCore::Policy whose PolicyEngineId is Fn::GetAtt [PolicyEngine, PolicyEngineId]; and Outputs PolicyEngineRef = {"Ref": "PolicyEngine"}, PolicyEngineId = Fn::GetAtt [PolicyEngine, PolicyEngineId], PolicyEngineArn = Fn::GetAtt [PolicyEngine, PolicyEngineArn].
3. Poll DescribeStacks by StackId until CREATE_COMPLETE, then read the stack Outputs.
4. Call bedrock-agentcore-control ListPolicyEngines (paginated) and select the engine whose name equals the declared Name.
5. Compare the PolicyEngineRef output with that engine's policyEngineArn: the emulator returns the policyEngineId, AWS returns the ARN. Cross-check with GetPolicyEngine(policyEngineId=<PolicyEngineId output>)['policyEngineArn'], which equals the GetAtt PolicyEngineArn output but not the Ref.
