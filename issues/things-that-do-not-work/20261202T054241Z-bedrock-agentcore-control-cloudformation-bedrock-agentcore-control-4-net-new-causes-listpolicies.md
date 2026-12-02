Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-policy-wildcard-resource-statement-rejected bedrock-agentcore-control__cloudformation.deploy-resource-policy-mismatched-arn-rejected-and-rolled-back bedrock-agentcore-control__cloudformation.deploy-duplicate-gateway-rate-limit-dimension-keys-rejected-and-rolled-back bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete
Issue-Key: bedrock-agentcore-control__cloudformation|ListPolicies|NotImplemented
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-resource-policy-mismatched-arn-rejected-and-rolled-back|run#15|AssertionError|assert status == "ROLLBACK_COMPLETE", f"mismatched-ARN stack ended {status!r}"
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-duplicate-gateway-rate-limit-dimension-keys-rejected-and-rolled-back|run#15|AssertionError|assert got == _REJECTED, f"RateLimit2 reason {got!r}, expected {_REJECTED!r}"
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete|run#18|AssertionError|assert bundle["components"] == want_components, f"components {bundle['components']!r}"
Issue-Commit: 44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525

# bedrock-agentcore-control: 4 net-new causes — ListPolicies is an unimplemented stub, PutResourcePolicy never validates the statement's resource ARN, the duplicate-dimensionKeys rate-limit refusal uses the wrong code and wording, and GetConfigurationBundle returns unstringified component configuration values

> _Note: this issue was identified against the code base at commit `44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutResourcePolicy

## Description
Four distinct control-plane defects of bedrock-agentcore-control, each surfaced by a CloudFormation-driven behavioral check listed under '### bedrock-agentcore-control__cloudformation'. None is marked ALREADY FILED or OWNED by the suite, and no open issue carries them (list_existing_issues for 'bedrock-agentcore-control' and 'ListPolicies' shows nothing matching).

Cause 1 of 4: ListPolicies is a scaffolded stub and answers NotImplemented.
AWS: Smithy (bedrock-agentcore-control) binds ListPolicies as a real operation; it returns the account's policies (paginated) and its modelled errors are AccessDenied/Validation/ResourceNotFound/Throttling/InternalServer — never a 'not implemented' code.
Emulator: botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListPolicies operation: operation ListPolicies is scaffolded but not implemented in this emulator.
Why: a client cannot enumerate policies at all, and any flow that verifies the absence/presence of a policy after a stack rollback (as this check does) cannot run; the response carries an error code AWS never emits, so retry/error handling keyed on AWS codes misbehaves.
Fix: implement the operation in services/service-com-amazonaws-bedrockagentcorecontrol-amazonbedrockagentcorecontrol/src/ops/list_policies.rs over the policy state, with pagination.
Traces: bedrock-agentcore-control__cloudformation.deploy-policy-wildcard-resource-statement-rejected.

Cause 2 of 4: PutResourcePolicy accepts a policy whose statement Resource is not the resourceArn being written, so no rejection and no rollback.
AWS: Smithy: PutResourcePolicy(resourceArn @required @httpLabel, policy @required) with modelled error ValidationException (400). A statement block whose Resource names anything other than exactly the request's resourceArn is refused with ValidationException and the message 'Policy statement block must contain exactly one resource ARN that matches the provided resource ARN' (the recorded CloudFormation resource-status reason is that sentence followed by the envelope '(Service: Bedrock AgentCore Control; Operation: PutResourcePolicy; Status Code: 400; Error Code: ValidationException; Request ID: <id>)', surfaced to the handler as error code InvalidRequest). Fixed text: the sentence and the envelope labels; variable parts: the operation name, request id and the ARNs taken from the request.
Emulator: the same template whose single statement's Resource is the account/region wildcard arn:<partition>:bedrock-agentcore:<region>:<account>:gateway/* (instead of the gateway's own ARN) is accepted: the stack settles 'CREATE_COMPLETE' where AWS settles 'ROLLBACK_COMPLETE', so there is no CREATE_FAILED row and no refusal at all.
Why: a client that mis-scopes a resource policy gets silent success and a policy AWS would have rejected — an over-broad authorization document is stored, and CloudFormation reports a healthy stack, so the mistake is never surfaced.
Fix: input validation in the bedrock-agentcore-control PutResourcePolicy handler (services/.../src/ops/put_resource_policy.rs) — compare every statement block's Resource against the request's resourceArn and raise ValidationException with the sentence above.
Traces: bedrock-agentcore-control__cloudformation.deploy-resource-policy-mismatched-arn-rejected-and-rolled-back.

Cause 3 of 4: a second gateway rate limit with the same dimensionKeys is refused with the wrong error code and the wrong message.
AWS: recorded behavior — the second CreateGatewayRateLimit sharing a gateway's dimensionKeys is refused so that the CloudFormation resource reason reads 'A limit with dimensionKeys [<keys>] already exists for this gateway (Service: BedrockAgentCoreControl, Status Code: 400, Request ID: <id>)' with handler error code 'AlreadyExists'. Fixed text: 'A limit with dimensionKeys [' … '] already exists for this gateway' plus the envelope labels; variable parts: the dimension-key list from the request and the request id. (Smithy models ConflictException (409) and ValidationException (400) on CreateGatewayRateLimit; the recorded status code is 400.)
Emulator: reason ('gateway <gatewayId> already holds the rate limit <rateLimitId> with the dimension keys <keys>; no two rate limits of a gateway can share the same dimension keys', 'ResourceConflict') — a wholly different sentence, and the handler error code is ResourceConflict instead of AlreadyExists.
Why: a client branching on the handler error code sees ResourceConflict where AWS reports AlreadyExists (idempotent-create and 'already exists' retry logic takes the wrong branch), and operators grepping stack events for the documented sentence find nothing.
Fix: the duplicate-dimensionKeys refusal in the bedrock-agentcore-control CreateGatewayRateLimit handler (message text and error class), and the CloudFormation AWS::BedrockAgentCore::GatewayRateLimit provider's mapping of that refusal onto the AlreadyExists handler error code.
Traces: bedrock-agentcore-control__cloudformation.deploy-duplicate-gateway-rate-limit-dimension-keys-rejected-and-rolled-back.

Cause 4 of 4: GetConfigurationBundle returns component configuration values with their native JSON types instead of the stringified values AWS stores.
AWS: Smithy: GetConfigurationBundle.components -> ComponentConfigurationMap, value ComponentConfiguration{configuration: Document @required} — the model does not constrain the value types, so recorded behavior only: a bundle deployed from CloudFormation with component configuration {enabled: true, threshold: 7} reads back as {'<component>': {'configuration': {'enabled': 'true', 'threshold': '7'}}} — every leaf value is a string.
Emulator: the same bundle reads back as {'<component>': {'configuration': {'enabled': True, 'threshold': 7}}} — boolean and number left as JSON scalars.
Why: a client that round-trips a bundle (reads the components map and writes it back, or compares it against the template it deployed) sees a different document type than AWS returns; equality checks and string-typed consumers of the configuration break.
Fix: the configuration-bundle state/serializer behind CreateConfigurationBundle/GetConfigurationBundle in bedrock-agentcore-control — store/emit component configuration leaves as strings.
Traces: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete.

## Evidence
Cause 1: botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListPolicies operation: operation ListPolicies is scaffolded but not implemented in this emulator.
Cause 2: AssertionError: mismatched-ARN stack ended 'CREATE_COMPLETE' — expected 'ROLLBACK_COMPLETE' and a GatewayResourcePolicy CREATE_FAILED row whose reason is ('Policy statement block must contain exactly one resource ARN that matches the provided resource ARN (Service: Bedrock AgentCore Control; Operation: PutResourcePolicy; Status Code: 400; Error Code: ValidationException; Request ID: <id>)', 'InvalidRequest'). The positive control (statement Resource = the gateway's own ARN) passed, so only the mismatch check is missing.
Cause 3: AssertionError: RateLimit2 reason ('gateway <gatewayId> already holds the rate limit <rateLimitId> with the dimension keys targetName; no two rate limits of a gateway can share the same dimension keys', 'ResourceConflict'), expected ('A limit with dimensionKeys [targetName] already exists for this gateway (Service: BedrockAgentCoreControl, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)', 'AlreadyExists').
Cause 4: AssertionError: components {'sim2real_component': {'configuration': {'enabled': True, 'threshold': 7}}} — expected {'sim2real_component': {'configuration': {'enabled': 'true', 'threshold': '7'}}}.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the four causes are exactly the failing checks named in trace_ids.
2. Cause 1: call ListPolicies on bedrock-agentcore-control (as the policy-rollback check does after deploying an AWS::BedrockAgentCore::Policy stack) and observe the NotImplemented error.
3. Cause 2: CreateStack a gateway plus an AWS::BedrockAgentCore::ResourcePolicy whose ResourceArn is GetAtt Gateway.GatewayArn but whose statement Resource is arn:${AWS::Partition}:bedrock-agentcore:${AWS::Region}:${AWS::AccountId}:gateway/*, then wait for the stack's terminal status; it reaches CREATE_COMPLETE instead of ROLLBACK_COMPLETE. Equivalently call PutResourcePolicy directly with a non-matching statement Resource and observe it is accepted.
4. Cause 3: in one gateway, create a rate limit with dimensionKeys ['targetName'], then declare/create a second rate limit with the same dimensionKeys, and read the refusal (its error code and message) — directly, or via the CREATE_FAILED ResourceStatusReason of the second AWS::BedrockAgentCore::GatewayRateLimit.
5. Cause 4: deploy an AWS::BedrockAgentCore::ConfigurationBundle whose component configuration contains a boolean and a number, then call GetConfigurationBundle and inspect components[<component>]['configuration'] value types.
