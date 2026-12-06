Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected|run#10|AssertionError|assert bad["status"] == "FAILED", (
Issue-Key: stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected|run#10|AssertionError|assert bad["status"] == "FAILED", (
Issue-Commit: e5826cf155cce54075e9f8f2a0455c01d62c0c6d

# stepfunctions: States.DataLimitExceeded raised inside an inline Map iteration is caught by the Map's Catch, so the execution SUCCEEDS instead of failing uncatchably

> _Note: this issue was identified against the code base at commit `e5826cf155cce54075e9f8f2a0455c01d62c0c6d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
One net-new root cause in the Step Functions interpreter, reached through StartExecution.

Cause 1 of 1: a payload-quota violation produced by a state INSIDE an inline Map's ItemProcessor is routed to the Map state's Catch instead of terminating the execution. The emulator does detect the quota here (it builds the correct States.DataLimitExceeded error object), but then treats it as an ordinary, catchable state error.
Failing check ids: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected, stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected.

AWS: the maximum input or output data size for a task, state or execution is a fixed, non-adjustable 262,144 UTF-8 bytes (https://docs.aws.amazon.com/step-functions/latest/dg/service-quotas.html), and that limit is reflected in the model: Smithy DescribeExecution.input/output target SensitiveData with @length max 262144, error targets SensitiveError (max 256) and cause targets SensitiveCause (max 32768). When an iteration state's output (via ResultPath) or its resolved Parameters/state input crosses that quota, Step Functions ends the whole execution: DescribeExecution returns status FAILED, error "States.DataLimitExceeded" and a cause of the form "The state/task '<StateName>' returned a result with a size exceeding the maximum number of bytes service limit." — fixed text apart from <StateName>, which is the name of the iteration state from the definition. Per https://docs.aws.amazon.com/step-functions/latest/dg/concepts-error-handling.html this data-limit failure is NOT interceptable by a Catch on the enclosing Map, even one whose ErrorEquals names States.DataLimitExceeded: recorded behavior shows the execution history ending ExecutionFailed immediately after the iteration state's StateEntered event (last two event types PassStateEntered then ExecutionFailed), the states entered being exactly the Map plus its iteration state per item, no catch-handler state and no Map Next state entered, and none of MapIterationFailed / MapStateFailed / MapStateExited written.
Emulator: both executions end status "SUCCEEDED" with output '{"handled":{"Error":"States.DataLimitExceeded","Cause":"The state/task \'Fill\' returned a result with a size exceeding the maximum number of bytes service limit."}}' — i.e. the Map's catcher on States.DataLimitExceeded fired, $states.errorOutput was assigned and the handler state ran. Expected status FAILED with error States.DataLimitExceeded and no catcher taken. (The error code and cause TEXT the emulator produces are right; 'Fill' is this check's iteration-state name filling the template, and the padded item strings just above and below 262,144 bytes are the checks' way of crossing the quota, not part of the rule.) The under-quota control execution of the same machine succeeds correctly, so only the catchability/termination path diverges.
Why: a client relying on AWS's behavior sees an oversized payload as a handled, SUCCEEDED execution whose output is its own error object. Downstream consumers read a success, the compensation path that AWS would force (execution failure, ExecutionFailed history event, failed-execution alarms/EventBridge notifications) never runs, and a Map's generic error handling silently swallows a quota breach that AWS deliberately makes uncatchable.
Fix: the interpreter's error-classification/propagation for states inside a Map ItemProcessor — classify States.DataLimitExceeded (from state output assembly and from Parameters/state-input resolution) as a non-catchable execution-terminating failure that bypasses the iteration's and the Map state's Catch and Retry, fail the execution with that error and cause, and write ExecutionFailed directly after the failing state's StateEntered event without MapIterationFailed/MapStateFailed/MapStateExited. Related but distinct: open issue 20261202T134007Z-stepfunctions-4-net-new-causes-the-256-kib.md Cause 1 reports the quota never being ENFORCED on Parallel/state output; here it is enforced but made catchable inside a Map, so neither issue covers the other.
Traces: stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected (iteration output via ResultPath), stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected (iteration Parameters).

## Evidence
Check stepfunctions.map-iteration-output-over-payload-quota-escapes-sole-named-catcher-rejected:
AssertionError: an iteration whose output passes the quota must fail the execution despite the Map's named catcher, got 'SUCCEEDED' output='{"handled":{"Error":"States.DataLimitExceeded","Cause":"The state/task \'Fill\' returned a result with a size exceeding the maximum number of bytes service limit."}}'

Check stepfunctions.map-iteration-parameters-over-payload-quota-escape-named-data-limit-catch-rejected:
AssertionError: an iteration whose Parameters pass the quota must fail the execution despite the Map's named catcher, got 'SUCCEEDED' output='{"handled":{"Error":"States.DataLimitExceeded","Cause":"The state/task \'Fill\' returned a result with a size exceeding the maximum number of bytes service limit."}}'

Expected (both checks): DescribeExecution status FAILED, error "States.DataLimitExceeded", cause naming the iteration state ("The state/task '<iteration state>' returned a result with a size exceeding the maximum number of bytes service limit."); GetExecutionHistory stateEntered names exactly [<Map state>, <iteration state>, <iteration state>] with no catch-handler and no Next state; last event type ExecutionFailed, preceded by the iteration state's PassStateEntered; none of MapIterationFailed, MapStateFailed, MapStateExited present.
Actual: status SUCCEEDED, no error/cause on the execution, output is the Map catcher's Output object holding the error.
The same machine's under-quota execution returns SUCCEEDED with output {"count": 2, "total": <sum of the two iteration string lengths>} and leaves the Map through its Next, which already matches AWS; the per-run state-machine/role names and the exact padded string lengths are not part of the requirement.

## Steps to Reproduce
1. CreateRole with a states.amazonaws.com trust policy (no permissions needed: the machine uses only Map and Pass states).
2. CreateStateMachine (type STANDARD) with a JSONata definition whose StartAt is an inline Map 'Expand' (Items: "{% $states.input.items %}", ProcessorConfig Mode INLINE) containing a single Pass state 'Fill' that doubles its input — either "ResultPath": "$.copy" (output leg) or "Parameters": {"a.$": "$.s", "b.$": "$.s"} (parameters leg) — plus a Catch on the Map with ErrorEquals ["States.DataLimitExceeded"], an Output of {"handled": "{% $states.errorOutput %}"} and Next to a Pass handler, and a Next to another Pass.
3. StartExecution with {"items": [{"s": "y"*16}, {"s": "x"*((262144-4096)/2)}]} — control: AWS and the emulator both end SUCCEEDED with the Map result whole.
4. StartExecution with {"items": [{"s": "y"*16}, {"s": "x"*((262144+4096)/2)}]} so one iteration's doubled payload passes 262,144 bytes.
5. Poll DescribeExecution to a terminal status and read GetExecutionHistory. AWS: FAILED with error States.DataLimitExceeded, history ends ExecutionFailed right after the iteration state's StateEntered, no catcher/Next entered, no MapIterationFailed/MapStateFailed/MapStateExited. Emulator: SUCCEEDED with the catcher's handled output.
