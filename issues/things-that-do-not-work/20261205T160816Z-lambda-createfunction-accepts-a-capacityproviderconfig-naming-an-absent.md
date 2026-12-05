Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-managed-instances-per-environment-concurrency-range
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-managed-instances-per-environment-concurrency-range
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|CreateFunction|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|CreateFunction|4xx->2xx|status
Issue-Related: 20261116T141500Z-lambda-createfunction-accepts-an-execution-role-lambda-cannot-assume.md
Issue-Related: 20261130T011247Z-lambda-stores-unresolvable-runtime-version-and-capacity-provider.md
Issue-Commit: 081dfdde299a912df348ac91c20c4423b15a749c

# lambda CreateFunction accepts a CapacityProviderConfig naming an absent capacity provider instead of refusing 404

> _Note: this issue was identified against the code base at commit `081dfdde299a912df348ac91c20c4423b15a749c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction

## Description
One wire cause. CreateFunction creates a function whose CapacityProviderConfig points at a capacity provider that does not exist, instead of resolving the reference and refusing.
AWS: Smithy: CreateFunction (POST /2015-03-31/functions, success 201) takes a CapacityProviderConfig member and models ResourceNotFoundException as a 404 client error. When the referenced capacity provider cannot be resolved AWS refuses with 404, $.Type 'User' and the message 'Capacity provider not found: <capacity-provider-arn>. Check that the ARN is correct and the capacity provider exists in this Region.' - that sentence is fixed text; the only variable part is the capacity-provider ARN echoed from the request. No function is created.
Emulator: 201 - the function is created and the unresolvable capacity-provider reference is stored. The response carries no $.Message, no $.Type and no x-amzn-errortype.
Why: a client gets a function whose compute placement names nothing. The misconfiguration is invisible at create time, where AWS reports it, and surfaces later (at invoke time, or not at all); a caller that depends on the 404 to detect a typo'd or not-yet-created capacity provider never sees it, and the function it believes it provisioned on AWS was in fact never created there.
Fix: the CreateFunction handler - resolve CapacityProviderConfig's capacity-provider ARN against state before creating the function, and serve ResourceNotFoundException with AWS's sentence when it does not resolve.
Traces: lambda-managed-instances-per-environment-concurrency-range#task#4.
Related: the open issue 20261130T011247Z-lambda-stores-unresolvable-runtime-version-and-capacity-provider.md describes the same guard as its cause 5, but its replay pointer names only the fixture id without a step binding, so this cluster is not covered by it and the replay reports no owner. Fixing either should close both; this issue is filed so the step is actually re-replayed.

## Evidence
lambda-managed-instances-per-environment-concurrency-range#task#4 (CreateFunction with a CapacityProviderConfig referencing a capacity provider that was never created):
  Expected: status 404, $.Type 'User', $.Message 'Capacity provider not found: arn:aws:lambda:<region>:<account>:capacity-provider:<absent-cp-name>. Check that the ARN is correct and the capacity provider exists in this Region.', x-amzn-errortype set (shaped, not asserted).
  Actual:   status 201; $.Message, $.Type and x-amzn-errortype all absent - the function is created.
  (The region, account and the generated capacity-provider name in the recorded ARN are this run's values filling the message template, not requirements.)

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus().
2. Replay fixture lambda-managed-instances-per-environment-concurrency-range. Step task#4 sends CreateFunction with a CapacityProviderConfig whose capacity-provider ARN names a provider that was never created in this account/region.
3. AWS answers 404 ResourceNotFoundException with $.Type 'User' and 'Capacity provider not found: <arn>. Check that the ARN is correct and the capacity provider exists in this Region.'; the emulator answers 201 and stores the function.
4. After the fix, re-replay the fixture: task#4 must answer the 404 above and no function must exist afterwards.
