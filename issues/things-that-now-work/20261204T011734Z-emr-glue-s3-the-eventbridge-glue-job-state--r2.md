Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: emr__glue__s3.eventbridge-rule-missing-target-permission-negative
Issue-Key: emr__glue__s3.eventbridge-rule-missing-target-permission-negative|run#38|Timeout|time.sleep(5)
Issue-Commit: 472a8aa34484a79bd9cdcc105b2b49ed9843b618

# emr__glue__s3: the EventBridge Glue-job-state negative-delivery differential still reaches no verdict — a pythonshell job run never settles in a terminal JobRunState, so neither the permissioned SQS target's delivery nor the unpermissioned target's silence is observable

> _Note: this issue was identified against the code base at commit `472a8aa34484a79bd9cdcc105b2b49ed9843b618`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetJobRun

## Description
1 net-new root cause, grounded in 1 failing behavioral check that the replay report marked neither ALREADY FILED nor OWNED by any open issue.

Named for the fixer: open issue 20261124T203912Z-emr-glue-s3-the-eventbridge-glue-job-state-58c9b9.md lists this same check id in its Issue-Trace-Ids, but its Issue-Key binds a different step (`_receive_all#38`), so the replay report does not treat it as covering this failure and re-replaying it does not exercise this binding. Related OPEN issues recording the same non-converging Glue job-run engine reached through other checks, which should be closed together with this one: 20261126T182550Z-emr-glue-s3-the-glue-amazonaws-com-role.md, 20261029T175551Z-glue-job-runs-reached-through-the-emr-glue.md, 20261030T000623Z-glue-job-runs-never-execute-so-a-role.md, 20261025T000830Z-glue-job-runs-are-recorded-but-never-executed.md, 20261029T185330Z-glue-job-runs-are-recorded-but-never-executed-e42472.md. None of them carries this check's replay key.

Cause 1 of 1: a Glue pythonshell job run started through the EventBridge delivery differential never becomes observable in a terminal JobRunState, so the client's bounded start-and-poll cycle makes no progress and the check is cut off at the harness budget before any delivery assertion runs. Failing check id: emr__glue__s3.eventbridge-rule-missing-target-permission-negative.

AWS: Smithy (services/service-com-amazonaws-glue-awsglue/smithy-model/com-amazonaws-glue-awsglue.json) — StartJobRun input {JobName (NameString, @required, length 1..255), Arguments, Timeout (@range min 1), MaxCapacity, ...} returns StartJobRunResponse{JobRunId}; its modeled errors are ConcurrentRunsExceededException, EntityNotFoundException, InvalidInputException, OperationTimeoutException, ResourceNumberLimitExceededException (HTTP 400) and InternalServiceException (HTTP 500). GetJobRun input {JobName (@required), RunId (@required), PredecessorsIncluded (default false)} returns {JobRun}, whose JobRunState enum is STARTING | RUNNING | STOPPING | STOPPED | SUCCEEDED | FAILED | TIMEOUT | ERROR | WAITING | EXPIRED — terminal: STOPPED, SUCCEEDED, FAILED, TIMEOUT, ERROR — and whose ErrorMessage is documented as "An error message associated with this job run." On AWS a pythonshell run (PythonVersion 3.9, MaxCapacity 0.0625) whose script exits 0 progresses STARTING -> RUNNING -> SUCCEEDED with no ErrorMessage, and on that terminal transition AWS publishes an event with source `aws.glue`, detail-type `Glue Job State Change` and a detail carrying the job name and state SUCCEEDED. An ENABLED EventBridge rule matching that pattern delivers the event to an SQS target whose queue policy allows sqs:SendMessage to Service events.amazonaws.com (conditioned on aws:SourceArn = the rule ARN), and delivers nothing at all to a sibling target queue that carries no resource policy — the permission boundary is enforced at delivery time, silently (no error is returned to anyone). The requirements are therefore: StartJobRun accepted; a terminal JobRunState reached and reported by GetJobRun; at least one message on the permissioned queue whose JSON body has detail.jobName equal to the request's job name and detail.state "SUCCEEDED"; and zero messages on the unpermissioned queue for the whole bounded absence window. Recorded behavior only for the per-run values: run id, queue/bucket/role/job names and timestamps fill the template and are not part of the requirement.
Emulator: the replay reports `Error: Check timed out after 60.0s` — no assertion in the check body is ever reached. The only progress gate before the first assertion is the StartJobRun/GetJobRun start-and-wait cycle (poll GetJobRun until JobRunState is in {SUCCEEDED, FAILED, ERROR, TIMEOUT, STOPPED}, re-starting the run only while a terminal record is FAILED with "assume role permissions" in its ErrorMessage); the whole budget is consumed inside that cycle, so the emulator never presents the run in a terminal JobRunState the client accepts. Hypothesis: the Glue job-run executor and its run-state machine do not drive a pythonshell run out of its non-terminal state (or settle it with a role-propagation ErrorMessage that keeps the client retrying), so the terminal-transition `Glue Job State Change` publication, the EventBridge rule evaluation and both SQS target reads are never exercised.
Why: a client polling GetJobRun cannot distinguish a run still executing from one that will never finish, so it hangs or times out instead of acting on an outcome. Everything gated on run completion — the `Glue Job State Change` event, rule evaluation, and the SQS target queue-policy boundary — never happens, so AWS's delivery-time permission boundary becomes unobservable: a correctly-policed target and a target missing its policy both yield an empty queue, and a deployment whose event delivery is silently broken looks identical to a healthy one. CI asserting on the negative arm passes for the wrong reason.
Fix: the Glue job-run executor and the StartJobRun/GetJobRun run-state machine in the glue service crate (the StartJobRun handler and the job-run state GetJobRun reads) — execute the job's Command.ScriptLocation, drive JobRunState through RUNNING to a terminal state with StartedOn/CompletedOn/ExecutionTime populated and ErrorMessage absent on success; plus the terminal-transition `Glue Job State Change` event publication that feeds EventBridge rule matching and SQS target delivery, and the SQS queue-policy evaluation on that delivery path so an unpermissioned target receives nothing.
Traces: emr__glue__s3.eventbridge-rule-missing-target-permission-negative (suite report: "Error: Check timed out after 60.0s").

## Evidence
Failing check (verdict: mismatch): emr__glue__s3.eventbridge-rule-missing-target-permission-negative
Replay output: `Error: Check timed out after 60.0s` — no assertion in the check body was reached.

Scenario replayed: one S3 bucket holding scripts/job.py (a Python body that prints and exits 0); an IAM role trusting glue.amazonaws.com with arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole attached plus an inline Allow on s3:GetObject/s3:ListBucket for that bucket and its keys; a Glue job with Command={Name: pythonshell, PythonVersion: 3.9, ScriptLocation: s3://<bucket>/scripts/job.py}, MaxCapacity=0.0625, Timeout=5; an ENABLED EventBridge rule with pattern {source: ["aws.glue"], detail-type: ["Glue Job State Change"], detail: {jobName: [<job>], state: ["SUCCEEDED"]}}; and two SQS queues registered as that rule's targets — target "ok" with a queue Policy allowing sqs:SendMessage to Service events.amazonaws.com conditioned on aws:SourceArn = <rule arn>, and target "broken" with no resource policy at all (the single thing broken).

Expected per AWS:
- glue:StartJobRun accepted (returns JobRunId); glue:GetJobRun converges on terminal JobRunState "SUCCEEDED" with no ErrorMessage.
- sqs:ReceiveMessage on the "ok" queue yields at least one message whose JSON body has detail.jobName == the job name from the request and detail.state == "SUCCEEDED".
- sqs:ReceiveMessage on the "broken" queue yields zero messages for the whole bounded absence window; no error is surfaced anywhere — the refusal is a silent non-delivery.

Actual from the emulator: the start-and-wait cycle over StartJobRun/GetJobRun never yields a terminal JobRunState the client accepts, the 60 s budget expires inside it, and neither the positive delivery nor the negative absence is ever observed.

## Steps to Reproduce
Boot the emulator and replay emr__glue__s3.eventbridge-rule-missing-target-permission-negative from suite simparity-behavioral-aws-v1, or by hand:
1. s3:CreateBucket B (with CreateBucketConfiguration.LocationConstraint outside us-east-1); s3:PutBucketTagging; s3:PutObject B/scripts/job.py with a trivially succeeding Python body (print('ok')).
2. iam:CreateRole R with AssumeRolePolicyDocument {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"glue.amazonaws.com"},"Action":"sts:AssumeRole"}]}; iam:AttachRolePolicy arn:aws:iam::aws:policy/service-role/AWSGlueServiceRole; iam:PutRolePolicy allowing s3:GetObject/s3:ListBucket on arn:aws:s3:::B and arn:aws:s3:::B/*.
3. glue:CreateJob(Name=J, Role=<R arn>, Command={Name:'pythonshell', ScriptLocation:'s3://B/scripts/job.py', PythonVersion:'3.9'}, MaxCapacity=0.0625, Timeout=5).
4. events:PutRule(Name=Rl, State='ENABLED', EventPattern={source:['aws.glue'], detail-type:['Glue Job State Change'], detail:{jobName:[J], state:['SUCCEEDED']}}).
5. sqs:CreateQueue twice. On the 'ok' queue, sqs:SetQueueAttributes with a Policy allowing sqs:SendMessage to Service events.amazonaws.com conditioned on aws:SourceArn = <Rl arn>; leave the 'broken' queue with no policy. events:PutTargets(Rule=Rl, Targets=[{Id:'broken', Arn:<broken queue arn>}, {Id:'ok', Arn:<ok queue arn>}]).
6. glue:StartJobRun(JobName=J), then poll glue:GetJobRun(JobName=J, RunId=<id>) until JobRunState is in {SUCCEEDED, FAILED, ERROR, TIMEOUT, STOPPED}. AWS: SUCCEEDED, no ErrorMessage. Emulator: no accepted terminal JobRunState is ever observed and the 60 s budget expires here.
7. sqs:ReceiveMessage(MaxNumberOfMessages=5, WaitTimeSeconds=2) on the 'ok' queue. AWS: a matching event (body detail.jobName == J, detail.state == 'SUCCEEDED'). Not reached today.
8. sqs:ReceiveMessage on the 'broken' queue for the full bounded absence window. AWS: zero messages. Not reached today.

## Resolution

Cause 1 is DECLINED: the run DOES settle, and every observation the check is for is served.

The cause as stated — "a pythonshell job run never becomes observable in a terminal
JobRunState ... the whole budget is consumed inside that cycle" — does not hold at this
commit. The replay itself now places the cut-off past that cycle: the unit's divergence is
reported on the check's queue-draining helper (`_receive_all#38`, `resp =
sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=5, WaitTimeSeconds=2)`), which
the check reaches only after the start-and-poll cycle has handed it a terminal state. The
check's own terminal-state assertion is a separate recorded cause of the same check
(`...|run#31|AssertionError|assert final_state == "SUCCEEDED"`, carried by open issue
`20261029T175551Z-glue-job-runs-reached-through-the-emr-glue.md`), and the replay reports no
failure on it — the unit diverges on a timeout and on nothing else. The same check's earlier
filings bind the same tail (`_receive_all#38` on the receive, and `run#38` on
`broken_received.extend(_receive_all(sqs, broken_queue_url))`), so all three recorded keys
sit inside the fixed-duration window the client holds on the two queues, and which statement
the 60 s harness budget lands on varies between runs.

What this emulator actually serves for the scenario, measured end to end over the whole
assembled router with request authentication on: `StartJobRun` is accepted, the run is
reported in flight on the read that follows it, and it comes to rest in `SUCCEEDED` with
`StartedOn`, `CompletedOn` and `ExecutionTime` populated and no `ErrorMessage`; the
`Glue Job State Change` publication reaches EventBridge, the ENABLED rule matches it, and the
delivery lands exactly once on each target queue whose own policy admits
`events.amazonaws.com` the send for the invoking rule and never on the sibling queue that
carries no resource policy. Collapsing every clock span of the service to a fraction of its
value does not move the check's cut-off (recorded in
`issues/things-that-now-work/20261125T182525Z-emr-glue-s3-2-net-new-causes-a--r2.md`, same
check), so the remaining gap is the check's own client-side tail and not this emulator's
clock: the two spans a run's lifecycle is owed are 3 s each, and an empty long poll answers
after the `WaitTimeSeconds` the consumer asked for, both of which are the behaviour AWS has.

Pinned, through the consumer's OWN access pattern — a long-poll `ReceiveMessage`
(`MaxNumberOfMessages` 5, `WaitTimeSeconds` 2) draining each target queue and further rounds
of polls over an absence window counted in rounds — by
`core/router/tests/all/glue_job_state_change_long_poll_drain.rs`, beside the suites that
already cover the policy table and the publication itself
(`core/router/tests/all/glue_job_state_change_delivery_per_queue_policy.rs`,
`core/router/tests/all/emr_cluster_and_glue_run_converge_on_one_emulator.rs`,
`services/service-com-amazonaws-glue-awsglue/tests/all/job_run_state_change_events.rs`).
