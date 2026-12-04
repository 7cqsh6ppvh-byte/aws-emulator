Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Issue-Key: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative|run#18|Timeout|time.sleep(5)
Issue-Commit: f5c9921c7c34073d7cbcc8e505dbb93f9897ab19

# lambda__s3__sqs: the disabled-event-source-mapping negative reaches no verdict — the mapping's delivery calibration never completes, so neither the disabled window nor the re-enable backlog delivery is observed

> _Note: this issue was identified against the code base at commit `f5c9921c7c34073d7cbcc8e505dbb93f9897ab19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
ONE root cause (Cause 1 of 1), grounded in the one failing behavioral check under the suite heading `### lambda__s3__sqs` that the report marks neither "ALREADY FILED" nor "OWNED by" (the three other failures under that heading are OWNED by 20261109T185037Z-lambda-s3-sqs-2-net-new-causes-s3-presigned-urls-are.md and are skipped).

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and every crate behind this heading (services/service-com-amazonaws-lambda-awsgirapiservice, services/service-com-amazonaws-s3-amazons3, services/service-com-amazonaws-sqs-amazonsqs) is in the bootstrapped set and answering (CreateBucket, CreateRole, CreateQueue, CreateFunction and CreateEventSourceMapping were all served in this check). Composite headings never join the gate's crate tokens by exact equality, so the heading was resolved to its component crates, all bootstrapped. Filed as a fidelity finding.

HONEST SCOPE: the check ends with `Error: Check timed out after 60.0s` — the harness budget ended with no assertion graded — so what is grounded is that the contract is not observable against this emulator, not a specific wrong value. The check is deliberately built so that a measured POSITIVE delivery latency comes first and sizes the later absence window; it is inside that calibration that the run is cut off. Open issues 20261126T113031Z-lambda-pipes-sqs-an-sqs-event-source-mapping--r2.md and 20261130T074948Z-lambda-sqs-stepfunctions-an-enabled-sqs-event-source--r2.md describe the same family under OTHER headings and carry other replay keys; neither covers this check.

Cause 1 of 1 — an enabled SQS event source mapping's delivery is never observed, so the disabled-mapping negative and the re-enable backlog delivery are both ungraded. Failing check id: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative.

AWS:      Smithy (com.amazonaws.lambda) models CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, 202) and UpdateEventSourceMapping, with GetEventSourceMapping reporting State; the delivery behavior itself is recorded behavior only. On AWS, a mapping created Enabled over an SQS queue reaches State "Enabled" and a sent message is received, invoked and deleted within a short, measurable latency (the check measures exactly that and uses it to size what follows); UpdateEventSourceMapping(Enabled=false) moves the mapping through "Disabling" to State "Disabled", after which a message sent to the queue is NOT delivered for a window several times that measured latency and stays in the queue; UpdateEventSourceMapping(Enabled=true) returns the mapping to "Enabled" and the message queued while it was disabled is then delivered — the function reports it (here by writing a report object into the S3 bucket).
Emulator: the check is cut off at the 60 s budget with no assertion graded. Its first graded stage is the calibration delivery over an Enabled mapping, so the budget ended before any message was ever delivered; the disabled-state transition, the absence window, the queue-retention check and the re-enable backlog delivery were never reached. Hypothesis (neither the model nor the recording states it): the SQS event-source poller does not receive-and-invoke on an Enabled mapping, so the Enabled/Disabled distinction has no observable effect at all.
Why:      disabling a mapping is the standard way to pause a consumer (for a deploy, an incident, or a poison-message investigation) and re-enabling it is expected to drain what accumulated. A client sees a mapping it can create, disable and re-enable while nothing is ever processed in any of those states — no error, no dead letter — and the negative assertion "a disabled mapping delivers nothing" is vacuously satisfied, so a mapping that wrongly kept polling while Disabled would look identical.
Fix:      the SQS event-source poller in the lambda crate — receive/invoke/delete on a mapping in State "Enabled", the Enabled/Disabling/Disabled state machine behind UpdateEventSourceMapping, and resumption of polling (including messages queued while disabled) when the mapping is re-enabled.

Traces:   lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative. Bucket, queue, role and function names, the report prefix and the account id are per-run values.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 1739/1931 passed, 90.1%). The report lists this check under `### lambda__s3__sqs`; the heading's other failures are OWNED and skipped.

#### [mismatch] lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative
  Error: Check timed out after 60.0s

Expected (AWS): with an S3 bucket, an execution role, an SQS queue and a function whose handler writes a report object under REPORT_PREFIX, CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName=<fn>, BatchSize=1, Enabled=true) reaches State "Enabled" and a sent message is processed within a measurable latency (the calibration); UpdateEventSourceMapping(Enabled=false) reaches State "Disabled"; a message sent then is not processed for a window sized from that measured latency and remains in the queue; UpdateEventSourceMapping(Enabled=true) reaches "Enabled" again and that queued message is then processed, its report object appearing in the bucket.

Actual (emulator): the run is cut off at the 60 s budget inside the calibration stage — no message is ever processed and no report object is ever written, so the disabled-window negative, the queue-retention check and the re-enable backlog delivery are all ungraded.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator).
2. Re-replay the check id in trace_ids with enough wall clock that the 60 s per-check cut-off is not what ends the run (the check sizes its absence window from a measured delivery latency).
3. Or directly: s3:CreateBucket; iam:CreateRole for lambda with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the queue and s3:PutObject on the bucket; sqs:CreateQueue; lambda:CreateFunction with REPORT_BUCKET/REPORT_PREFIX env and a handler that writes one report object per record; lambda:CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName=<fn>, BatchSize=1, Enabled=true).
4. SendMessage and time how long the report object takes to appear.
   Expected: it appears within a short latency.
   Actual: it never appears.
5. lambda:UpdateEventSourceMapping(UUID, Enabled=false), poll GetEventSourceMapping for State "Disabled", SendMessage again and watch for several times that latency.
   Expected: no report object, and GetQueueAttributes still shows the message queued.
6. lambda:UpdateEventSourceMapping(UUID, Enabled=true), poll for State "Enabled".
   Expected: the message queued while disabled is now processed and its report object appears.
   Actual: none of steps 4-6 is observable because no delivery ever happens.
