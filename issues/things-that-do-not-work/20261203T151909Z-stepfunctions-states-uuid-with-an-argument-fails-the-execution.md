Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.intrinsic-uuid-ignores-a-supplied-argument stepfunctions.intrinsic-uuid-ignores-arguments-and-returns-fresh-v4-uuids
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.intrinsic-uuid-ignores-a-supplied-argument|run#5|AssertionError|assert desc["status"] == "SUCCEEDED", (
Issue-Key: stepfunctions.intrinsic-uuid-ignores-arguments-and-returns-fresh-v4-uuids|run#12|AssertionError|assert desc["status"] == "SUCCEEDED", (
Issue-Commit: 478637101aada2b661ef78f14ea896baaa2e5505

# States.UUID with an argument fails the execution with States.Runtime "Invalid arguments in States.UUID" instead of ignoring the argument and minting a fresh v4 UUID

> _Note: this issue was identified against the code base at commit `478637101aada2b661ef78f14ea896baaa2e5505`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartExecution

## Description
One net-new root cause in the Step Functions intrinsic-function evaluator.

Cause 1 of 1: the arity check on the States.UUID intrinsic refuses any supplied argument, so a state that calls States.UUID(<anything>) fails the whole execution instead of evaluating.
Failing check ids: stepfunctions.intrinsic-uuid-ignores-a-supplied-argument, stepfunctions.intrinsic-uuid-ignores-arguments-and-returns-fresh-v4-uuids.

AWS: recorded behavior only — States.UUID is a Step Functions Amazon States Language intrinsic, not a modeled API member, so the Smithy model for com.amazonaws.sfn (AWSStepFunctions) says nothing about it; smithy_query on the service surface exposes only CreateStateMachine/StartExecution/DescribeExecution/GetExecutionHistory and their shapes, with the ASL definition carried opaquely as CreateStateMachine.definition (a string). The recordings show that States.UUID accepts a reference-path argument (States.UUID($.seed)) and a string-literal argument (States.UUID('abc'), States.UUID('unused')) exactly as it accepts the bare form States.UUID(): the state evaluates, the execution reaches SUCCEEDED, the state machine continues to its Next state, and each evaluation yields a freshly minted RFC 4122 version-4 UUID — lowercase, matching ^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$ — that is NOT derived from the argument. Two executions over the same input therefore produce all-distinct values across every call site, and the argument is simply discarded.

Emulator: the argumented forms are rejected at evaluation time. The execution ends status FAILED with error 'States.Runtime' and cause "An error occurred while executing the state '<stateName>' (entered at the event id #<eventId>). There was an error while evaluating the intrinsic function: <intrinsic invocation as written>. Invalid arguments in <intrinsic name>". In the replays this surfaced as cause "...the state 'Mint' (entered at the event id #2). There was an error while evaluating the intrinsic function: States.UUID($.seed). Invalid arguments in States.UUID" and "...States.UUID('unused'). Invalid arguments in States.UUID". Of that cause string the fixed text is "An error occurred while executing the state '", "' (entered at the event id #", "). There was an error while evaluating the intrinsic function: " and "Invalid arguments in "; the state name ('Mint'), the event id (#2), the intrinsic invocation text (States.UUID($.seed), States.UUID('unused')) and the intrinsic name are values taken from the request's definition and the emulator's own execution history — they are not part of the requirement. The requirement is that no error is produced at all for this input: the state must evaluate and the execution must reach SUCCEEDED. Because the Pass state's Parameters block evaluates the bare, path-argument and literal-argument forms together, the first argumented form aborts the state and the downstream state is never entered (states entered was just the failing state, not ['Mint','After']), and DescribeExecution returns no output.

Why: a client that uses States.UUID with a throwaway argument — a very common pattern for forcing a fresh value per item or for carrying a comment through the call — gets a hard States.Runtime execution failure where AWS runs the workflow to completion. The divergence is not a cosmetic message difference: the terminal status flips from SUCCEEDED to FAILED, the execution output disappears, and every state after the one holding the intrinsic is skipped, so orchestration that works in production dead-ends against the emulator and any catcher/retrier wiring is exercised on an error AWS never raises.

Fix: the intrinsic-function evaluator in the Step Functions state-machine execution engine — specifically the arity/argument validation for States.UUID. States.UUID must accept zero or more arguments, evaluate (and then discard) any supplied reference path or literal without raising, and return a newly generated version-4 UUID per invocation, independent of the argument value, so repeated evaluations on identical input never collide. The accompanying "Invalid arguments in States.UUID" States.Runtime refusal must be removed for this intrinsic; nothing about the surrounding state's Parameters evaluation, its Next transition or the execution-history event ordering should change.

Traces: stepfunctions.intrinsic-uuid-ignores-a-supplied-argument (States.UUID($.seed) with input {"seed": 7}; also exercises States.UUID() and States.UUID('abc') in the same Parameters block) and stepfunctions.intrinsic-uuid-ignores-arguments-and-returns-fresh-v4-uuids (States.UUID('unused')).

## Evidence
Check stepfunctions.intrinsic-uuid-ignores-a-supplied-argument:
  assert desc["status"] == "SUCCEEDED"
  AssertionError: every States.UUID form must evaluate, got 'FAILED' error='States.Runtime' cause="An error occurred while executing the state 'Mint' (entered at the event id #2). There was an error while evaluating the intrinsic function: States.UUID($.seed). Invalid arguments in States.UUID"

Check stepfunctions.intrinsic-uuid-ignores-arguments-and-returns-fresh-v4-uuids:
  assert desc["status"] == "SUCCEEDED"
  AssertionError: execution ended 'FAILED': 'States.Runtime' "An error occurred while executing the state 'Mint' (entered at the event id #2). There was an error while evaluating the intrinsic function: States.UUID('unused'). Invalid arguments in States.UUID"

Expected (AWS, from the recordings):
  - DescribeExecution status == SUCCEEDED, no error/cause members.
  - States entered == ['Mint', 'After'] (the state holding the intrinsic completes and transitions).
  - Output keys == {bare, pathArg, literalArg}, every value a lowercase v4 UUID matching ^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$.
  - All 6 evaluations across two executions on the same input {"seed": 7} are distinct — the argument is ignored, never used as a seed.

Actual (emulator):
  - status FAILED, error 'States.Runtime', cause "...There was an error while evaluating the intrinsic function: States.UUID(<arg>). Invalid arguments in States.UUID".
  - The downstream state is never entered and no output member is returned.
  - The bare form States.UUID() is accepted; only the argumented forms are refused, which locates the defect in the intrinsic's argument-arity check rather than in UUID generation.

## Steps to Reproduce
1. CreateRole with a trust policy allowing states.amazonaws.com to sts:AssumeRole; capture its ARN.
2. CreateStateMachine (STANDARD) with roleArn set to that role and definition:
   {"StartAt":"Mint","States":{"Mint":{"Type":"Pass","Parameters":{"bare.$":"States.UUID()","pathArg.$":"States.UUID($.seed)","literalArg.$":"States.UUID('abc')"},"Next":"After"},"After":{"Type":"Pass","End":true}}}
3. StartExecution with input {"seed": 7}.
4. Poll DescribeExecution to a terminal status.
   Observed: status FAILED, error 'States.Runtime', cause ending "...There was an error while evaluating the intrinsic function: States.UUID($.seed). Invalid arguments in States.UUID".
   Expected: status SUCCEEDED with output whose bare/pathArg/literalArg members are each a distinct lowercase v4 UUID.
5. GetExecutionHistory for the execution and collect stateEnteredEventDetails.name.
   Observed: only 'Mint'. Expected: ['Mint','After'].
6. Repeat steps 3-5 with the same input and confirm all six UUID values across the two executions are distinct (the argument must not seed the value).
7. The single-literal variant reproduces the same way: a definition whose Parameters contain only "v.$":"States.UUID('unused')" fails with the same States.Runtime refusal.
