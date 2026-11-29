Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.deep-sfn-2-sfn-jsonata-states-context-execution-name-and-entered-time stepfunctions.jsonata-millis-is-one-instant-per-expression-inside-the-execution stepfunctions.sm-version-publish-list-delete stepfunctions.distributed-map-stopped-parent-leaves-unstarted-items-pending
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.deep-sfn-2-sfn-jsonata-states-context-execution-name-and-entered-time|run#16|AssertionError|assert _ms(first) == _ms(entered["First"]) and _ms(second) == _ms(entered["Second"]), (
Issue-Key: stepfunctions.jsonata-millis-is-one-instant-per-expression-inside-the-execution|run#18|AssertionError|assert entered <= at <= next_entered, (
Issue-Key: stepfunctions.sm-version-publish-list-delete|run#23|AssertionError|assert start_error.get("Message") == expected_start, (
Issue-Key: stepfunctions.distributed-map-stopped-parent-leaves-unstarted-items-pending|_wait_for#13|Timeout|value = read()
Issue-Commit: b2c06221baeea329a8aa8b4ef8e97f1a385dd9ae

# stepfunctions: 3 net-new causes — $states.context.State.EnteredTime is frozen at execution start, StartExecution's version-ARN not-found wording, and a stopped distributed Map never settles

> _Note: this issue was identified against the code base at commit `b2c06221baeea329a8aa8b4ef8e97f1a385dd9ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
Three net-new root causes in the Step Functions execution engine and in StartExecution's not-found branch. None is marked OWNED/ALREADY FILED by the replay report, and no open issue carries their replay keys.

Cause 1 of 3: the context object's State.EnteredTime is stamped once at execution start and never re-stamped when a state is entered.
AWS: the sfn Smithy model declares no shape for the context object, so its content is recorded behavior only; AWS documents $$.State.EnteredTime / $states.context.State.EnteredTime as the time THAT state was entered, rendered ISO-8601 with a trailing Z. The recordings require, for a machine of Pass -> Wait(1s) -> Pass, that each state's State.EnteredTime equals that state's own *StateEntered history-event timestamp (the two PassStateEntered events are ~1 s apart), that $toMillis of the second minus the first is >= 1000, and that an instant taken inside a state ($millis()) is not earlier than that state's EnteredTime and not later than the next state's.
Emulator: every state reports the SAME EnteredTime, equal to the execution's first state entry. In the JSONata context check the two Pass states both reported '2026-11-29T11:29:59.089Z' while the history recorded PassStateEntered at 11:29:59.089 and 11:30:00.090. In the $millis() check the Clock state and the following After state both reported 1795952081036 while $millis() evaluated inside Clock was 1795952082038 — 1002 ms LATER than the state's own claimed entry, i.e. the value is the pre-Wait execution-start instant. State.Name is projected correctly per state, so only the EnteredTime field is stale.
Why: any workflow that derives a per-state elapsed time, deadline, or timestamp from State.EnteredTime gets the execution-start instant for every state — differences between states come out as 0, deadlines computed from it are shifted by the whole preceding execution, and timestamps written downstream are wrong. The value also contradicts the execution history the same emulator serves.
Fix: the execution engine's context-object construction — the State object must be rebuilt at each state entry and EnteredTime stamped with that entry's instant, the same instant recorded in the corresponding *StateEntered history event, rather than with the execution's start time.
Traces: stepfunctions.deep-sfn-2-sfn-jsonata-states-context-execution-name-and-entered-time, stepfunctions.jsonata-millis-is-one-instant-per-expression-inside-the-execution.

Cause 2 of 3: StartExecution against a deleted state-machine VERSION ARN refuses with the unqualified state-machine wording.
AWS: Smithy (sfn): StartExecution declares error StateMachineDoesNotExist (client, HTTP 400) whose only member is a free-form message, so the text is recorded behavior only. Recorded: when the requested ARN is version-qualified (arn:<partition>:states:<region>:<account>:stateMachine:<name>:<version>) the message is "State Machine Version Does Not Exist: '<arn>'" — fixed text "State Machine Version Does Not Exist: " followed by the ARN from the request in single quotes; an unqualified state-machine ARN yields "State Machine Does Not Exist: '<arn>'".
Emulator: after DeleteStateMachineVersion, StartExecution on the dead version ARN answers the right code (StateMachineDoesNotExist, 400) but the message "State Machine Does Not Exist: '<version arn>'" — the unqualified wording with a version ARN inside it. The same check shows DescribeStateMachine on that very ARN already answering the version wording, so the divergence is confined to StartExecution's not-found branch.
Why: the error code is identical for both conditions, so a client can only tell "the state machine is gone" from "this version is gone" by the message; version/alias cleanup and rollback logic keys off the wrong condition.
Fix: StartExecution's state-machine resolution not-found branch in the Step Functions service — select the version wording when the requested ARN is version-qualified, as DescribeStateMachine already does. Related but distinct: open issue 20261129T054559Z-cloudformation-stepfunctions-2-net-new-causes-on-cloudformation-provisioned-step covers this wording for DescribeStateMachine only, not for StartExecution.
Traces: stepfunctions.sm-version-publish-list-delete.

Cause 3 of 3: a DISTRIBUTED Map lifecycle (control run, then stop of the parent mid-run) does not progress at AWS's pace — the check exhausts its whole time budget before any assertion is reached.
AWS: recorded behavior only. The recording runs one state machine with a single DISTRIBUTED Map (MaxConcurrency 1, four items) twice inside the check's 60-second budget: with hold=0 the control execution reaches SUCCEEDED and DescribeMapRun reports succeeded=4, pending=0, aborted=0; with hold=600 one child runs, StopExecution on the parent lands it ABORTED, and the Map Run settles ABORTED with itemCounts pending=3, running=0, aborted=1.
Emulator: the check never reaches its assertions at all — it ends with 'Check timed out after 60.0s', so neither the control Map Run's counts nor the stopped run's pending/aborted bookkeeping is served inside the window AWS answers in.
Why: a client that starts a distributed Map and then polls ListMapRuns/DescribeMapRun after StopExecution waits far longer than on AWS for a terminal Map Run, and cleanup paths that block on a terminal map run never return.
Fix: the distributed-Map run lifecycle in the Step Functions execution engine — child-execution scheduling and the propagation of a parent StopExecution into Map Run status and item counts. Same engine area as (but a different trigger from) open issue 20261118T223438Z-stepfunctions-a-distributed-map-with-an-s3-csv.
Traces: stepfunctions.distributed-map-stopped-parent-leaves-unstarted-items-pending.

## Evidence
Cause 1 — stepfunctions.deep-sfn-2-sfn-jsonata-states-context-execution-name-and-entered-time: AssertionError: State.EnteredTime '2026-11-29T11:29:59.089Z'/'2026-11-29T11:29:59.089Z' disagrees with the history's PassStateEntered timestamps datetime(2026,11,29,11,29,59,89000)/datetime(2026,11,29,11,30,0,90000) — the two Pass states, separated by a Wait of 1 s, report one and the same EnteredTime. stepfunctions.jsonata-millis-is-one-instant-per-expression-inside-the-execution: AssertionError: $millis() 1795952082038 must lie between its state's EnteredTime 1795952081036 and the next state's EnteredTime 1795952081036 — the state's EnteredTime equals the following state's and precedes the instant taken inside it by 1002 ms.

Cause 2 — stepfunctions.sm-version-publish-list-delete: AssertionError: expected "State Machine Version Does Not Exist: 'arn:aws:states:<region>:<account>:stateMachine:<name>:1'", got "State Machine Does Not Exist: 'arn:aws:states:<region>:<account>:stateMachine:<name>:1'" (StartExecution; Error.Code was StateMachineDoesNotExist as expected, and DescribeStateMachine on the same ARN had already produced the version wording).

Cause 3 — stepfunctions.distributed-map-stopped-parent-leaves-unstarted-items-pending: 'Check timed out after 60.0s'; no DescribeMapRun assertion was reached.

## Steps to Reproduce
Cause 1: CreateStateMachine with QueryLanguage JSONata and states First(Pass, Output includes "{% $states.context.State.EnteredTime %}") -> Hold(Wait, Seconds 1) -> Second(Pass, Output includes $states.context.State.EnteredTime). StartExecution, then compare the two EnteredTime values in the output against the two PassStateEntered timestamps from GetExecutionHistory; they must differ by >= 1000 ms. Equivalent with an intrinsic/JSONpath machine reading $$.State.EnteredTime.
Cause 2: CreateStateMachine, PublishStateMachineVersion (v1), UpdateStateMachine, PublishStateMachineVersion (v2), DeleteStateMachineVersion(v1), then StartExecution(stateMachineArn=<v1 arn>, input="{}") and read Error.Message — it must be "State Machine Version Does Not Exist: '<v1 arn>'".
Cause 3: CreateStateMachine with one Map state, ProcessorConfig {Mode: DISTRIBUTED, ExecutionType: STANDARD}, MaxConcurrency 1, four items, child Wait with SecondsPath. Run it once with hold=0 and read DescribeMapRun item counts; then start it with hold=600, wait for one running item, StopExecution on the parent, and poll DescribeMapRun for a terminal status with running=0.
