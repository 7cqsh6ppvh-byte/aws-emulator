Issue-Source: trace-sweep-divergence
Issue-Trace: create-stack-template-refusals-past-validation
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: create-stack-template-refusals-past-validation
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation|CreateStack|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Related: 20261117T174532Z-cloudformation-refusal-ordering-drift-status-and-registry-message.md
Issue-Commit: 3174c016995161107db860ba21a7cdd971970c9e

# cloudformation CreateStack reports AlreadyExistsException instead of the template ValidationError, so name-collision is checked before template validation

> _Note: this issue was identified against the code base at commit `3174c016995161107db860ba21a7cdd971970c9e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new cause. CreateStack answers a structurally invalid template with the stack-name state-collision error instead of the template validation error, i.e. the stack-name collision check runs ahead of template parse/validation (and/or a refused create still reserves the name).

Cause 1 of 1: CreateStack with a template whose Fn::If references an undeclared condition.
AWS: Smithy (com.amazonaws.cloudformation#CreateStack) models input StackName (required) and TemplateBody (@length min 1) / TemplateURL, and exactly four errors: AlreadyExistsException, InsufficientCapabilitiesException, LimitExceededException, TokenAlreadyExistsException (all errorKind client, httpError 400, awsQueryError code == shape name). No template-structure error is modeled, so AWS reports a template parse/validation failure as the service-common awsQuery error with HTTP 400, Error.Type 'Sender' and Error.Code 'ValidationError'. For this error class the message is 'Template error: unresolved condition dependency <conditionName> in Fn::If': the fixed text is 'Template error: unresolved condition dependency ' and ' in Fn::If', and the single variable part is the unresolved condition name taken from the submitted template. AWS performs this template validation on every CreateStack and reports it in preference to the stack-state name check; a CreateStack AWS refuses creates NO stack, so the requested StackName remains free for the next attempt.
Emulator: HTTP 400 (status class matches) but $.ErrorResponse.Error.Code = 'AlreadyExistsException' and $.ErrorResponse.Error.Message = 'Stack [<stackName>] already exists' — the message's variable part is the StackName from the request rather than the offending condition name, and the modeled AlreadyExistsException is served where the common ValidationError is required. The whole cluster of seven template-refusal probes in this fixture (task#3 through task#9, each a different structural template defect) collapses onto this one name-collision answer, which is the signature of the first probe having created and reserved the stack name instead of being refused.
Why: clients branch on the error code. AlreadyExistsException tells an SDK/CLI/CDK deploy wrapper that the stack exists and must be updated or adopted, so a malformed template is retried as an update or surfaced as a spurious name conflict, and the actual template defect — the only actionable information — is never reported to the template author. Validation-oriented tests that assert Code 'ValidationError' and the 'Template error: ...' sentence fail against the emulator.
Fix: CreateStack's request-validation path in the CloudFormation operation handler — run template parse / condition-resolution validation and emit the common ValidationError (Type 'Sender', HTTP 400) with the 'Template error: ...' wording before consulting stack state for a name collision, and do not write a stack record for a create that is refused.
Traces: create-stack-template-refusals-past-validation#task#3 (same cluster also covers task#4, task#5, task#6, task#7, task#8, task#9 of that fixture — 7 affected steps).

Related open issue, named for the fixer and NOT covering this cluster's replay key: 20261117T174532Z-cloudformation-refusal-ordering-drift-status-and-registry-message.md describes the same refusal-ordering fault but registers only the Error.Code key for this operation; the replay reports this cluster (Error.Code AND Error.Message) as unowned, so it is filed here so the Message divergence is re-replayed and closed.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (score 34.7%, 67 divergence clusters; this is the only cluster with stub_path='' and owned_by=[]).

Fixture create-stack-template-refusals-past-validation, step task#3, service cloudformation, operation CreateStack, verdict mismatch, expected_status 400 / actual_status 400:
  $.ErrorResponse.Error.Code: value_mismatch (expected 'ValidationError', got 'AlreadyExistsException')
  $.ErrorResponse.Error.Message: value_mismatch (expected 'Template error: unresolved condition dependency Missing in Fn::If', got 'Stack [sim2real-probe-cfn-f35b5545] already exists')
  affected_count 7: task#3, task#4, task#5, task#6, task#7, task#8, task#9 of the same fixture.

Requirement vs per-run value: the requirement is HTTP 400 with Error.Type 'Sender', Error.Code 'ValidationError' and the message template 'Template error: unresolved condition dependency ' + <condition name from the submitted template> + ' in Fn::If'. The condition name 'Missing' and the stack name 'sim2real-probe-cfn-f35b5545' in the recording are values from that run's request, not part of the requirement; the RequestId is shape-asserted and is not compared.

Model citation: Smithy CreateStack errors = {AlreadyExistsException, InsufficientCapabilitiesException, LimitExceededException, TokenAlreadyExistsException}, each errorKind client / httpError 400 / awsQueryError code == shape name — no template-structure error, so AWS uses the service-common query Code 'ValidationError'.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus).
2. Read fixture 'create-stack-template-refusals-past-validation', step task#3 (and task#4..task#9 of the same fixture).
3. Equivalently, by hand: issue CreateStack against a StackName never used before, with a TemplateBody whose Fn::If references a condition that is not declared in the Conditions block.
4. Expect HTTP 400 with $.ErrorResponse.Error.Type 'Sender', Error.Code 'ValidationError' and Error.Message 'Template error: unresolved condition dependency <conditionName> in Fn::If'; observe Error.Code 'AlreadyExistsException' and Error.Message 'Stack [<stackName>] already exists'.
5. Confirm the ordering half of the defect: after the refused create, call DescribeStacks on that StackName — AWS has no such stack, so the name must still be free and the invalid-template create must fail with the same ValidationError on re-issue rather than with AlreadyExistsException.
