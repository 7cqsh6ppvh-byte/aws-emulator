Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-managed-instances-per-environment-concurrency-range
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-managed-instances-per-environment-concurrency-range
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|CreateFunction|4xx->2xx|$.Type
Issue-Related: 20261130T011247Z-lambda-stores-unresolvable-runtime-version-and-capacity-provider.md
Issue-Related: 20261205T160816Z-lambda-createfunction-accepts-a-capacityproviderconfig-naming-an-absent.md
Issue-Commit: 756e4f3f64713986baf55b5fe6ecd98dc638cd6a

# Lambda CreateFunction creates the function instead of refusing an absent capacity provider

> _Note: this issue was identified against the code base at commit `756e4f3f64713986baf55b5fe6ecd98dc638cd6a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction

## Description
One cause.

Cause 1 of 1: CreateFunction accepts a CapacityProviderConfig that names a capacity provider which does not exist, and creates the function.
AWS: Smithy: CreateFunction (POST /2015-03-31/functions, http code 201) takes input member CapacityProviderConfig (com.amazonaws.lambda#CapacityProviderConfig, required member LambdaManagedInstancesCapacityProviderConfig) and models ResourceNotFoundException with httpError 404. AWS resolves the referenced capacity provider before creating anything and answers 404 ResourceNotFoundException with $.Type 'User' and the message "Capacity provider not found: <capacity-provider-arn>. Check that the ARN is correct and the capacity provider exists in this Region." - the fixed text is "Capacity provider not found: " and ". Check that the ARN is correct and the capacity provider exists in this Region.", and the only variable part is the capacity-provider ARN echoed from the request. No function is created.
Emulator: 201 with a full FunctionConfiguration - the function is created pointing at a capacity provider that resolves to nothing, and no Message/Type/x-amzn-errortype is emitted.
Why: a client's invalid compute placement is silently accepted, so it believes the function is deployed. The misconfiguration surfaces later (at invoke, or on AWS at deploy time) instead of at the call that caused it, and the created record makes the whole scenario diverge afterwards: the retry then reports a name conflict and GetFunctionConfiguration answers 200 for a function AWS never created.
Fix: CreateFunction's handler - resolve CapacityProviderConfig's referenced capacity provider against state before creating the function, and raise ResourceNotFoundException (404) with the message above when it is absent.
Traces: lambda-managed-instances-per-environment-concurrency-range#task#4.

Related: the open issue 20261130T011247Z-lambda-stores-unresolvable-runtime-version-and-capacity-provider.md describes the same family of unresolvable-reference faults, but the replay does not report it as owning this cluster (owned_by is empty for service=lambda|CreateFunction|status=404->201|keys=$.Message,$.Type,$headers.x-amzn-errortype,status - that issue's recorded keys cover only the $.Message projection of a 4xx->2xx CreateFunction, not the status/Type/errortype divergence). It is filed here so the status-code and error-shape divergence is replayed and closed; a fixer should close both together.

## Evidence
lambda-managed-instances-per-environment-concurrency-range#task#4 (CreateFunction): status expected 404, got 201; $.Type missing (expected 'User', got None); $.Message missing (expected 'Capacity provider not found: arn:aws:lambda:us-west-2:000000000000:capacity-provider:sim2real-probe-lambda-absent-cp-a16b172d. Check that the ARN is correct and the capacity provider exists in this Region.', got None); $headers.x-amzn-errortype missing (expected a shaped error type, got None). The ARN in the recorded message is the one that step's request sent; the sentence around it is the fixed text.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Replay fixture lambda-managed-instances-per-environment-concurrency-range. Step task#4 sends CreateFunction with a CapacityProviderConfig referencing a capacity provider ARN that was never created in the run; the emulator answers 201 instead of 404 ResourceNotFoundException.
3. The following steps of the same fixture show the cascade (task#5 answers 409 'Function already exist', task#6 GetFunctionConfiguration answers 200).
