Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Issue-Key: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative|run#30|Timeout|time.sleep(2)
Issue-Commit: 37c21e95fc93cb78daa94e043fb2d45ec94bc463

# lambda__pipes__sqs: the disabled-SQS-event-source-mapping negative reaches no verdict — an Enabled mapping never invokes its function, so the calibration delivery, the disabled window and the re-enable backlog are all ungraded

> _Note: this issue was identified against the code base at commit `37c21e95fc93cb78daa94e043fb2d45ec94bc463`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
ONE net-new root cause (Cause 1 of 1), grounded in the only failing behavioral check under the suite heading `### lambda__pipes__sqs` that the replay report marks neither "ALREADY FILED" nor "OWNED by" (the two other failures under that heading are OWNED by 20261205T022742Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r4.md and 20261206T170621Z-lambda-pipes-sqs-the-under-permissioned-pipe-negative.md and are skipped).

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and every crate behind this composite heading (services/service-com-amazonaws-lambda-awsgirapiservice, services/service-com-amazonaws-pipes-pipes, services/service-com-amazonaws-sqs-amazonsqs) is in the bootstrapped set and was answering during this check (CreateRole, AttachRolePolicy, CreateQueue, CreateFunction, CreateEventSourceMapping, SendMessage all served). A composite heading never joins the gate's crate tokens by exact equality, so the heading was resolved to its component crates, all bootstrapped. Filed as a fidelity finding.

HONEST SCOPE: the check ends with `Error: Check timed out after 60.0s` — the harness budget ended with no assertion graded — so what is grounded is that the Enabled/Disabled contract of an SQS event source mapping is not observable against this emulator, not one specific wrong field value. The check is built so that a MEASURED positive delivery latency comes first (it sizes the later absence window), and the run is cut off inside that calibration leg.

Cause 1 of 1 — an SQS event source mapping in State "Enabled" never receives-and-invokes, so the warm-up (positive-control) delivery never happens and the disabled-mapping negative plus the re-enable backlog delivery are never reached. Failing check id: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative.

AWS:      Smithy (com.amazonaws.lambda, services/service-com-amazonaws-lambda-awsgirapiservice) models CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, 202; input FunctionName @required, EventSourceArn, Enabled, BatchSize @range 1..10000; output EventSourceMappingConfiguration with UUID, State, StateTransitionReason, LastProcessingResult), UpdateEventSourceMapping (PUT /2015-03-31/event-source-mappings/{UUID}, 202; input UUID @required @length 36, Enabled) and GetEventSourceMapping (GET /2015-03-31/event-source-mappings/{UUID}, 200), errors InvalidParameterValueException(400) / ResourceConflictException(409) / ResourceInUseException(400) / ResourceNotFoundException(404) / TooManyRequestsException(429). The State machine values and the delivery behavior itself are recorded behavior only: on AWS a mapping created with Enabled=true over an SQS queue reaches State "Enabled", and a message sent to that queue is received, delivered to the function as an SQS-record envelope ({"Records":[{"body": ...}]}) and deleted from the queue within a short, measurable latency; UpdateEventSourceMapping(Enabled=false) moves the mapping through "Disabling" to "Disabled", after which a message sent to the queue is NOT delivered for a window several times that measured latency and remains on the queue (receivable directly with ReceiveMessage); UpdateEventSourceMapping(Enabled=true) returns State to "Enabled" and the message queued while it was disabled is then delivered. No error is modelled or recorded anywhere on this path — the whole contract is observable only through delivery.
Emulator: verdict `mismatch`, whole detail `Error: Check timed out after 60.0s`. The check's first blocking wait — the warm-up delivery over an Enabled mapping, with its own 60 s budget — never completed: the forwarding function's report never appeared on the results queue. Therefore none of the later stages was reached: the Disabled state transition, the 45 s poller-drain window, the absence assertion for the message sent while disabled, the ReceiveMessage check that the message is still on the source queue, and the re-enable delivery of that same message. Hypothesis (neither the model nor the recording states it): the SQS event-source poller does not receive-and-invoke for a mapping in State "Enabled" at all, so the Enabled/Disabled distinction has no observable effect and the negative assertion is only vacuously satisfied.
Why:      disabling an event source mapping is the standard way to pause a consumer (a deploy, an incident, a poison-message investigation) and re-enabling it is expected to drain the backlog. A client gets a mapping it can create, read back as Enabled, disable, and re-enable while nothing is ever processed in any state — no error, no dead-letter, no LastProcessingResult signal. A mapping that wrongly kept polling while Disabled would be indistinguishable from this emulator's behavior, so the safety property the API exists to provide cannot be verified.
Fix:      the SQS event-source poller in the lambda crate — receive/invoke/delete for a mapping in State "Enabled" (including the SQS-record envelope handed to the function and honouring the queue's VisibilityTimeout), the Enabled/Disabling/Disabled state machine behind UpdateEventSourceMapping and what GetEventSourceMapping reports for it, and the resumption of polling (draining messages enqueued while disabled) when the mapping is re-enabled.

ALREADY-OPEN, NOT ATTRIBUTED TO THIS CHECK: 20261204T203123Z-lambda-s3-sqs-the-disabled-event-source-mapping.md is the same scenario under the `lambda__s3__sqs` heading, and 20261130T074948Z-lambda-sqs-stepfunctions-an-enabled-sqs-event-source--r2.md, 20261130T221842Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria--r2.md and 20261206T034740Z-events-lambda-sqs-the-cli-delete-event-source.md describe the same never-delivering-SQS-mapping family under other headings. None of them carries this check's replay key, so it is filed here against its own signature; a fixer closing this cause should close those together.

Traces:   lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative. The generated role/function/queue names, the marker bodies, the account id and the measured latencies are per-run values and are not part of the requirement.

## Evidence
Cause 1 — lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 181/189 passed, 95.8%, 8 mismatched). Report heading: `### lambda__pipes__sqs`.

#### [mismatch] lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative
  Error: Check timed out after 60.0s

Setup (per the check): an SQS source queue created with Attributes VisibilityTimeout=30 and a results queue; an IAM role trusted by lambda.amazonaws.com with AWSLambdaBasicExecutionRole + AWSLambdaSQSQueueExecutionRole attached plus an inline statement allowing sqs:SendMessage on the results queue; a python3.12 function (Timeout=10) whose handler forwards each record's `body` to RESULTS_QUEUE_URL and returns {"batchItemFailures": []}; lambda:CreateEventSourceMapping(FunctionName=<fn arn>, EventSourceArn=<source queue arn>, BatchSize=1, Enabled=true), polled until GetEventSourceMapping reports State "Enabled".

Expected (AWS), in order:
1. get_function_configuration reports Timeout 10 and GetQueueAttributes reports VisibilityTimeout 30 (VisibilityTimeout >= function Timeout, the AWS requirement for an SQS mapping).
2. Warm-up: SendMessage to the source queue -> the forwarder's JSON report carrying that exact body appears on the results queue within 60 s; the elapsed time is the measured delivery latency.
3. UpdateEventSourceMapping(UUID, Enabled=false) -> GetEventSourceMapping State becomes "Disabled" within 60 s.
4. After a fixed 45 s poller drain, SendMessage a second marker -> for max(60 s, 3x the measured latency) that marker NEVER appears in any report on the results queue.
5. ReceiveMessage(source queue, MaxNumberOfMessages=1, WaitTimeSeconds=5, VisibilityTimeout=5) -> the second marker IS returned, i.e. it is still on the source queue, unconsumed.
6. UpdateEventSourceMapping(UUID, Enabled=true) -> State "Enabled" within 60 s, and the marker queued while disabled is then delivered: a report containing it appears on the results queue within 60 s.

Actual (emulator): the run is terminated at the 60 s harness cap during step 2 — no report ever arrived on the results queue for the warm-up message, so no delivery latency could be measured and steps 3-6 were never executed. No error was returned by CreateQueue, CreateRole, CreateFunction, CreateEventSourceMapping or SendMessage; the mapping did reach State "Enabled". What this establishes: no delivery through an Enabled SQS event source mapping was observed on this emulator, and consequently the Disabled-window negative, the queue-retention assertion and the re-enable backlog delivery are ungraded. What it does not establish: which component swallows the message (hence the Hypothesis label) and whether a Disabling/Disabled transition is reported at all.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator) and observe the check id in trace_ids fail with `Error: Check timed out after 60.0s`.
2. Or directly against a booted emulator:
   a. sqs:CreateQueue(QueueName=<src>, Attributes={VisibilityTimeout: "30"}); sqs:CreateQueue(QueueName=<results>); read both QueueArn/QueueUrl.
   b. iam:CreateRole trusted by lambda.amazonaws.com; attach arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole and arn:aws:iam::aws:policy/service-role/AWSLambdaSQSQueueExecutionRole; put an inline policy allowing sqs:SendMessage on the results queue ARN.
   c. lambda:CreateFunction(Runtime=python3.12, Handler=index.handler, Timeout=10, Environment={RESULTS_QUEUE_URL: <results url>}, Code.ZipFile=a handler that forwards each record's `body` to RESULTS_QUEUE_URL); wait for the function to be Active.
   d. lambda:CreateEventSourceMapping(FunctionName=<fn arn>, EventSourceArn=<src arn>, BatchSize=1, Enabled=true); poll lambda:GetEventSourceMapping(UUID) until State == "Enabled".
3. sqs:SendMessage(QueueUrl=<src>, MessageBody="warm-1"); long-poll the results queue.
   Expect: a report containing "warm-1" within a short, measurable latency.
   Observe: nothing ever arrives; the run is cut at the 60 s cap.
4. Once step 3 works: lambda:UpdateEventSourceMapping(UUID, Enabled=false); poll GetEventSourceMapping(UUID) for State "Disabled" (expect a "Disabling" -> "Disabled" progression).
5. Wait ~45 s for pollers to drain, then sqs:SendMessage(QueueUrl=<src>, MessageBody="blocked-1") and drain the results queue for max(60 s, 3x the step-3 latency).
   Expect: "blocked-1" NEVER appears.
6. sqs:ReceiveMessage(QueueUrl=<src>, MaxNumberOfMessages=1, WaitTimeSeconds=5, VisibilityTimeout=5).
   Expect: "blocked-1" is returned — it is still on the queue.
7. lambda:UpdateEventSourceMapping(UUID, Enabled=true); poll for State "Enabled".
   Expect: "blocked-1" is now delivered and its report appears on the results queue.
Re-replay the check id in trace_ids with enough wall clock that the 60 s per-check cut-off is not what ends the run.
