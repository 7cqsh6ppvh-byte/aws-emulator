Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: omics.cancel-run-on-completed-run-leaves-it-completed
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics.cancel-run-on-completed-run-leaves-it-completed|run#8|AssertionError|assert final == "COMPLETED", f"the task-free run ended {final!r}, expected COMPLETED"
Issue-Commit: 39d235ebd9448d2d9e2142b3c0f554fb28041239

# omics: every StartRun settles FAILED, so the modelled COMPLETED terminal status is unreachable and the whole successful-run surface (CancelRun-on-COMPLETED, DeleteRun, post-delete refusal) is unobservable

> _Note: this issue was identified against the code base at commit `39d235ebd9448d2d9e2142b3c0f554fb28041239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartRun

## Description
Cause 1 of 1: a run started from a workflow the service can carry out never reaches the modelled terminal status COMPLETED — the emulator settles every run in FAILED — so no client behaviour that keys off a successful run can be exercised. Failing check: omics.cancel-run-on-completed-run-leaves-it-completed.

NOTE FOR THE FIXER / DEDUP: the open issue 20261202T153000Z-omics-no-run-can-reach-completed-without-an-execution.md (filed as a fixer-followup carrying Cause 7 of the fixed 20261127T141502Z-omics-7-net-new-root-causes-read-set.md) describes this same root cause and lists the same check id. The suite report did not mark this check as OWNED by it, so it is filed here as a still-failing, un-owned divergence; if that issue is still open when this is picked up, close them together rather than fixing twice.

AWS: Smithy com.amazonaws.omics#RunStatus = PENDING | STARTING | RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED; GetRun.status targets it, and StartRun's own doc says to "Monitor the progress of the run by calling the GetRun API operation". A run of a workflow whose work the service carries out progresses PENDING -> STARTING -> RUNNING -> COMPLETED, its outputs are materialised under the run's outputUri/runOutputUri, and its tasks are readable through ListRunTasks/GetRunTask. Recorded behaviour for the check's input — a WDL workflow with no task calls whose single output is a literal string (so the run needs no container image and does no compute) — is COMPLETED. Downstream of that, the recording has CancelRun on an already-COMPLETED run accepted with HTTP 202 and no status change (three GetRun reads two seconds apart all still COMPLETED), DeleteRun then removing it, and CancelRun on the deleted run refused with ResourceNotFoundException whose message is the fixed sentence "Run <runId> not found" — fixed text "Run " + " not found", with the run id taken from the request. None of those three assertions is reached today, so they are unverified as well as this status.

Emulator: GetRun polls to the terminal status FAILED. The run's record is stamped with the emulator's own non-execution reason (crate::state RUN_STATUS_SEQUENCE ends in FAILED and Run::settle applies RUN_NOT_EXECUTED_FAILURE_REASON / RUN_NOT_EXECUTED_STATUS_MESSAGE, e.g. failureReason "No workflow engine is emulated, so the run never executed."); the handler's own module doc states the progression "ends in the modelled failure status ... never in COMPLETED". Nothing is written under the run's output location and the run's task readers are not served, which is why the status is self-consistent but diverges from AWS.

Why: a caller cannot distinguish "my workflow failed" from "this emulator fails every run". Any completion poller or waiter that treats FAILED as fatal aborts; retry/alarm logic keyed on failureReason fires on every run; and because no run ever becomes COMPLETED, the accepted-but-inert CancelRun on a finished run, DeleteRun of a finished run, and the post-delete ResourceNotFoundException are all unreachable against the emulator.

Fix: the run lifecycle's state and the execution behind it — the StartRun handler's record plus the terminal-status derivation in the service state (RUN_STATUS_SEQUENCE / Run::settle), the workflow definition CreateWorkflow currently digests and drops, and the run's output/task materialisation that GetRun, ListRunTasks and GetRunTask report. A terminal status must be derived from work actually carried out: COMPLETED only for a run whose outputs and tasks were materialised, and the modelled failure status with a reason naming what was not for one this emulator cannot carry out. Hard-coding the last sequence entry to COMPLETED is not the fix — it reports a completion no execution produced, with no outputs at the run's output location and no tasks to read.

Traces: omics.cancel-run-on-completed-run-leaves-it-completed.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check omics.cancel-run-on-completed-run-leaves-it-completed, verdict [mismatch]:

    File "check_omics_cancel_run_on_completed_run_leaves_it_completed.py", line 242, in run
      assert final == "COMPLETED", f"the task-free run ended {final!r}, expected COMPLETED"
    AssertionError: the task-free run ended 'FAILED', expected COMPLETED

Expected (AWS / recording): after CreateWorkflow(engine=WDL, definitionZip=<main.wdl with no task calls>) reaches ACTIVE and StartRun is accepted, GetRun polls to the terminal RunStatus COMPLETED; CancelRun on that run answers HTTP 202; three GetRun reads two seconds apart all report COMPLETED; DeleteRun removes it; CancelRun on the deleted run is refused ResourceNotFoundException / "Run <runId> not found".

Actual (emulator): GetRun polls to the terminal RunStatus FAILED, with the emulator-authored failureReason "No workflow engine is emulated, so the run never executed." The run is never COMPLETED, so the CancelRun-202, status-freeze, DeleteRun and post-delete-refusal assertions are never exercised.

Smithy cited: com.amazonaws.omics#RunStatus values PENDING | STARTING | RUNNING | STOPPING | COMPLETED | DELETED | CANCELLED | FAILED (length 1..64); GetRun.status -> RunStatus; StartRun doc "Monitor the progress of the run by calling the GetRun API operation". The COMPLETED-for-a-task-free-WDL-workflow outcome and the CancelRun/DeleteRun sequence are recorded behavior.

## Steps to Reproduce
1. Boot the emulator and point an omics client (and s3/iam clients) at it.
2. Create an output bucket and a run role trusting omics.amazonaws.com.
3. omics.create_workflow(engine="WDL", definitionZip=<zip containing main.wdl with a workflow that has no task calls and one literal String output>, requestId=<unique>); poll get_workflow until status == ACTIVE.
4. omics.start_run(workflowId=<id>, roleArn=<role>, outputUri="s3://<bucket>/runs/", name=<unique>, requestId=<unique>, storageType="DYNAMIC").
5. Poll omics.get_run(id=<runId>)["status"] until it is one of COMPLETED/DELETED/CANCELLED/FAILED.
6. Observe FAILED (with the emulator's "no workflow engine" failureReason) where AWS reports COMPLETED; consequently steps 7-9 cannot be checked today.
7. omics.cancel_run(id=<runId>) -> expect HTTP 202 and no status change.
8. Three omics.get_run reads two seconds apart -> expect COMPLETED each time.
9. omics.delete_run(id=<runId>), poll until get_run raises ResourceNotFoundException, then omics.cancel_run(id=<runId>) -> expect ResourceNotFoundException with message "Run <runId> not found".
