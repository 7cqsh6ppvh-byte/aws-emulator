Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-runtime-version-arn-pattern
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-runtime-version-arn-pattern lambda-managed-instances-per-environment-concurrency-range
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|PutRuntimeManagementConfig|4xx->2xx|$.message
Issue-Key: lambda|PutRuntimeManagementConfig|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|PutRuntimeManagementConfig|4xx->2xx|status
Issue-Key: lambda|GetRuntimeManagementConfig|2xx->2xx|$.RuntimeVersionArn
Issue-Key: lambda|GetRuntimeManagementConfig|2xx->2xx|$.UpdateRuntimeOn
Issue-Key: lambda|PutRuntimeManagementConfig|2xx->4xx|$.FunctionArn
Issue-Key: lambda|PutRuntimeManagementConfig|2xx->4xx|$.RuntimeVersionArn
Issue-Key: lambda|PutRuntimeManagementConfig|2xx->4xx|$.UpdateRuntimeOn
Issue-Key: lambda|PutRuntimeManagementConfig|2xx->4xx|status
Issue-Key: lambda|CreateFunction|4xx->2xx|$.Message
Issue-Key: lambda|CreateFunction|4xx->4xx|$.Message
Issue-Key: lambda|CreateFunction|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|CreateFunction|4xx->4xx|status
Issue-Key: lambda|GetFunctionConfiguration|4xx->2xx|$.Message
Issue-Key: lambda|GetFunctionConfiguration|4xx->2xx|$.Type
Issue-Key: lambda|GetFunctionConfiguration|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetFunctionConfiguration|4xx->2xx|status
Issue-Related: 20261116T024510Z-lambda-3-net-new-causes-in-request-validation.md
Issue-Related: 20261116T141500Z-lambda-createfunction-accepts-an-execution-role-lambda-cannot-assume.md
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda stores unresolvable runtime-version and capacity-provider references instead of refusing (7 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutRuntimeManagementConfig

## Description
Two write paths accept an ARN that names a resource the emulator cannot resolve, store it verbatim, and then serve it back. AWS refuses both references up front. In each case the unenforced guard leaves a record AWS never created, and the remaining steps of the scenario then diverge as cascades.

Cause 1 of 7: PutRuntimeManagementConfig accepts a runtime-version ARN in a form AWS does not serve.
AWS: 400 with the message "Invalid runtime version ARN (<runtime-version-arn>). Check the runtime version ARN and retry the request." -- fixed text with the rejected ARN echoed from the request. AWS's runtime-version ARNs have the form arn:aws:lambda:<region>::runtime:<64-hex digest> (no account id, 'runtime:' not 'runtime/<name>/version/<n>'), as the later recorded success in the same fixture shows.
Emulator: 200 -- the account-scoped 'runtime/python3.12/version/1' ARN is accepted.
Why: a client pins a runtime version using a reference AWS rejects; the pin appears to work locally and fails on AWS.
Fix: PutRuntimeManagementConfig's input validation -- validate RuntimeVersionArn against the runtime-version ARN grammar before storing it.
Traces: lambda-runtime-version-arn-pattern#task#6.

Cause 2 of 7: GetRuntimeManagementConfig serves the illegally-stored pin (cascade of cause 1).
AWS: 200 with UpdateRuntimeOn 'Auto' and NO RuntimeVersionArn -- the refused Put left the function on automatic runtime updates.
Emulator: UpdateRuntimeOn 'Manual' and RuntimeVersionArn set to the rejected value.
Why: a client reading back the runtime-management config believes a manual pin is in force when AWS has none.
Fix: follows from cause 1.
Traces: lambda-runtime-version-arn-pattern#task#7.

Cause 3 of 7: the subsequent legal PutRuntimeManagementConfig answers 409 instead of 200 (cascade of cause 1).
AWS: 200 with FunctionArn, RuntimeVersionArn (the arn:aws:lambda:<region>::runtime:<digest> form) and UpdateRuntimeOn 'Manual'.
Emulator: 409 with none of those members.
Why: the legal pin is blocked by the state the refused call created, so the scenario's intended configuration is unreachable.
Fix: follows from cause 1.
Traces: lambda-runtime-version-arn-pattern#task#8.

Cause 4 of 7: GetRuntimeManagementConfig still reports the earlier bad ARN (cascade of causes 1 and 3).
AWS: RuntimeVersionArn is the digest-form ARN set by the legal Put.
Emulator: still the account-scoped 'runtime/python3.12/version/1' value.
Why: as cause 2 -- the read does not reflect the configuration the client successfully applied on AWS.
Fix: follows from causes 1 and 3.
Traces: lambda-runtime-version-arn-pattern#task#9.

Cause 5 of 7: CreateFunction accepts a reference to a capacity provider that does not exist.
AWS: 404 with $.Type 'User' and the message "Capacity provider not found: <capacity-provider-arn>. Check that the ARN is correct and the capacity provider exists in this Region." -- fixed text with the ARN echoed from the request.
Emulator: 201 -- the function is created pointing at a non-existent capacity provider.
Why: a client gets a function whose compute placement names nothing; the misconfiguration surfaces only at invoke time (or not at all) instead of at create time.
Fix: CreateFunction's handler -- resolve the referenced capacity provider ARN before creating the function.
Traces: lambda-managed-instances-per-environment-concurrency-range#task#4.

Cause 6 of 7: the retry answers 409 'Function already exist' instead of the capacity-provider 404 (cascade of cause 5).
AWS: the same 404 "Capacity provider not found: <arn>. Check that the ARN is correct and the capacity provider exists in this Region." -- the function was never created, so the second attempt fails the same way.
Emulator: 409 ResourceConflictException "Function already exist: <function-name>".
Why: a client retrying is told the name is taken rather than that its capacity-provider reference is wrong, so it renames the function and still cannot make the call work.
Fix: follows from cause 5.
Traces: lambda-managed-instances-per-environment-concurrency-range#task#5.

Cause 7 of 7: GetFunctionConfiguration answers 200 for a function AWS never created (cascade of cause 5).
AWS: 404 with $.Type 'User' and "Function not found: <function-arn>".
Emulator: 200 with the function's configuration.
Why: the not-found path is unreachable, so a client cannot detect that its create was invalid.
Fix: follows from cause 5.
Traces: lambda-managed-instances-per-environment-concurrency-range#task#6.

## Evidence
Cause 1 (lambda-runtime-version-arn-pattern#task#6, PutRuntimeManagementConfig): status expected 400, got 200; $.message missing (expected 'Invalid runtime version ARN (arn:aws:lambda:us-west-2:000000000000:runtime/python3.12/version/1). Check the runtime version ARN and retry the request.'); x-amzn-errortype missing.

Cause 2 (#task#7, GetRuntimeManagementConfig): status 200==200; $.RuntimeVersionArn type_mismatch (expected None, got 'arn:aws:lambda:us-west-2:000000000000:runtime/python3.12/version/1'); $.UpdateRuntimeOn expected 'Auto', got 'Manual'.

Cause 3 (#task#8, PutRuntimeManagementConfig): status expected 200, got 409; $.FunctionArn missing (expected 'arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-rtarn-d48da732'); $.RuntimeVersionArn missing (expected 'arn:aws:lambda:us-west-2::runtime:42f2b28d8258c41a63374ac4365007738900f66a9b62a7eb1a2041a2e091d41b'); $.UpdateRuntimeOn missing (expected 'Manual').

Cause 4 (#task#9, GetRuntimeManagementConfig): status 200==200; $.RuntimeVersionArn expected 'arn:aws:lambda:us-west-2::runtime:42f2b28d8258c41a63374ac4365007738900f66a9b62a7eb1a2041a2e091d41b', got 'arn:aws:lambda:us-west-2:000000000000:runtime/python3.12/version/1'. (The expected value shows AWS's runtime-version ARN form: no account id, 'runtime:<digest>'.)

Cause 5 (lambda-managed-instances-per-environment-concurrency-range#task#4, CreateFunction): status expected 404, got 201; $.Message missing (expected 'Capacity provider not found: arn:aws:lambda:us-west-2:000000000000:capacity-provider:sim2real-probe-lambda-absent-cp-01484ecd. Check that the ARN is correct and the capacity provider exists in this Region.'); $.Type missing (expected 'User').

Cause 6 (#task#5, CreateFunction): status expected 404, got 409; $.Message expected the same capacity-provider-not-found sentence, got 'Function already exist: sim2real-probe-lambda-lmi-fn-72f8b6d0'; x-amzn-errortype got 'ResourceConflictException'.

Cause 7 (#task#6, GetFunctionConfiguration): status expected 404, got 200; $.Message missing (expected 'Function not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-lmi-fn-72f8b6d0'); $.Type missing (expected 'User').

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-4: replay fixture lambda-runtime-version-arn-pattern. Step task#6 sends PutRuntimeManagementConfig with RuntimeVersionArn='arn:aws:lambda:us-west-2:000000000000:runtime/python3.12/version/1' and UpdateRuntimeOn='Manual'; it returns 200. Step task#7 reads the pin back; step task#8's legal Put (digest-form ARN) returns 409; step task#9's read still shows the bad ARN.
3. Causes 5-7: replay fixture lambda-managed-instances-per-environment-concurrency-range. Step task#4 sends CreateFunction referencing capacity provider 'sim2real-probe-lambda-absent-cp-01484ecd', which was never created; it returns 201. Step task#5 repeats it and gets 409; step task#6 (GetFunctionConfiguration) returns 200.
