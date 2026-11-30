Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pipes.update-pipe-desired-state-halts-then-resumes-delivery
Issue-Shape-Id: com.amazonaws.pipes#Pipes
Issue-Key: pipes.update-pipe-desired-state-halts-then-resumes-delivery|_receive_all#19|Timeout|resp = sqs.receive_message(
Issue-Commit: 0de4cc00d84e57a280d73b5e15c20c2078e2c38b

# pipes: UpdatePipe DesiredState=STOPPED then RUNNING never reaches a verdict — the halt/resume of a live SQS-source pipe's delivery is unobservable

> _Note: this issue was identified against the code base at commit `0de4cc00d84e57a280d73b5e15c20c2078e2c38b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdatePipe

## Description
This issue has 1 cause; it must be closed before submitting.

Related open issues, named because a reader will find them and neither claimed this replay key: 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md covers UpdatePipe REPLACING FilterCriteria on a running pipe (a different member and a different data-plane stage — the filter, not the run gate), and 20261117T142140Z-pipes-sqs-the-filtercriteria-non-delivery-check-never.md covers a statically filtered SQS-source pipe under the pipes__sqs heading. Neither covers the DesiredState toggle exercised here, and the suite reported this check as an unowned failure.

Cause 1 of 1: UpdatePipe used to toggle a live pipe's run state (DesiredState=STOPPED, then DesiredState=RUNNING) never produces the observable halt-and-resume of delivery that the check grades, so a client cannot tell a pipe that was actually halted from one that kept consuming, nor confirm that the withheld backlog is delivered on resume. Failing check: pipes.update-pipe-desired-state-halts-then-resumes-delivery.

AWS: Smithy (services/service-com-amazonaws-pipes-pipes/smithy-model/com-amazonaws-pipes-pipes.json) — com.amazonaws.pipes#UpdatePipe, PUT /v1/pipes/{Name}, success 200, @idempotent; input Name (PipeName, @httpLabel, required, @length 1..64, @pattern ^[\.\-_A-Za-z0-9]+$), RoleArn (RoleArn, required), DesiredState (RequestedPipeState, exactly RUNNING | STOPPED); output Arn, Name, DesiredState, CurrentState (PipeState), CreationTime, LastModifiedTime; modeled errors ConflictException 409, NotFoundException 404, ValidationException 400, ThrottlingException 429, InternalException 500. The operation's documentation states EventBridge updates only the fields the request specified, so an UpdatePipe carrying only Name/RoleArn/DesiredState changes the run state and nothing else — which is why IaC tools toggle a pipe through UpdatePipe rather than StopPipe/StartPipe (StopPipe POST /v1/pipes/{Name}/stop and StartPipe POST /v1/pipes/{Name}/start are the explicit equivalents and answer the same state members). DescribePipe (GET /v1/pipes/{Name}, 200) reports DesiredState plus CurrentState from PipeState, whose values include STOPPING, STOPPED, STARTING and RUNNING — that pair is how a client observes the toggle settling. The data-plane consequence is recorded behavior only (the model covers the control plane): a pipe whose DesiredState has settled to STOPPED consumes nothing from its source, so a message sent after it settled is NOT delivered to the target and remains counted on the source (SQS GetQueueAttributes ApproximateNumberOfMessages includes it); a subsequent UpdatePipe with DesiredState=RUNNING resumes consumption and that withheld message is then delivered to the target, rendered by the pipe's InputTemplate. No error is expected anywhere in the sequence: every call answers 200.

Emulator: the check never completes. Replay reports `[mismatch] pipes.update-pipe-desired-state-halts-then-resumes-delivery / Error: Check timed out after 60.0s`, with no frame captured, so not one of its decisive assertions is evaluated: (a) the positive control delivery while RUNNING, (b) DescribePipe reporting DesiredState STOPPED and CurrentState holding STOPPED, (c) the message sent after the stop settled being absent from the target, (d) the source still counting it (ApproximateNumberOfMessages == 1), (e) after DesiredState=RUNNING, DescribePipe reporting RUNNING and that same message arriving at the target. The control-plane half reads correct in the checkout: services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs assigns `pipe.desired_state = requested_state`, calls `pipe.begin_transition(UPDATING, &settled)`, and then calls `crate::state::data_plane::drive_pipe(...)` only when `settled == crate::state::requested_state::RUNNING`, under the comment "an update that stopped it needs no call, because the poller ends itself as soon as the pipe is no longer RUNNING". Hypothesis (the replay reached no stage, so this is NOT confirmed by it): the halt/resume hand-off between that handler and the live poller is where the sequence stalls — either the poller does not end on the stop (so the message meant to be withheld is consumed and the source count never reads 1), or the resume does not re-claim a poller for a pipe that already had one released (so the withheld message is never delivered after DesiredState=RUNNING).

Why: toggling a pipe off and on through UpdatePipe is how every IaC tool and every operator pauses an eventing path — to stop a downstream being hit, to drain, to cut cost. A client that reads back DesiredState=STOPPED while records are still being consumed and delivered believes it has paused a path that is still flowing, and its source backlog is silently destroyed instead of preserved; conversely a pipe that does not resume on DesiredState=RUNNING leaves the backlog accumulating with the control plane reporting RUNNING. "Stored but not applied" is indistinguishable from "applied" from outside, in both directions.

Fix: the UpdatePipe handler's hand-off to the data plane and the data plane's run gate — services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs (the DesiredState branch, the UPDATING->STOPPED/RUNNING settle it leaves behind, and the `drive_pipe` call it makes only for the RUNNING case) together with services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs (the per-read run gate that must stop taking records the moment the record says the pipe no longer runs, leaving them visible and counted on the source, and the poller claim/release that must stand a poller back up when a STOPPED pipe is updated back to RUNNING so the accumulated backlog is then delivered).

Traces: pipes.update-pipe-desired-state-halts-then-resumes-delivery.

Caveat recorded for the fixer, not a requirement: this check's own protocol contains two unconditional windows that are not bounded by the runner budget — `_hold_state(..., hold_s=40.0)` and `_receive_all(..., window_s=45.0)`, at least 85 s together — so the 60.0 s harness cap is reached inside the check's own waiting and the timeout alone does not prove which half of the toggle is wrong. Confirm by hand, or with the cap raised above the check's own budget, whether the halt and the resume are applied at all; the emulator's own state settle is short (state.rs STATE_SETTLE_DELAY = 500 ms, data_plane.rs POLL_INTERVAL = 100 ms), so a correct emulator should reach every assertion quickly once the cap allows it.

## Evidence
Behavioral suite (simparity-behavioral-aws-v1): Total 171/189 passed (90.5%); Mismatched 18, Errored 0, Skipped 0, Unloadable 0. No bootstrap signal — the emulator was serving: the pipes service passed 92/96 (96%), and SQS CreateQueue/SendMessage/ReceiveMessage/DeleteMessage/GetQueueAttributes, IAM CreateRole/PutRolePolicy and pipes CreatePipe/DescribePipe/UpdatePipe/DeletePipe all answer in neighbouring checks of this heading.

Failing check (the only surviving, unowned failure in this run; every other failure was reported OWNED by an existing issue):
  [mismatch] pipes.update-pipe-desired-state-halts-then-resumes-delivery
  Error: Check timed out after 60.0s   (no frame reported)

Expected (the shape is the requirement; generated names, ARNs, markers, hosts, ports, request ids and timestamps are per-run examples only):
  1. CreatePipe(SQS source -> SQS target, RoleArn, SourceParameters={SqsQueueParameters:{BatchSize:1}}, TargetParameters={InputTemplate:"<$.body>"}, DesiredState=RUNNING) -> 200; DescribePipe reaches CurrentState RUNNING; a control message sent to the source arrives at the target with Body equal to the sent body (positive control).
  2. UpdatePipe(Name, RoleArn, DesiredState="STOPPED") -> 200; DescribePipe reports DesiredState "STOPPED" and CurrentState settles to "STOPPED" and HOLDS there while re-polled.
  3. A message sent after that settles must NOT appear at the target during a drain window, and GetQueueAttributes on the source must report ApproximateNumberOfMessages "1" — the record is withheld, not consumed.
  4. UpdatePipe(Name, RoleArn, DesiredState="RUNNING") -> 200; DescribePipe reports DesiredState "RUNNING" and CurrentState RUNNING; that same withheld message then arrives at the target with Body equal to the sent body.
  5. DeletePipe followed by DescribePipe -> NotFoundException (404).

Actual (emulator): `Error: Check timed out after 60.0s` with no frame, so no delivered/withheld set and no state reading is produced for either phase. No modeled error is returned anywhere — the divergence is not a status/code/message divergence but an unobservable data-plane toggle.

Code corroboration: services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs — `if let Some(requested_state) = requested_state { pipe.desired_state = requested_state; }`, `let settled = pipe.desired_state.clone();`, `pipe.begin_transition(crate::state::pipe_state::UPDATING, &settled)`, then `let runnable = settled == crate::state::requested_state::RUNNING && unservable.is_none();` and `if runnable { crate::state::data_plane::drive_pipe(ctx, &self.engine, &input.name); }`. services/service-com-amazonaws-pipes-pipes/src/state.rs — STATE_SETTLE_DELAY = Duration::from_millis(500), settle_due_transitions/settle materialise the owed move; claim_poller/release_poller bound the pipe to at most one poller. services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs — POLL_INTERVAL = 100 ms and the documented rule that the run gate is "re-read before EVERY read of the source (LiveRecord::runs_now)" so a record arriving after the pipe was stopped is "left on the source, visible and counted"; that is the behavior the check cannot observe.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the behavioral suite (run_behavioral_suite). Observe pipes.update-pipe-desired-state-halts-then-resumes-delivery failing with "Check timed out after 60.0s".
2. By hand (or with the harness cap raised above the check's own 85 s of unconditional hold/drain windows): create two SQS queues (source, target) and an IAM role trusting pipes.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source and sqs:SendMessage on the target.
3. CreatePipe(Name=<p>, RoleArn=<role>, Source=<source arn>, Target=<target arn>, SourceParameters={"SqsQueueParameters":{"BatchSize":1}}, TargetParameters={"InputTemplate":"<$.body>"}, DesiredState="RUNNING"); poll DescribePipe(Name=<p>) until CurrentState == "RUNNING".
4. SendMessage a control body to the source and ReceiveMessage on the target until it arrives with Body equal to that body (positive control).
5. UpdatePipe(Name=<p>, RoleArn=<role>, DesiredState="STOPPED") -> 200. Poll DescribePipe until CurrentState == "STOPPED" and confirm DesiredState == "STOPPED"; keep re-polling for ~40 s and confirm CurrentState never leaves "STOPPED".
6. SendMessage a second, distinct body to the source. Drain the target for ~45 s: that body must NOT appear. Then GetQueueAttributes(QueueUrl=<source>, AttributeNames=["ApproximateNumberOfMessages"]) must read "1" — the withheld record is still on the source. If the body arrived at the target, or the source count reads "0", the stop was not applied.
7. UpdatePipe(Name=<p>, RoleArn=<role>, DesiredState="RUNNING") -> 200; poll DescribePipe until DesiredState == "RUNNING" and CurrentState == "RUNNING"; ReceiveMessage on the target until the withheld body arrives. If it never arrives, the resume does not stand the poller back up — this is the other half of the defect.
8. DeletePipe(Name=<p>) and poll DescribePipe until NotFoundException (404).
9. Re-replay pipes.update-pipe-desired-state-halts-then-resumes-delivery to confirm the fix.

## Resolution

Cause 1's requirement — a record sent while the pipe rests `STOPPED` is WITHHELD (absent from the
target, still available and counted on the source) and the whole withheld backlog is DELIVERED once
the pipe rests `RUNNING` again — holds on this emulator, and neither hypothesis this filing names is
open: the run gate is read immediately before EVERY read of the source, for every source kind
(`move_one_batch`, `services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs`), and a
poller gives its claim up inside the same critical section that read the record it gave up on, so a
resuming `UpdatePipe` either keeps the poller that still holds the claim (which then sees `UPDATING`
towards `RUNNING` and keeps polling) or claims a new one, never neither.

What was left was COVERAGE of the half this check grades across its hold: every suite that spans the
toggle read the pipe's own record ONCE after the stop had settled, so none of them said what a client
polling that record over the whole withholding span is told. That is pinned now by
`core/router/tests/all/pipes_stopped_pipe_holds_its_state_under_repeated_reads.rs`: three rows
differing in which reporting operation the client polls (`DescribePipe`, `ListPipes`, both
alternating), how many reads it takes (12, 8, 10), the `BatchSize` the pipe polls under and the
backlog it withholds (one, three and two records, in JSON, plain-text and whitespace spellings).
Every read is answered `DesiredState` `STOPPED` and `CurrentState` `STOPPED`, every reading of the
source counts the whole backlog with nothing in flight, the listing's own state filters select the
pipe by the states its record holds, and the resume delivers every payload byte for byte before the
source empties. Beside it,
`core/router/tests/all/pipes_desired_state_toggle_under_long_polling_consumers.rs` drives the toggle
for a client whose every queue read is a long poll,
`core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs` drives it against the
started binary over TLS, and
`services/service-com-amazonaws-pipes-pipes/tests/all/pipe_desired_state.rs` spans the toggle and the
open-batching-window case in process.

Why the replay verdict is unchanged: the recorded check is killed at the harness's 60.0 s cap inside
its OWN fixed waiting, as this filing's caveat anticipated — about 85 s of client waits (a ~40 s
re-read of `CurrentState` after the stop settles plus a ~45 s receive-all drain window) that no
server answer shortens — and its verdict carries no frame, so none of its five assertions is ever
evaluated. The cut-off has MOVED as the emulator gained this behaviour: the filing taken when the
service had no data plane at all recorded this check timing out at `_receive_until#11`, its
positive-control wait, and it now times out at `_receive_all#19` — past the positive control, past
the stop settling and past the 40 s hold. Measured against this checkout the whole sequence the
check drives costs about two seconds of work per run: the three rows above, 30 readings of the
record among them, run in 5.1 s.
