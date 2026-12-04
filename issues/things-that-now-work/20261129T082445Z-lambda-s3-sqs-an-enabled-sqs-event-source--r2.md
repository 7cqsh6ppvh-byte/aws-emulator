Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Issue-Key: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative|run#18|Timeout|time.sleep(5)
Issue-Commit: 564800c116fe087f7a6dae9fc20c1a83c204468d

# lambda__s3__sqs: an Enabled SQS event source mapping never delivers its first message, so the disabled-mapping negative scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `564800c116fe087f7a6dae9fc20c1a83c204468d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an SQS event source mapping created Enabled never invokes the function, so the check's calibration delivery — the measurement every later absence is sized from — never happens.
AWS: Smithy (service-com-amazonaws-lambda-awsgirapiservice): CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName, BatchSize, Enabled=true) returns a mapping that polls the queue and invokes the function per batch; UpdateEventSourceMapping(Enabled=false) moves it to State "Disabled", after which a message sent while it is disabled is not delivered, and re-enabling the mapping delivers that same still-queued message. The check's absence window is sized from the latency it first measures on this same wiring (never a guessed sleep), so the positive calibration delivery is a precondition of the negative claim.
Emulator: the mapping is created Enabled, one message is sent, and the check polls the function's report objects in S3 for up to 90 s; the message is never processed and the check is killed at the suite's 60 s cap at the calibration step, before the mapping is ever disabled. Nothing about the disabled/re-enabled semantics is exercised.
Why: a client wiring an SQS queue to a Lambda through an event source mapping gets a mapping that reports Enabled and consumes nothing — messages accumulate and the function never runs. Because no delivery ever occurs, a wrongly-delivered message while the mapping is Disabled would also be invisible.
Fix: the Lambda event-source-mapping poller for SQS sources in the lambda service — it must receive from the queue, invoke the function with the batch and delete the messages on success, and must stop/resume with the mapping's Enabled state.
Traces: lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative.
Related open issues (neither carries this check): 20261029T072224Z-lambda-s3-sqs-an-sqs-event-source-mapping.md and 20261025T022656Z-lambda-s3-sqs-sqs-event-source-mappings-never.md record the same never-consuming mapping on other lambda__s3__sqs checks; 20261126T113031Z-lambda-pipes-sqs-an-sqs-event-source-mapping--r2.md owns the identically named check in the lambda__pipes__sqs group.

## Evidence
Suite report, ### lambda__s3__sqs:
[mismatch] lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Error: Check timed out after 60.0s
Check body (lines 67059-67082): bucket + role + queue + function created, then _create_esm(..., batch_size=1, enabled=True); a calibration message is sent and _poll_reports(..., timeout_s=90) waits for a report object whose records contain that body, asserting "calibration message was never delivered while the ESM was enabled; an absence measured against this pipeline would prove nothing".
Expected: the calibration message is delivered while the mapping is Enabled (and the measured latency then sizes the absence window after update_event_source_mapping(Enabled=False)).
Actual: no report object ever contains the message; the check is killed at the 60 s cap during calibration, never reaching the disable/re-enable legs.

## Steps to Reproduce
1. Create an S3 bucket, an execution role, and an SQS queue.
2. Create a Lambda whose handler writes one report object per batch into the bucket under reports/.
3. CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName=<fn>, BatchSize=1, Enabled=true).
4. SendMessage a marker body and poll s3 ListObjectsV2/GetObject under reports/ for a record whose body is that marker. AWS produces the report within seconds; the emulator produces none.
5. (Unreached in the emulator) UpdateEventSourceMapping(Enabled=false), wait for State "Disabled", send a second marker: AWS delivers nothing until the mapping is re-enabled, then delivers that queued message.

## Resolution

Cause 1 is DECLINED as a per-run value, and the one emulator-side contribution to that value —
the latency of the FIRST delivery through a freshly created function — is fixed.

Declined, because the whole of this report's evidence is one wall-clock duration ("Check timed
out after 60.0s", with no assertion reached): no status, error code, message or member of the
create/calibrate/pause/resume sequence differs, and the delivery the cause calls impossible is
served. Measured on this tree, in the configuration the report describes (an S3 bucket, an SQS
queue, a least-privilege execution role written with IAM's own `CreateRole`/`PutRolePolicy`, a
`python3.12` function created from a real .zip whose handler writes one report object per
record, and `CreateEventSourceMapping(BatchSize=1, Enabled=true)`): the function settles into
`Active` in ~0.54 s, the created mapping into `Enabled` in ~0.52 s, the calibration message is
reported in ~1.2 s, `Enabled=false` settles in ~0.52 s with the message sent afterwards left
WAITING on the queue and nothing reported for it, `Enabled=true` settles in the same span and
hands exactly that withheld message over, and every message after the first is reported in
~0.06 s. The whole four-leg contract costs this emulator about 3.5 s in process, and 10.7 s
against the emulator a client STARTS — over TLS with request authentication on, including that
suite's own 5-second quiet window
(`core/router/tests/all/lambda_sqs_mapping_enabled_gate_on_a_started_emulator.rs`). What is
left of the check's one-minute budget is spent by its own host-side sequence (its `time.sleep(5)`
granularity and the windows it samples an absence over), not inside the emulator.

What DID reproduce while tracing it, and is fixed here, is a latency defect on exactly the path
the report names. The half of an execution environment that reads no function's configuration —
the interpreter, the narrowing of its native surface and this emulator's own runtime — is stood
up while a function is being provisioned, so that the first invocation pays its own
initialization alone. Standing it up takes ~1.4 s, while the provisioning window the function
reports it in closes after ~0.5 s: the first delivery to a function that already reported
`Active` therefore found nothing standing and built a SECOND interpreter of its own beside the
one this process was still building for it — two builds on the host, and a first delivery of
~2.5 s instead of ~1.2 s. A blank environment is now reachable from the instant it is asked for
rather than from the instant it stands, so an invocation that arrives while that build is in
flight is handed to it and waits for what is left of the one build
(`services/.../src/state/execution/warm_pool.rs`). Measured after the change: the first
delivery of a mapping created as soon as its function reported ready takes 1.15 s and joins the
build its own provisioning started.

Pinned by `services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/first_run_joins_its_environment_build.rs`
(the first `Invoke` of a function that reports `Active`, made as soon as it reports it and once
the environment stands) and
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/zz_timing_probe.rs` (the same
rule over a queue mapping's first delivery, with nothing waiting for the environment). Neither
asserts a span: what they read is which environment served the run and what the handler was
handed.

RESIDUAL, recorded rather than left implicit: a replay of
`lambda__s3__sqs.sqs-esm-disabled-mapping-no-invocation-negative` still ends in "Check timed out
after 60.0s" at the check's own `time.sleep(5)`. No call of the sequence is refused or answered
wrongly.

