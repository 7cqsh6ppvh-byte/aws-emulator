Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.conc-distributed-map-child-executions-listed-and-describable-per-item
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.conc-distributed-map-child-executions-listed-and-describable-per-item|run#20|AssertionError|assert child_sms == {map_run["stateMachineArn"]}, (
Issue-Commit: 02be1353d2cab283097da1ef6b7b14a57899a411

# stepfunctions: ListMapRuns' MapRunListItem.stateMachineArn and the ARN a Distributed Map's child workflow executions actually run under ($$.StateMachine.Id) are two different strings for the same Map Run

> _Note: this issue was identified against the code base at commit `02be1353d2cab283097da1ef6b7b14a57899a411`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListMapRuns

## Description
One net-new root cause under the suite's `### stepfunctions` heading, not owned by any open issue's replay key.

Cause 1 of 1: for a DISTRIBUTED Map state that declares no `Label`, the ARN `ListMapRuns` reports as the executed state machine and the ARN the Map Run's own child workflow executions observe as their state machine do not agree. Failing check: stepfunctions.conc-distributed-map-child-executions-listed-and-describable-per-item.

AWS: Smithy (com.amazonaws.sfn#MapRunListItem) models `stateMachineArn` as a required `Arn` (@length 1..256), documented "The Amazon Resource Name (ARN) of the executed state machine", alongside the required `executionArn` ("the execution from which the Map Run was started") and `mapRunArn`. Whatever ARN that member names, it is the SAME state machine the Map Run's children run on: on AWS the value a child workflow execution reads from the context object as `$$.StateMachine.Id` for every item of a Map Run equals the `stateMachineArn` `ListMapRuns` reports for that Map Run, and the check's requirement is exactly that equality (it compares the set of `$$.StateMachine.Id` values the 8 children wrote to DynamoDB against the single `stateMachineArn` of the one listed Map Run). The sibling check stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history — currently PASSING — records that for a Map state declaring `Label`, the listed `stateMachineArn` ends `:stateMachine:<parentMachineName>/<Label>`, i.e. the labeled child-workflow ARN. Taking both recordings together, the one agreeing value is the labeled child-workflow ARN `<parent state machine ARN>/<label>`, and a child workflow execution must observe that same labeled ARN as `$$.StateMachine.Id`. The call returns 200, so no status or error code is in question. Hypothesis: for a Map state that declares no `Label`, AWS's auto-generated label is derived from the Map state itself (its state name), not from the Map Run's per-run id; the recordings do not state the generated form, so the requirement asserted here is only the agreement of the two ARNs, and the label must at minimum be a property of the Map STATE (stable across Map Runs of that state) and not of a single run.

Emulator: the two sides are built from different identities, so they can never be joined. `ListMapRuns` returns `arn:aws:states:<region>:<account>:stateMachine:<parentMachineName>/<label>` where, for a Map state with no `Label`, `<label>` is a generated 36-character UUID (services/service-com-amazonaws-sfn-awsstepfunctions/src/state/map_run_identity.rs, `map_state_label`, emits `Uuid::new_v3(nil, "<machineName>/<stateName>")` when `declared` is `None`), while every child workflow execution of that same Map Run reports the BARE parent state machine ARN `arn:aws:states:<region>:<account>:stateMachine:<parentMachineName>` as `$$.StateMachine.Id`. The replay shows the listing naming `...:stateMachine:<name>/<uuid>` while all 8 children recorded `...:stateMachine:<name>`. Everything else in the check agreed: 8 distinct child executions from ListExecutions(mapRunArn), all SUCCEEDED, each child's `$$.Execution.Id` present in that listing, each child's DescribeExecution naming the right `mapRunArn`, child inputs/outputs correct, and no child leaking into ListExecutions(stateMachineArn=parent).

Why: that ARN is the only field tying a Map Run to the workflow its items ran on. A client that correlates `ListMapRuns` output with its children — pairing it with `ListExecutions`/`DescribeExecution`, with `DescribeStateMachine` on the labeled ARN, with a metric/tag lookup, or simply with the `$$.StateMachine.Id` its own item workers record — gets no match for ANY Map Run, because the two strings differ by a whole segment. With the generated label minted per unlabeled Map state the mismatch is also invisible to inspection: the suffix looks like a legitimate label, so a client cannot tell which of the two values is the joinable one.

Fix: the two producers must emit one string. In the Step Functions service, the `ListMapRuns` handler's construction of `MapRunListItem.stateMachineArn` (services/service-com-amazonaws-sfn-awsstepfunctions/src/ops/list_map_runs.rs, lines 218-231, which calls `crate::state::map_run_identity::labeled_state_machine_arn`) and the context-object builder that sets `$$.StateMachine.Id` for a Distributed Map's child workflow executions in the execution engine (together with `DescribeExecution(child).stateMachineArn`, which must carry the same value) must agree; since the sibling labeled-Map check pins the listing to the labeled form, the child side is the one to change. The label itself belongs to the Map STATE (map_run_identity::map_state_label), so a state declaring no `Label` must not be identified by anything derived per Map Run.

Related issues, neither of which covers this: 20261125T135609Z-stepfunctions-listmapruns-reports-a-synthesized-child-state-machine.md is marked FIXED and carries this very check id and this very assertion as its replay key — it decided the conflict the other way (make `ListMapRuns` report the plain parent ARN); the check fails again with the identical assertion, so that resolution did not hold and, as recorded, would re-break the now-passing labeled-Map sibling check. The OPEN issue 20261130T143800Z-stepfunctions-4-causes-listmapruns-reports-the-parent-state.md, Cause 1, requires the listing to carry the labeled form from the sibling check and says nothing about the child executions' `$$.StateMachine.Id`; it does not own this check's replay key. Both should be closed together with this one so the listing and the children are made to name the same ARN exactly once.

Traces: stepfunctions.conc-distributed-map-child-executions-listed-and-describable-per-item (a DISTRIBUTED Map, ExecutionType STANDARD, over 8 items; each child writes `$$.Execution.Id` and `$$.StateMachine.Id` to DynamoDB via arn:aws:states:::dynamodb:updateItem).

## Evidence
Failing check stepfunctions.conc-distributed-map-child-executions-listed-and-describable-per-item [mismatch]:

  check_stepfunctions_conc_distributed_map_child_executions_listed_and_describable_per_item.py, line 95, in run:
    assert child_sms == {map_run["stateMachineArn"]}
  AssertionError: the children ran under state machines
    ['arn:aws:states:us-west-2:000000000000:stateMachine:sim2real-behav-dmap-0679d7bb58e8'];
    ListMapRuns names
    'arn:aws:states:us-west-2:000000000000:stateMachine:sim2real-behav-dmap-0679d7bb58e8/7045651d-df18-37a6-8026-f3610deaddff'

Expected (AWS): the set of `$$.StateMachine.Id` values the Map Run's child workflow executions record and `ListMapRuns(executionArn=<parent>).mapRuns[0].stateMachineArn` are the SAME single ARN. Per the passing sibling recording stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history, that ARN has the labeled child-workflow form `arn:<partition>:states:<region>:<account>:stateMachine:<parentMachineName>/<label>`.
Actual (emulator): `ListMapRuns` answers the labeled form with a per-state generated UUID label, while the children all answer the bare `...:stateMachine:<parentMachineName>` — two strings for one Map Run.

HTTP 200 on both sides; no error code or message is involved. The machine name `sim2real-behav-dmap-0679d7bb58e8`, the account `000000000000`, the region and the label UUID `7045651d-df18-37a6-8026-f3610deaddff` are per-run values; the requirement is the equality of the two ARNs and the labeled ARN's shape.

All other assertions of the check passed: ListExecutions(mapRunArn) returned 8 distinct children, all SUCCEEDED; every child's recorded `$$.Execution.Id` appears in that listing; DescribeExecution on each child names the Map Run's `mapRunArn`; child (input, output) pairs matched {id, v, run} -> {id, twice}; ListExecutions(stateMachineArn=<parent>) held the parent execution and none of the children.

Source of the two identities:
  services/service-com-amazonaws-sfn-awsstepfunctions/src/ops/list_map_runs.rs:218-231 — state_machine_arn: crate::state::map_run_identity::labeled_state_machine_arn(&map_run.state_machine_arn, &map_run.label)
  services/service-com-amazonaws-sfn-awsstepfunctions/src/state/map_run_identity.rs:77-100 — map_state_label() generates a v3 UUID label for a Map state declaring no `Label`; labeled_state_machine_arn() appends it after '/'.
The child side never applies that helper: the child executions expose the parent state machine ARN unchanged.

## Steps to Reproduce
1. Create a DynamoDB table (PAY_PER_REQUEST, hash key `pk` S) and an IAM role Step Functions can assume with dynamodb:UpdateItem on that table and states:StartExecution/DescribeExecution/StopExecution.
2. CreateStateMachine (type STANDARD) with a single `Map` state named "Fan" that declares NO `Label`, with "MaxConcurrency": 8, "ItemsPath": "$.items", an ItemSelector copying id/v/run, and an ItemProcessor whose ProcessorConfig is {"Mode": "DISTRIBUTED", "ExecutionType": "STANDARD"}; inside the processor, a Task on arn:aws:states:::dynamodb:updateItem that writes `$$.Execution.Id` and `$$.StateMachine.Id` for the item, then a Pass state.
3. StartExecution with input {"run": "<tag>", "items": [8 items]} and poll DescribeExecution to SUCCEEDED.
4. ListMapRuns(executionArn=<parent execution ARN>) and read mapRuns[0].stateMachineArn.
5. Scan the table for this run's rows and read the `$$.StateMachine.Id` each child wrote.
6. Observe the two differ: the listing carries a trailing '/<generated-uuid>' segment, the children carry the bare parent state machine ARN. On AWS the two are the identical ARN (and, per the labeled-Map recording, that ARN is the '<parent>/<label>' child-workflow form).

Or replay the check id in trace_ids.
