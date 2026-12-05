Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-lifecycle
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-lifecycle
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|CreateRecoveryPlanStep|4xx->2xx|$.__type
Issue-Key: drs|CreateRecoveryPlanStep|4xx->2xx|$.message
Issue-Key: drs|CreateRecoveryPlanStep|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: drs|CreateRecoveryPlanStep|4xx->2xx|status
Issue-Commit: 743fb76da21a302763cfc3f74f31e15ca25f077c

# drs CreateRecoveryPlanStep accepts a SERVER step referencing non-existent source servers instead of refusing with ValidationException

> _Note: this issue was identified against the code base at commit `743fb76da21a302763cfc3f74f31e15ca25f077c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRecoveryPlanStep

## Description
Cause 1 of 1: CreateRecoveryPlanStep does not check that the source servers named in a SERVER step configuration actually exist in the account before creating the step, so a step over unknown source servers is created and returned as success.

AWS: CreateRecoveryPlanStep (Smithy: POST /CreateRecoveryPlanStep, success code 201; input CreateRecoveryPlanStepRequest with required recoveryPlanArn, stepName, configuration: RecoveryPlanStepConfiguration union of serverStepConfiguration/waitStepConfiguration; ServerStepConfiguration.servers required, RecoveryPlanServers @length min 1 max 100, RecoveryPlanServer.serverArn required with pattern ^arn:(?:[0-9a-zA-Z_-]+:){3}([0-9]{12,}):source-server/(s-[0-9a-zA-Z]{17})$). The operation models ValidationException (errorKind client, httpError 400, doc: "The input fails to satisfy the constraints specified by the AWS service"). Per the recorded response, DRS resolves each serverArn in serverStepConfiguration.servers against the account's source servers and, when one or more cannot be resolved, rejects the whole request with HTTP 400 and a ValidationException whose body carries __type 'com.amazon.drs#ValidationException' (copied verbatim from the recording) and the Smithy-modelled x-amzn-errortype header. Message template: the fixed text 'Source servers not found or not accessible: ' followed by the unresolvable source-server id(s) taken from the request's serverArn values (the recorded 's-00000000000000000' is such a request value, not part of the fixed text); the limit/format parts of the rule come from the model, the id list comes from the request and the emulator's source-server state. No step is created.

Emulator: returns HTTP 201 with a success CreateRecoveryPlanStepResponse body. The response carries no $.message, no $.__type and no x-amzn-errortype header, i.e. no error is raised at all and the step is persisted against source servers that do not exist in state.

Why: a client that relies on DRS to validate plan membership gets a recovery plan that looks valid but references servers that cannot be recovered; error-handling paths that catch ValidationException (and surface the unresolvable server ids to the operator) never run, and the discrepancy only surfaces later at execution time or not at all. Code that asserts a 4xx on a bad server reference sees a 201 and proceeds.

Fix: CreateRecoveryPlanStep's handler/validation for the serverStepConfiguration branch — after request-shape validation, resolve every ServerStepConfiguration.servers[].serverArn against the stored source-server state and, if any does not resolve, return ValidationException (400, __type 'com.amazon.drs#ValidationException', x-amzn-errortype header) with the message template above, and do not mutate recovery-plan step state.

Traces: drs-recovery-plan-lifecycle#task#6 (expected 400 ValidationException, got 201).

## Evidence
Fixture drs-recovery-plan-lifecycle, step task#6, operation CreateRecoveryPlanStep.
Expected (recorded AWS response): status 400; $.message = 'Source servers not found or not accessible: s-00000000000000000'; $.__type = 'com.amazon.drs#ValidationException'; header x-amzn-errortype present (shaped, not asserted).
Actual (emulator): status 201; $.message missing; $.__type missing; header x-amzn-errortype missing — a success CreateRecoveryPlanStepResponse was returned.
Divergence key: service=drs|CreateRecoveryPlanStep|status=400->201|keys=$.__type,$.message,$headers.x-amzn-errortype,status
Model support: CreateRecoveryPlanStep errors include ValidationException (client, httpError 400); ServerStepConfiguration.servers is required with RecoveryPlanServer.serverArn constrained to a source-server ARN.

## Steps to Reproduce
1. Replay wire fixture drs-recovery-plan-lifecycle against the emulator.
2. Reach step task#6: POST /CreateRecoveryPlanStep with a valid recoveryPlanArn (from the plan created earlier in the fixture), a stepName, and configuration.serverStepConfiguration.servers containing a source-server ARN whose source-server id does not exist in the account (recorded: s-00000000000000000).
3. Observe the emulator answers 201 with a CreateRecoveryPlanStepResponse body.
4. AWS answers 400 with ValidationException, __type 'com.amazon.drs#ValidationException', the x-amzn-errortype header, and message 'Source servers not found or not accessible: <unresolvable source-server ids from the request>'.
