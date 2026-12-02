Issue-Source: fixer-followup
Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: omics.cancel-run-on-completed-run-leaves-it-completed
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Commit: 38149a344af543dc8776e09827baf7d5f58ac5a1

# omics: no run can reach COMPLETED, because nothing executes a workflow — needs an in-process workflow execution, not a status flip

> _Note: this issue was filed by the fixer of `20261127T141502Z-omics-7-net-new-root-causes-read-set.md`, whose Cause 7 it carries forward unfixed. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartRun

## Description
Cause 1 of 1: every run this emulator records ends in the modelled `FAILED`, so the modelled `COMPLETED` is unreachable and no client behaviour that keys off a successful run is observable.

AWS: a run of a workflow the service can carry out progresses `PENDING` -> `STARTING` -> `RUNNING` -> `COMPLETED` (Smithy: `GetRun.status` -> `RunStatus` = PENDING | STARTING | RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED). A completed run has delivered its outputs under the run's output location, and its tasks are readable through `ListRunTasks` / `GetRunTask`. The recorded behaviour of a WDL workflow with no task calls, whose only output is a literal, is `COMPLETED`.

Emulator: `crate::state::RUN_STATUS_SEQUENCE` is `["PENDING", "STARTING", "RUNNING", "FAILED"]` and `Run::settle` stamps `RUN_NOT_EXECUTED_FAILURE_REASON` / `RUN_NOT_EXECUTED_STATUS_MESSAGE` on the terminal step, because no workflow engine runs: nothing is written under `runOutputUri`, `ListRunTasks` and `GetRunTask` are still scaffolded 501s, and `GetRun` reports no `engineVersion`, `logLocation` or `resourceDigests`.

Why: a caller cannot distinguish "my workflow failed" from "this emulator fails every run". A run-completion poller, a waiter that treats `FAILED` as fatal, and anything asserting the success path of a workflow all fail against the emulator.

Fix (what this needs, and what it must NOT be): flipping `RUN_STATUS_SEQUENCE`'s last entry to `COMPLETED` was tried in the fix of the parent issue and was correctly rejected at review as an outcome no engine produced — a run reported complete whose outputs were never written and whose tasks the emulator never created. Closing this needs the capability underneath, so that `COMPLETED` is backed:
1. keep the workflow definition the create carried (today `CreateWorkflow`/`CreateWorkflowVersion` only digest `definitionZip` through `crate::state::definition_digest` and store nothing of its content), so a run has a definition to act on;
2. run the definition in-process through a maintained engine or parser crate, bounded by a wall-clock timeout, a step budget and an output cap, and materialise what a completed run claims — the run's output objects at `runOutputUri`, and the run's tasks for `ListRunTasks` / `GetRunTask` to serve;
3. derive the run's terminal status from that: `COMPLETED` for a run whose work was carried out in full, and the modelled failure status with a reason naming what was not, for a workflow whose work this emulator cannot carry out.
A run whose outputs and tasks are not materialised must keep ending in the modelled failure status that says why. If no maintained crate can run the engines this API models (WDL, Nextflow, CWL) in-process, this is a platform blocker and should be closed as one rather than answered with a status flip.

Traces: `omics.cancel-run-on-completed-run-leaves-it-completed` ("the task-free run ended 'FAILED', expected COMPLETED"). Emulator source: `services/service-com-amazonaws-omics-omics/src/state.rs` (`RUN_STATUS_SEQUENCE`, `RUN_NOT_EXECUTED_FAILURE_REASON`, `RUN_NOT_EXECUTED_STATUS_MESSAGE`, `Run::settle`), `src/ops/start_run.rs` (the record and the first owed transition), `src/ops/list_run_tasks.rs` and `src/ops/get_run_task.rs` (the scaffolded task readers), `src/ops/create_workflow.rs` (the definition that is digested and dropped).

## Evidence
Behavioral suite `simparity-behavioral-aws-v1`, check `omics.cancel-run-on-completed-run-leaves-it-completed`: it polls `GetRun` until a terminal `RunStatus` and requires `COMPLETED`, then requires `CancelRun` on that run to answer HTTP 202 while repeated `GetRun` reads keep reporting `COMPLETED`. Observed: the run ends `FAILED` with `failureReason` "No workflow engine is emulated, so the run never executed."

The parent issue's fix closed its other six causes; this one was left as filed, and the review of that fix (code_reviewer, antipattern "Outcomes no engine produced") named the two acceptable resolutions — an execution that materialises the outputs and tasks, or a platform-blocker close — which is why it is carried forward here rather than reported as fixed.

## Steps to Reproduce
1. Boot the emulator and point an omics client at it.
2. `CreateWorkflow(engine=WDL, definitionZip=<main.wdl with no task calls>)`, poll `GetWorkflow` until `ACTIVE`.
3. `StartRun(workflowId, roleArn, outputUri, requestId, name)` and poll `GetRun` until a terminal `RunStatus`.
4. Observe `FAILED` with the emulator's "no workflow engine" reason where AWS reaches `COMPLETED`; observe also that nothing exists under the run's `runOutputUri` and that `ListRunTasks` answers 501, which is why the status is the honest answer until the execution exists.
