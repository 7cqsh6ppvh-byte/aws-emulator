Issue-Source: trace-sweep-divergence
Issue-Trace: invoke-stream-invocation-type-enum-is-case-sensitive
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: invoke-stream-invocation-type-enum-is-case-sensitive invoke-stream-log-type-outside-enum-refused-tail-carries-log invoke-stream-tenant-id-length-bounds-on-isolated-function lambda-invoke-stream-body-parsed-as-json-whatever-content-type lambda-create-capacity-provider-predefined-metric-type-enum lambda-create-code-signing-config-untrusted-artifact-policy-enum lambda-create-function-url-config-auth-type-enum lambda-recursion-config-loop-value-outside-enum-rejected list-capacity-providers-state-filter-enum-values
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|InvokeWithResponseStream|4xx->4xx|$.message
Issue-Key: lambda|CreateCapacityProvider|4xx->4xx|$.message
Issue-Key: lambda|CreateCodeSigningConfig|4xx->4xx|$.message
Issue-Key: lambda|CreateFunctionUrlConfig|4xx->4xx|$.message
Issue-Key: lambda|PutFunctionRecursionConfig|4xx->4xx|$.message
Issue-Key: lambda|ListCapacityProviders|4xx->4xx|$.message
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda ValidationException enum value sets diverge from AWS in order and membership (6 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeWithResponseStream

## Description
Six operations refuse an out-of-enum member with HTTP 400 and the right message template -- "1 validation error detected: Value '<value>' at '<member path>' failed to satisfy constraint: Member must satisfy enum value set: [<values>]" -- but the bracketed value list is serialized in a different order from AWS's, and in one case with a different membership. The fixed text of the message, the status and the error class all match; only the enumerated set inside the brackets diverges. The emulator appears to emit each enum in Smithy member-declaration order, while AWS's per-enum order is its own and must be reproduced per enum. An existing open issue, 20261127T155721Z-lambda-validation-enum-value-sets-are-listed-alphabetically.md, reports the same family for logType and loggingConfig.systemLogLevel; it does not carry any of the six members below, so these are net-new and each needs its own value list corrected.

Cause 1 of 6: InvokeWithResponseStream, member 'invocationType'.
AWS: recorded behavior only for the order -- the recorded 400 lists the set as [DryRun, RequestResponse, Event]. Note this is a MEMBERSHIP difference as well as an order one: AWS's live service names a third value, Event, that the Smithy model does not carry (smithy_query shape ResponseStreamingInvocationType = values [RequestResponse, DryRun]). Fixed text is the "1 validation error detected: ... Member must satisfy enum value set: [...]" template; the variable parts are the rejected value and the member path, both taken from the request.
Emulator: serves [RequestResponse, DryRun] -- the model's member order, and missing Event.
Why: a client or SDK test that asserts on the refusal text, or a user who reads the list to discover the legal values, is told Event is not an accepted invocation type when AWS says it is.
Fix: the validation layer's enum-refusal formatter for InvokeWithResponseStream's invocationType -- the value list must be a per-enum literal matching AWS, not derived from the model's member order.
Traces: invoke-stream-invocation-type-enum-is-case-sensitive#task#5 (and the cluster's other four members across invoke-stream-log-type-outside-enum-refused-tail-carries-log, invoke-stream-tenant-id-length-bounds-on-isolated-function and lambda-invoke-stream-body-parsed-as-json-whatever-content-type).

Cause 2 of 6: CreateCapacityProvider, member 'capacityProviderScalingConfig.scalingPolicies.<n>.member.predefinedMetricType'.
AWS: recorded behavior only -- set listed as [LambdaCapacityProviderAverageGPUUtilization, LambdaCapacityProviderAverageCPUUtilization].
Emulator: [LambdaCapacityProviderAverageCPUUtilization, LambdaCapacityProviderAverageGPUUtilization] -- the two entries transposed.
Why: same as cause 1; the refusal text is a documented part of the contract and does not match.
Fix: the CreateCapacityProvider validation path's enum-refusal formatter.
Traces: lambda-create-capacity-provider-predefined-metric-type-enum#task#1, #task#2.

Cause 3 of 6: CreateCodeSigningConfig, member 'codeSigningPolicies.untrustedArtifactOnDeployment'.
AWS: recorded behavior only -- set listed as [Enforce, Warn]. Smithy: CodeSigningPolicies.UntrustedArtifactOnDeployment targets CodeSigningPolicy.
Emulator: [Warn, Enforce].
Why: same as cause 1.
Fix: the CreateCodeSigningConfig validation path's enum-refusal formatter.
Traces: lambda-create-code-signing-config-untrusted-artifact-policy-enum#task#2, #task#3.

Cause 4 of 6: CreateFunctionUrlConfig, member 'authType'.
AWS: recorded behavior only -- set listed as [AWS_IAM, NONE]. Smithy: FunctionUrlAuthType values [NONE, AWS_IAM].
Emulator: [NONE, AWS_IAM] -- model order, not AWS's.
Why: same as cause 1.
Fix: the CreateFunctionUrlConfig validation path's enum-refusal formatter.
Traces: lambda-create-function-url-config-auth-type-enum#task#4, #task#5.

Cause 5 of 6: PutFunctionRecursionConfig, member 'recursiveLoop'.
AWS: recorded behavior only -- set listed as [Terminate, Allow]. Smithy: RecursiveLoop values [Allow, Terminate].
Emulator: [Allow, Terminate].
Why: same as cause 1.
Fix: the PutFunctionRecursionConfig validation path's enum-refusal formatter.
Traces: lambda-recursion-config-loop-value-outside-enum-rejected#task#5.

Cause 6 of 6: ListCapacityProviders, member 'state'.
AWS: recorded behavior only -- set listed as [Active, Deleting, Pending, Failed]. Smithy: CapacityProviderState values [Pending, Active, Failed, Deleting].
Emulator: [Pending, Active, Failed, Deleting].
Why: same as cause 1.
Fix: the ListCapacityProviders validation path's enum-refusal formatter.
Traces: list-capacity-providers-state-filter-enum-values#task#12, #task#13.

## Evidence
All six clusters are verdict=mismatch with expected_status 400 == actual_status 400, the only diverging key being $.message.

Cause 1 (InvokeWithResponseStream, invoke-stream-invocation-type-enum-is-case-sensitive#task#5):
  expected "1 validation error detected: Value 'dryrun' at 'invocationType' failed to satisfy constraint: Member must satisfy enum value set: [DryRun, RequestResponse, Event]"
  actual   "1 validation error detected: Value 'dryrun' at 'invocationType' failed to satisfy constraint: Member must satisfy enum value set: [RequestResponse, DryRun]"

Cause 2 (CreateCapacityProvider, lambda-create-capacity-provider-predefined-metric-type-enum#task#1):
  expected set [LambdaCapacityProviderAverageGPUUtilization, LambdaCapacityProviderAverageCPUUtilization]
  actual   set [LambdaCapacityProviderAverageCPUUtilization, LambdaCapacityProviderAverageGPUUtilization]

Cause 3 (CreateCodeSigningConfig, lambda-create-code-signing-config-untrusted-artifact-policy-enum#task#2):
  expected "Value 'Block' at 'codeSigningPolicies.untrustedArtifactOnDeployment' ... enum value set: [Enforce, Warn]"
  actual   "... enum value set: [Warn, Enforce]"

Cause 4 (CreateFunctionUrlConfig, lambda-create-function-url-config-auth-type-enum#task#4):
  expected "Value 'aws_iam' at 'authType' ... enum value set: [AWS_IAM, NONE]"
  actual   "... enum value set: [NONE, AWS_IAM]"

Cause 5 (PutFunctionRecursionConfig, lambda-recursion-config-loop-value-outside-enum-rejected#task#5):
  expected "Value 'allow' at 'recursiveLoop' ... enum value set: [Terminate, Allow]"
  actual   "... enum value set: [Allow, Terminate]"

Cause 6 (ListCapacityProviders, list-capacity-providers-state-filter-enum-values#task#12):
  expected "Value 'Enabled' at 'state' ... enum value set: [Active, Deleting, Pending, Failed]"
  actual   "... enum value set: [Pending, Active, Failed, Deleting]"

model citations: smithy_query query=shape on ResponseStreamingInvocationType, CapacityProviderState, FunctionUrlAuthType, RecursiveLoop, CodeSigningPolicies.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Cause 1: replay fixture invoke-stream-invocation-type-enum-is-case-sensitive and inspect step task#5 -- POST InvokeWithResponseStream with invocationType='dryrun'; compare the $.message enum list.
3. Cause 2: fixture lambda-create-capacity-provider-predefined-metric-type-enum, step task#1 -- CreateCapacityProvider with capacityProviderScalingConfig.scalingPolicies[1].predefinedMetricType='LambdaCapacityProviderAverageMemoryUtilization'.
4. Cause 3: fixture lambda-create-code-signing-config-untrusted-artifact-policy-enum, step task#2 -- CreateCodeSigningConfig with codeSigningPolicies.untrustedArtifactOnDeployment='Block'.
5. Cause 4: fixture lambda-create-function-url-config-auth-type-enum, step task#4 -- CreateFunctionUrlConfig with authType='aws_iam'.
6. Cause 5: fixture lambda-recursion-config-loop-value-outside-enum-rejected, step task#5 -- PutFunctionRecursionConfig with recursiveLoop='allow'.
7. Cause 6: fixture list-capacity-providers-state-filter-enum-values, step task#12 -- ListCapacityProviders with state='Enabled'.
Each returns 400 with the correct template and the wrong bracketed value list.
