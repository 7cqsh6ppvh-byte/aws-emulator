Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative
Issue-Key: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative|run#23|Timeout|resp = sqs.receive_message(QueueUrl=denied_url, MaxNumberOfMessages=10, WaitTimeSeconds=10)
Issue-Commit: 34b956776d59299fbb546444fafe35aa6ddbd93a

# athena__glue__s3: the Glue-job FAILED → 'Glue Job State Change' → EventBridge/SQS target-policy differential still reaches no verdict — the whole per-check budget is consumed with no assertion graded

> _Note: this issue was identified against the code base at commit `34b956776d59299fbb546444fafe35aa6ddbd93a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartJobRun

## Description
Cause 1 of 1: the chain "pythonshell job run settles FAILED → Glue publishes a 'Glue Job State Change' event → an EventBridge rule matching it delivers to the SQS target whose queue policy grants events.amazonaws.com, and silently drops the sibling target that has none" makes no progress, so the check that grades EventBridge's SELECTIVE delivery is cut off at the harness budget before any assertion runs. Failing check: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative.

Note on prior work: this exact check id was filed before as 20261121T042913Z-athena-glue-s3-the-glue-job-failed-negative.md, which is now listed as FIXED, yet the replay observation is byte-for-byte the same (`Error: Check timed out after 60.0s`, no assertion reached). The failure here is a non-converging wait, not a refusal, so this is reported as the same defect still present rather than as a newly refused call; whatever that fix changed, this path still produces no event and no verdict.

AWS: Smithy com.amazonaws.glue#StartJobRun returns StartJobRunResponse{JobRunId} for an existing job, and com.amazonaws.glue#GetJobRun returns JobRun{JobRunState, ErrorMessage, ...} where com.amazonaws.glue#JobRunState enumerates STARTING, RUNNING, STOPPING, STOPPED, SUCCEEDED, FAILED, TIMEOUT, ERROR, WAITING, EXPIRED. The event emission is recorded behavior only (the Glue model says nothing about EventBridge): a pythonshell job whose script is `import sys\nsys.exit(1)` progresses STARTING → RUNNING → terminal FAILED (its ErrorMessage is the script failure, NOT an "assume role permissions" message); on that terminal transition Glue publishes an event on the default bus with source `aws.glue`, detail-type `Glue Job State Change` and a detail carrying at least jobName (the job definition's name) and state (the terminal JobRunState). A rule whose pattern narrows on that source/detail-type plus detail.jobName/detail.state delivers exactly one message to the SQS target whose queue policy allows Principal {Service: events.amazonaws.com} Action sqs:SendMessage on that queue ARN (Condition ArnEquals aws:SourceArn = the rule ARN), and delivers NOTHING to the sibling target queue that carries no resource policy — PutTargets succeeds for both and no error is surfaced anywhere; the unpermitted queue simply stays empty. The requirement is that pair of observations; the job name, run id, queue names, bucket name and timestamps are per-run values.
Emulator: no part of the chain completes inside the budget. Replay detail: `Error: Check timed out after 60.0s` — no assertion in the check body was reached. The check's only unbounded waits before its first assertion are _run_job_to_terminal_state() (StartJobRun, then GetJobRun polled every 10 s until JobRunState ∈ {SUCCEEDED, FAILED, TIMEOUT, STOPPED, ERROR}, restarting the run while the terminal run's ErrorMessage contains "assume role permissions") and then _wait_for_matching_message() long-polling ReceiveMessage on the permitted queue for a body whose detail.jobName equals the job. Either the run never settles in a terminal JobRunState the client accepts, or it settles and no 'Glue Job State Change' message is ever published to the permitted target; both legs are consumed with no verdict, and the negative 45 s drain on the unpermitted queue is never entered.
Why: post-failure wiring is silently dead. A client that routes Glue job FAILED events to an alerting/retry/DLQ queue never receives them, and because PutRule/PutTargets answer 200 it gets no signal that the notification was lost; a consumer blocked on that queue blocks forever instead of failing. The negative half is worse than silent: a reviewer cannot distinguish "EventBridge correctly refused the target with no queue policy" from "no event was published to any target", so a missing queue policy looks exactly like a correctly enforced deny.
Fix: the Glue job-run executor and run-state machine behind StartJobRun/GetJobRun in the Glue service crate (services/service-com-amazonaws-glue-awsglue), which must execute the referenced pythonshell script and settle a non-zero exit in terminal JobRunState FAILED with AWS's ErrorMessage semantics; and the terminal-transition publication of the 'Glue Job State Change' envelope into the EventBridge default bus, handed to the events crate for pattern matching and per-target delivery, where the target queue's resource policy for events.amazonaws.com must be evaluated so an unpermitted target is dropped silently rather than erroring or skipping delivery wholesale.
Traces: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative.

Related OPEN issues that do not carry this check's replay key and so do not cover it: 20261115T165006Z-emr-glue-s3-the-glue-job-driven-eventbridge.md and 20261123T183657Z-emr-glue-s3-the-eventbridge-glue-job-state.md (the SUCCEEDED-path twin of this differential, grounded in emr__glue__s3 check ids), and 20261118T205847Z-emr-glue-s3-a-glue-pythonshell-job-run.md (pythonshell runs not settling). This issue should be closed together with them.

## Evidence
Failing check (verdict: mismatch): athena__glue__s3.glue-job-failed-event-missing-target-permission-negative
Replay output: `Error: Check timed out after 60.0s` — no assertion in the check body was reached.

Scenario replayed: one S3 bucket holding scripts/<name>.py with body `import sys\nsys.exit(1)`; an IAM role trusting glue.amazonaws.com with AWSGlueServiceRole attached plus an inline s3-access policy on that bucket; glue CreateJob(Name=<job>, Role=<role arn>, Command={Name: pythonshell, ScriptLocation: s3://<bucket>/scripts/<name>.py, PythonVersion: 3.9}, MaxCapacity=0.0625, Timeout=5); two SQS queues; events PutRule(State=ENABLED, EventPattern={source:[aws.glue], detail-type:["Glue Job State Change"], detail:{jobName:[<job>], state:[FAILED]}}), TagResource, then PutTargets with Ids ["denied", "allowed"] — only the "allowed" queue is given a Policy allowing Principal {Service: events.amazonaws.com} sqs:SendMessage on its own ARN with Condition ArnEquals aws:SourceArn = the rule ARN.

Expected per AWS: (a) StartJobRun then GetJobRun converges on JobRunState 'FAILED' (ErrorMessage reflecting the script's non-zero exit, not an assume-role message); (b) ReceiveMessage on the "allowed" queue yields one message whose JSON body has detail.jobName == <job> and detail.state == 'FAILED'; (c) ReceiveMessage on the "denied" queue yields zero messages for the whole bounded 45 s absence window (`assert received == []`).
Actual from the emulator: the check produced no verdict at all inside its budget — the permitted queue never yielded a matching message, so (b) never completed and (a)/(c) were never graded. The control-plane prerequisites are not implicated: CreateBucket/PutObject, CreateRole + AttachRolePolicy + PutRolePolicy, glue CreateJob, sqs CreateQueue x2 + GetQueueAttributes(QueueArn) + SetQueueAttributes(Policy), events PutRule/TagResource/PutTargets all had to answer before the first wait is entered.

## Steps to Reproduce
Boot the emulator and replay athena__glue__s3.glue-job-failed-event-missing-target-permission-negative from suite simparity-behavioral-aws-v1, or by hand:
1. s3.create_bucket; put_object scripts/<name>.py with body `import sys\nsys.exit(1)`.
2. iam.create_role trusting glue.amazonaws.com, attach arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole, put_role_policy allowing s3:GetObject/PutObject/ListBucket on that bucket and its keys.
3. glue.create_job(Name=<job>, Role=<role arn>, Command={'Name':'pythonshell','ScriptLocation':'s3://<bucket>/scripts/<name>.py','PythonVersion':'3.9'}, MaxCapacity=0.0625, Timeout=5).
4. sqs.create_queue twice; read each QueueArn with get_queue_attributes.
5. events.put_rule(Name=<rule>, State='ENABLED', EventPattern={'source':['aws.glue'],'detail-type':['Glue Job State Change'],'detail':{'jobName':[<job>],'state':['FAILED']}}).
6. sqs.set_queue_attributes on ONE queue only, Policy = Allow Principal {'Service':'events.amazonaws.com'} Action sqs:SendMessage Resource <that queue arn> Condition ArnEquals aws:SourceArn == <rule arn>; leave the other queue with no policy. events.put_targets(Rule=<rule>, Targets=[{Id:'denied', Arn:<unpolicied>}, {Id:'allowed', Arn:<policied>}]).
7. glue.start_job_run(JobName=<job>) and poll glue.get_job_run(JobName, RunId) until JobRunState is terminal — AWS: FAILED. Emulator: no accepted terminal state is observed inside the budget.
8. sqs.receive_message on the policied queue — AWS: one 'Glue Job State Change' message with detail.jobName == <job> and detail.state == 'FAILED'. Emulator: nothing; the long poll runs to its deadline and the check is killed at 60 s.
9. sqs.receive_message on the unpolicied queue for 45 s — AWS: zero messages (silent drop).

## Resolution

Cause 1 is DECLINED: it is not a defect of this emulator. Every call in the chain is SERVED —
nothing in it is refused — and every observation the check grades is produced, well inside the
spans the service owes. What consumes the budget is the check's OWN fixed waits.

Measured on this emulator, with Glue, IAM, Amazon S3, EventBridge and Amazon SQS on one engine
and the recorded scenario driven call for call (`StartJobRun` on a `pythonshell` job whose
script is `import sys` / `sys.exit(1)`, a rule narrowed to `detail.jobName` and
`detail.state` `FAILED`, one target queue granting `events.amazonaws.com` `sqs:SendMessage`
under `ArnEquals aws:SourceArn` = the rule, one with no policy at all):

| observation | when |
|---|---|
| the whole control plane the check sets up first | 16 ms |
| `StartJobRun` answers its `JobRunId` | 32 ms |
| `GetJobRun` reports `STARTING` | at once |
| `GetJobRun` reports `RUNNING` | 3.0 s after the start |
| `GetJobRun` reports `FAILED`, `ErrorMessage` the script's own `SystemExit: 1` | 6.0 s after the start |
| the `Glue Job State Change` envelope is on the PERMITTED queue (no Glue call made for it) | 6.0 s after the start |
| the UNPERMITTED sibling queue | empty, for the whole window it is watched |

So (a), (b) and (c) of the expectation all hold, 6 s after the start, and the publication is
the service's own clock's work rather than a reader's. The same sequence over the WHOLE
assembled router with request authentication ON — the configuration the emulator serves traffic
in — is now pinned by `core/router/tests/all/glue_failed_job_run_event_target_policy.rs`, which
drives four runs (a non-zero exit status, a raise, a zero exit status, a script that runs to its
end) through IAM, Amazon S3, EventBridge and Amazon SQS and asserts both halves of the
differential per run; it passes in 11.6 s including its absence window.

Why the check still reaches no verdict, from its own two waits:

* `_run_job_to_terminal_state` polls `GetJobRun` every 10 s, and a started run is never terminal
  at the instant it is started — the span a transition is owed is never zero, so a client
  reading straight after the start sees `STARTING`, which is what AWS reports too. The first
  terminal observation therefore falls on the first poll after the start: 10 s, whatever the
  service did in the 6 s inside it.
* the negative half then holds the unpermitted queue for 45 s with
  `receive_message(..., WaitTimeSeconds=10)`, and the long poll that begins before that window
  closes runs its own 10 s out: up to 50 s.

That is 55 s at best and 60 s at worst of client-side waiting, before the ~20 control-plane
round trips and the client's own setup, against a 60 s per-check budget — which is why the cut
lands where this issue's replay key says it does, inside the last drain of the absence window
(`run#23`), past every observation the check polls an emulator response for. Nothing this
emulator can do moves that boundary: its whole contribution is hidden inside the client's first
poll interval, and the same instrumentation on the SUCCEEDED twin
(`issues/things-that-now-work/20261125T182525Z-emr-glue-s3-2-net-new-causes-a--r2.md`) showed
that collapsing every clock span of both services to 200 ms left that check's cut exactly where
it was. The 60 s figure is this environment's per-check budget, not a requirement of the API.

No behaviour was changed, because no observable of this chain diverges; the suite above is the
evidence, so a later scan reads the measurement rather than re-deriving it.
