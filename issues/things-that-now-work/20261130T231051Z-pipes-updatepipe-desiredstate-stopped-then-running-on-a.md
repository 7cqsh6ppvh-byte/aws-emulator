Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pipes.update-pipe-desired-state-halts-then-resumes-delivery
Issue-Shape-Id: com.amazonaws.pipes#Pipes
Issue-Key: pipes.update-pipe-desired-state-halts-then-resumes-delivery|_receive_all#19|Timeout|resp = sqs.receive_message(
Issue-Commit: 51cb761685f87067b71bde2045b6f6aca4d91d2b

# pipes: UpdatePipe DesiredState=STOPPED then RUNNING on a live pipe never converges — the halt/resume toggle reaches no observable verdict

> _Note: this issue was identified against the code base at commit `51cb761685f87067b71bde2045b6f6aca4d91d2b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdatePipe

## Description
This issue has 1 cause; it must be closed before submitting.

Related open issues, named because a reader will find them and neither claimed this replay: 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md covers UpdatePipe re-installing FilterCriteria on a RUNNING pipe (a filter replacement, not a DesiredState toggle) and lists only the check id pipes.update-pipe-filter-criteria-takes-effect-on-a-running-pipe-and-reverts; 20261117T142140Z-pipes-sqs-the-filtercriteria-non-delivery-check-never.md covers a STATIC FilterCriteria non-delivery check under the pipes__sqs heading. Neither carries the replay key of pipes.update-pipe-desired-state-halts-then-resumes-delivery, which the suite reported as an unowned failure, so it is filed here.

Cause 1 of 1: toggling a live pipe's run state through UpdatePipe(DesiredState=STOPPED) and then UpdatePipe(DesiredState=RUNNING) never reaches an observable halt-then-resume. Failing check: pipes.update-pipe-desired-state-halts-then-resumes-delivery.

AWS: Smithy (services/service-com-amazonaws-pipes-pipes/smithy-model/com-amazonaws-pipes-pipes.json) — com.amazonaws.pipes#UpdatePipe, PUT /v1/pipes/{Name}, success 200, @idempotent; required input members Name (PipeName, httpLabel, @length 1..64, @pattern ^[\.\-_A-Za-z0-9]+$) and RoleArn (RoleArn, @length 1..1600); optional DesiredState targets RequestedPipeState, whose only values are RUNNING and STOPPED, documented as "The state the pipe should be in". Output and DescribePipe both report DesiredState plus CurrentState (PipeState: RUNNING, STOPPED, STARTING, STOPPING, UPDATING, CREATE_FAILED, UPDATE_FAILED, ...), which is how a client observes the toggle settling. Modeled errors: ConflictException 409, NotFoundException 404, ValidationException 400, ThrottlingException 429, InternalException 500 — none of which applies here, the control-plane calls are accepted. UpdatePipe's own documentation states EventBridge updates only the fields specified, so an update naming DesiredState and RoleArn changes the run state and leaves source/target configuration alone. The data-plane consequence is recorded behavior only (the model covers the control plane) and matches what this emulator's own data-plane contract states in services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs: a pipe whose CurrentState is no longer one a running pipe rests in "consumes nothing, its backlog stays visible and undeleted, and the next call that makes the pipe RUNNING again resumes consumption of everything that accumulated while it was stopped". So, for a pipe reaching STOPPED via UpdatePipe: a record sent to the SQS source after the stop settles must NOT appear at the target, must remain counted in ApproximateNumberOfMessages on the source, and must be delivered to the target once a later UpdatePipe(DesiredState=RUNNING) settles — the same guarantee StopPipe/StartPipe give, because IaC tools toggle pipes through UpdatePipe rather than StopPipe/StartPipe.

Emulator: the check never completes. Replay reports `[mismatch] pipes.update-pipe-desired-state-halts-then-resumes-delivery / Error: Check timed out after 60.0s`, with no frame captured, so none of the three decisive assertions is ever evaluated: (a) that a record sent after the STOPPED state settled is absent from the target over the observation window, (b) that the source still reports ApproximateNumberOfMessages == 1 for that withheld record, and (c) that the record is delivered, body-identical, after DesiredState is set back to RUNNING. The control-plane half is implemented — services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs validates DesiredState against REQUESTED_PIPE_STATE_VALUES, assigns `pipe.desired_state`, computes `let settled = pipe.desired_state.clone();`, drives `begin_transition(UPDATING, &settled)` and answers with both DesiredState and CurrentState — but the hand-off to the data plane is one-directional: `let runnable = settled == crate::state::requested_state::RUNNING && unservable.is_none();` and `drive_pipe(...)` is called only when runnable, under the comment "an update that stopped it needs no call, because the poller ends itself as soon as the pipe is no longer RUNNING". Nothing in the replay confirms that an already-running poller observes the STOPPED record and winds down inside the window the check holds, nor that the resume re-attaches a poller to the pre-existing backlog. Hypothesis (the replay reached no stage, so this is not confirmed by it): either the stop is not observed by the in-flight poller (so the withheld record is consumed and the source count never settles at 1) or the resume does not re-drive the poller against the accumulated backlog (so the held record is never delivered), and the check's probe loops wait out their budget.

Why: a client toggling a pipe off through UpdatePipe believes the pipe has stopped consuming because UpdatePipe returned 200 and DescribePipe reports DesiredState=STOPPED/CurrentState=STOPPED. If the running poller keeps consuming, records are drained and delivered during a window the operator believes is quiesced — the exact failure mode a maintenance stop exists to prevent — and the source's visible count a client uses to confirm the backlog is held reads wrong. Conversely, if the resume does not pick up what accumulated, every record buffered during the stop is lost from the client's point of view even though the pipe reports RUNNING. Both are invisible from outside the data plane, and IaC tools (CloudFormation/CDK/Terraform) toggle pipes exclusively this way, so the defect is reached by ordinary deployments rather than by an unusual call.

Fix: the UpdatePipe handler's hand-off to the data plane and the poller's run-state gate — services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs (the `runnable` branch, which signals the data plane only on RUNNING and leaves a stop entirely to the poller's own observation, plus the UPDATING->STOPPED/RUNNING settle it schedules) together with services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs (the per-read run-state re-check, so an in-flight poll takes nothing more from the source once the record says the pipe is stopped, leaves the records it had not taken visible and counted, and the next RUNNING transition resumes consumption of the whole accumulated backlog).

Traces: pipes.update-pipe-desired-state-halts-then-resumes-delivery.

## Evidence
Behavioral suite (simparity-behavioral-aws-v1): Total 171/189 passed (90.5%); Mismatched 18, Errored 0, Skipped 0, Unloadable 0. No bootstrap signal — the emulator was serving: within this very check SQS CreateQueue/GetQueueAttributes/SendMessage/ReceiveMessage/DeleteMessage, IAM CreateRole/PutRolePolicy and pipes CreatePipe/DescribePipe/UpdatePipe all answered, and the pipes service passed 92/96 (96%).

Failing check (the only surviving, unowned failure in this run; every other failure was reported OWNED by an already-filed issue):
  [mismatch] pipes.update-pipe-desired-state-halts-then-resumes-delivery
  Error: Check timed out after 60.0s   (no frame reported)

Expected (what the check demands, in order; generated names, markers and ids are per-run examples — the shape is the requirement):
  1. CreatePipe(SQS source -> SQS target, DesiredState=RUNNING, SourceParameters={SqsQueueParameters:{BatchSize:1}}, TargetParameters={InputTemplate:"<$.body>"}) reaches CurrentState RUNNING, and a control message sent to the source arrives at the target with Body equal to the source body (positive control).
  2. UpdatePipe(Name, RoleArn, DesiredState="STOPPED") -> 200; DescribePipe then reports DesiredState=="STOPPED" and CurrentState=="STOPPED", and CurrentState must HOLD at STOPPED for the whole 40 s window the check re-polls it over (it must not drift back to RUNNING/STARTING).
  3. A message sent after that settles must NOT appear at the target during a 45 s drain window, and GetQueueAttributes on the source must report ApproximateNumberOfMessages == 1 — the record is withheld, not consumed.
  4. UpdatePipe(Name, RoleArn, DesiredState="RUNNING") -> 200; DescribePipe reports DesiredState=="RUNNING" and CurrentState=="RUNNING", and the withheld message must then arrive at the target with its body unchanged.
  5. DeletePipe, then DescribePipe raises NotFoundException (404).

Actual: the check never reaches a verdict on steps 3 or 4; it times out with no frame, producing no delivered/withheld set for the stopped window, no source count for the withheld record, and no resumed delivery. No modeled error is returned and no diverging HTTP status, error code or error message is observed — UpdatePipe answers 200 on both toggles — so the divergence is entirely in the data plane's response to the stored run state.

Code corroboration: services/service-com-amazonaws-pipes-pipes/src/ops/update_pipe.rs — DesiredState is validated against REQUESTED_PIPE_STATE_VALUES and assigned (`if let Some(requested_state) = requested_state { pipe.desired_state = requested_state; }`), `begin_transition(UPDATING, &settled)` schedules the settle, and the data plane is signalled only on the way UP: `let runnable = settled == crate::state::requested_state::RUNNING && unservable.is_none(); ... if runnable { crate::state::data_plane::drive_pipe(ctx, &self.engine, &input.name); }`. services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs documents the rule that must hold (lines 110-126: the poller "ends itself as soon as the pipe's CurrentState is no longer one a running pipe rests in", the gate is "re-read before EVERY read of the source", a record arriving after the stop is "left on the source, visible and counted", and the next RUNNING call "resumes consumption of everything that accumulated while it was stopped") — that is where the halt/resume behavior must be made observable.

Caveat recorded for the fixer, not a requirement: this check's own protocol contains at least 85 s of UNCONDITIONAL waiting (a 40 s _hold_state window over STOPPED plus a 45 s _receive_all drain window) on top of multi-minute state and delivery budgets, so the 60.0 s harness cap is reached inside the check's own waiting and the observed timeout alone does not localize which half (the halt or the resume) diverges. Confirm with the cap raised, or by driving the sequence by hand as in Steps to Reproduce, and fix whichever half does not hold. Generated queue/role/pipe names, ARNs, the control/held markers, hosts, ports, request ids and timestamps differ every run and are examples only.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the behavioral suite (run_behavioral_suite). Observe pipes.update-pipe-desired-state-halts-then-resumes-delivery failing with "Check timed out after 60.0s".
2. By hand (or with the harness cap raised above the check's own ~85 s of unconditional waiting): create two SQS queues (source and target) and an IAM role trusting pipes.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source and sqs:SendMessage on the target.
3. CreatePipe(Name, RoleArn, Source=<source arn>, Target=<target arn>, DesiredState="RUNNING", SourceParameters={SqsQueueParameters:{BatchSize:1}}, TargetParameters={InputTemplate:"<$.body>"}); poll DescribePipe until CurrentState=="RUNNING".
4. SendMessage a unique control body to the source and confirm it reaches the target with that exact body (positive control — if this fails, the pipe is not running at all).
5. UpdatePipe(Name=<name>, RoleArn=<role arn>, DesiredState="STOPPED") -> expect 200 with DesiredState="STOPPED"; poll DescribePipe until CurrentState=="STOPPED", then re-poll it every 2 s for 40 s and confirm it never leaves "STOPPED".
6. SendMessage a second unique body to the source. Drain the target for 45 s: the new body must NOT appear. If it does, the stopped pipe is still consuming and delivering — that is the defect.
7. GetQueueAttributes(QueueUrl=<source>, AttributeNames=["ApproximateNumberOfMessages"]) and poll until it reads 1. If it settles at 0, the stopped pipe consumed the record instead of leaving it visible and counted — that is the defect.
8. UpdatePipe(Name=<name>, RoleArn=<role arn>, DesiredState="RUNNING") -> expect 200 with DesiredState="RUNNING"; poll DescribePipe until CurrentState=="RUNNING", then poll the target for the withheld body. If it never arrives, the resume does not re-drive the poller against the backlog accumulated while stopped — that is the defect.
9. DeletePipe(Name) and poll DescribePipe until it raises NotFoundException (404).
10. Re-replay pipes.update-pipe-desired-state-halts-then-resumes-delivery to confirm the fix.

## Resolution

Cause 1's second half — "the next call that makes the pipe RUNNING again resumes consumption of
everything that accumulated while it was stopped" — was genuinely broken, for every source read
SHARD BY SHARD. Where the pipe has read its source up to was a local of the poller TASK
(`SourcePositions` in `services/service-com-amazonaws-pipes-pipes/src/state/data_plane.rs`), so it
died with the poller the stop ended: the `UpdatePipe(DesiredState=RUNNING)` that resumed the pipe
stood a poller up that took the pipe's configured `StartingPosition` up a SECOND time. A `LATEST`
pipe then skipped every record appended while it was stopped — permanently, with the control plane
reporting `RUNNING` — and a `TRIM_HORIZON` or `AT_TIMESTAMP` one re-read from the configured point
and handed over again what it had already delivered. The queue-sourced half of the toggle held
(nothing consumed while `STOPPED`, the backlog left visible and counted, delivered on resume),
because a queue holds the backlog itself.

The position is now the PIPE's, kept on its own record (`PipeRecord::source_positions`): a poller
loads it when it starts and writes it back after every pass that moves it, so a poller stood up
after an earlier one — by the `DesiredState` toggle, by `StopPipe`/`StartPipe`, or by the supervisor
— reads ON from where the pipe stood. A DynamoDB-stream shard also records the sequence number of
the newest record the pipe finished with, so a shard whose iterator has passed the 15 minutes
`GetShardIterator` documents is re-opened from after that record rather than from the configured
position, and an expired iterator is a handle the pipe replaces instead of a read it retries for
ever.

Pinned by `core/router/tests/all/pipes_stream_source_resumes_where_the_stop_left_it.rs`: five rows
over the source kind the position is carried for (Kinesis data stream, DynamoDB stream), the
configured `StartingPosition` (`LATEST`, `TRIM_HORIZON`, `AT_TIMESTAMP`), the `BatchSize` the
resumed poll runs under and the size of the backlog the stop withholds (one, two and three
records). Each row delivers a record while `RUNNING`, toggles to `STOPPED` through `UpdatePipe`,
appends its backlog, proves nothing reaches the target over a quiet window, toggles back to
`RUNNING` and requires exactly the backlog — nothing skipped and nothing re-delivered. Before the
fix the first row delivered nothing at all after the resume.

Why the replay verdict is unchanged: the recorded check is killed at the harness's 60.0 s cap inside
its OWN fixed waiting, as this filing's caveat anticipated — a ~40 s re-read of `CurrentState` after
the stop settles plus a ~45 s receive-all drain window, about 85 s that no server answer shortens —
and the verdict carries no frame, so none of its five assertions is evaluated. The whole sequence
the check drives costs about two seconds of emulator work: the 23 pipes suites of
`core/router/tests/all`, this one among them, run in 45.7 s.
