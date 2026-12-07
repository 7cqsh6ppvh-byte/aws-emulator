Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative
Issue-Key: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative|run#23|Timeout|resp = sqs.receive_message(QueueUrl=denied_url, MaxNumberOfMessages=10, WaitTimeSeconds=10)
Issue-Commit: 8f9ef22d471065ba1c4ccee93246e281180e69ab

# athena__glue__s3: a Glue job run's state change is never published to the default EventBridge bus, so a rule matching "Glue Job State Change" delivers nothing to its SQS target

> _Note: this issue was identified against the code base at commit `8f9ef22d471065ba1c4ccee93246e281180e69ab`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartJobRun

## Description
ONE cause, grounded in one athena__glue__s3 check. The divergence is in GLUE (a bootstrapped service that answers), not in Athena or S3: no Athena call is reached. The open issue 20261102T114851Z-athena-glue-s3-a-glue-job-run-reached.md covers the SEPARATE defect that a job run does not execute its script, and it names two other checks and neither this one; this check does not need the run to succeed (it expects JobRunState FAILED), so that issue does not cover this cause.

Cause 1 of 1: a Glue job-run state transition emits no service event onto the account's default EventBridge bus, so an enabled rule whose EventPattern matches {"source": ["aws.glue"], "detail-type": ["Glue Job State Change"], "detail": {"jobName": [...], "state": ["FAILED"]}} never fires and its permitted SQS target receives no message.
Failing check ids for this cause: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative.

AWS: not in the Smithy model — AWS documents Glue's EventBridge integration rather than modelling it, so this is documented-AWS/recorded behavior only. AWS Glue publishes a "Glue Job State Change" event (source "aws.glue", detail-type "Glue Job State Change", detail carrying at least jobName, severity, state, jobRunId and message) to the account's DEFAULT event bus each time a job run changes state, including the transition into FAILED. EventBridge then evaluates enabled rules against it and delivers the matched event to each target of events:PutTargets. For an SQS queue target, delivery succeeds only when the queue's resource policy allows sqs:SendMessage to Principal Service events.amazonaws.com (here additionally conditioned on ArnEquals aws:SourceArn = the rule ARN); a target queue WITHOUT such a policy is dropped SILENTLY — PutTargets still returns success and no error surfaces — which is exactly the asymmetry the check asserts. The same Glue API (Smithy: StartJobRun -> JobRunId; GetJobRun.JobRun.JobRunState reaching the terminal FAILED for a script that exits non-zero) is the trigger. The emulator already implements this publishing pattern elsewhere: the athena crate's StartQueryExecution documents that "the state the submission put the execution in is published onto the account's default EventBridge bus, and the states it reaches afterwards are published as they fall due, with no further call from anybody"; Glue's job-run state machine owes the same.

Emulator: the check completes every control-plane call (bucket, role, pythonshell job whose script is "import sys\nsys.exit(1)", two SQS queues, events:PutRule, events:TagResource, sqs:SetQueueAttributes with the events.amazonaws.com policy on the allowed queue, events:PutTargets with both targets) and then hangs waiting for the event: the check is killed by its budget — "Check timed out after 60.0s". Everything before the wait is prompt API traffic and the run reaches a terminal state on a 10 s poll, so the only step that can consume the remaining budget is _wait_for_matching_message, which long-polls sqs:ReceiveMessage on the ALLOWED queue for up to 180 s for a body whose detail.jobName is the job. No such message ever arrives. Hypothesis (not stated by the model or the recording): the glue crate's job-run state machine publishes nothing onto the default bus — StartJobRun's documented behavior in services/service-com-amazonaws-glue-awsglue/src/ops/start_job_run.rs describes recording the run and executing its script and mentions no event publication, unlike Athena's query-state publishing. EventBridge-to-SQS delivery itself is exercised and passing elsewhere in this suite (the athena__events__sqs check passes), which points at the missing Glue-side emission rather than at the rule/target path.

Why: every event-driven Glue workflow is silently dead. A client that wires "notify me when this ETL job fails" through EventBridge gets a rule that matches nothing, with no error anywhere to tell it so: PutRule and PutTargets both succeed and the job run does reach FAILED, yet no notification is ever delivered. Negative permission tests are also worthless here, because the un-permitted queue receiving nothing is indistinguishable from the permitted queue receiving nothing — so an emulator user cannot tell a correctly-enforced queue policy from a bus that publishes no events at all.

Fix: the Glue job-run state machine in the glue service crate (services/service-com-amazonaws-glue-awsglue/src/ops/start_job_run.rs and the owed-run/state-transition code it calls in services/service-com-amazonaws-glue-awsglue/src/state.rs) — publish a "Glue Job State Change" event (source "aws.glue", detail-type "Glue Job State Change", detail {jobName, severity, state, jobRunId, message}) onto the account's default EventBridge bus as each run transition falls due, with no further call from the client, the way the athena crate already publishes query-execution state. The EventBridge side must keep dropping the target whose queue policy does not allow events.amazonaws.com sqs:SendMessage silently, with PutTargets still succeeding.

Traces: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative.

## Evidence
Expected (AWS): after the pythonshell job run reaches JobRunState FAILED, the rule matching {"source":["aws.glue"],"detail-type":["Glue Job State Change"],"detail":{"jobName":[<job>],"state":["FAILED"]}} delivers one message to the SQS target whose queue policy allows Principal Service events.amazonaws.com sqs:SendMessage; its body parses to detail.jobName == <job> and detail.state == "FAILED". The target queue with no such policy receives nothing and PutTargets still succeeds.
Actual (emulator): no message is ever delivered to the PERMITTED queue. The check exhausts its budget inside the ReceiveMessage wait for that event and is reported as: athena__glue__s3.glue-job-failed-event-missing-target-permission-negative — "Check timed out after 60.0s". (The wait is _wait_for_matching_message, timeout_s=180, long-polling the allowed queue; every call before it is prompt control-plane traffic.) The job name, queue URLs and rule ARN are per-run values, not part of the requirement; the fixed parts are the event's source "aws.glue", its detail-type "Glue Job State Change" and the detail members jobName/state.

## Steps to Reproduce
1. s3:CreateBucket; iam:CreateRole trusting glue.amazonaws.com and attach AWSGlueServiceRole plus an inline s3 policy for the bucket.
2. s3:PutObject a script whose body is "import sys\nsys.exit(1)\n"; glue:CreateJob with Command {Name: pythonshell, ScriptLocation: that object, PythonVersion: "3.9"}, MaxCapacity 0.0625, Timeout 5.
3. sqs:CreateQueue twice ("denied" and "allowed"); read QueueArn for each with sqs:GetQueueAttributes.
4. events:PutRule Name=<rule> State=ENABLED EventPattern={"source":["aws.glue"],"detail-type":["Glue Job State Change"],"detail":{"jobName":[<job>],"state":["FAILED"]}}.
5. sqs:SetQueueAttributes on the ALLOWED queue only, Policy allowing Principal Service events.amazonaws.com sqs:SendMessage on that queue ARN with Condition ArnEquals aws:SourceArn=<rule ARN>.
6. events:PutTargets on the rule with both queue ARNs as targets "denied" and "allowed" — it succeeds.
7. glue:StartJobRun and poll glue:GetJobRun until JobRunState is terminal; it reaches FAILED.
8. sqs:ReceiveMessage (MaxNumberOfMessages=10, WaitTimeSeconds=10) in a loop on the ALLOWED queue: on AWS a Glue Job State Change body for that job arrives; here nothing ever arrives and the wait runs to its deadline.
9. Then poll the DENIED queue for ~45 s: it must stay empty on AWS too — so with no event published at all, the permitted and the un-permitted queue are indistinguishable.
