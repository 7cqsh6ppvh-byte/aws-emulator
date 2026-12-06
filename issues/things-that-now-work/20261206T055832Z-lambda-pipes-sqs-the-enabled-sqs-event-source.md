Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative
Issue-Key: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative|run#30|Timeout|time.sleep(2)
Issue-Commit: e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72

# lambda__pipes__sqs: the Enabled SQS event source mapping never delivers, so the disabled-mapping negative and the re-enable backlog delivery reach no verdict

> _Note: this issue was identified against the code base at commit `e14ca395aac5e1aad60bfe1ef7948ccc8cf51b72`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
ONE root cause (Cause 1 of 1), grounded in the only failing behavioral check under the suite heading `### lambda__pipes__sqs` that the report marks neither "ALREADY FILED" nor "OWNED by" (the two other failures under that heading are OWNED by 20261205T022742Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r4.md and 20261204T105900Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes-a851af.md and are skipped).

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and every crate behind this composite heading (services/service-com-amazonaws-lambda-awsgirapiservice, services/service-com-amazonaws-pipes-pipes, services/service-com-amazonaws-sqs-amazonsqs) is in the bootstrapped set and answering (CreateQueue, GetQueueAttributes, CreateRole, AttachRolePolicy, PutRolePolicy, CreateFunction, GetFunctionConfiguration, CreateEventSourceMapping and GetEventSourceMapping were all served in this check). A composite heading never joins the gate's crate tokens by exact equality, so it was resolved to its component crates, all bootstrapped. Filed as a fidelity finding.

HONEST SCOPE: the check ends with `Error: Check timed out after 60.0s` — the harness budget ended with no assertion on the disabled window graded — so what is grounded is that the Enabled/Disabled contract of an SQS event source mapping is not observable against this emulator, not one specific wrong field value. The check is deliberately built so a measured POSITIVE delivery latency (the warm-up) comes first and sizes the later absence window; the run is cut off inside that calibration. Open issue 20261204T203123Z-lambda-s3-sqs-the-disabled-event-source-mapping.md describes the same family under the heading `lambda__s3__sqs` and carries that check's replay key; it does not cover this check (different heading, different replay key), and open issues 20261130T074948Z-lambda-sqs-stepfunctions-an-enabled-sqs-event-source--r2.md and 20261130T221842Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria--r2.md likewise carry other keys.

Cause 1 of 1 — an Enabled SQS event source mapping never receives-and-invokes, so neither the Disabled-window negative nor the re-enable backlog delivery is graded. Failing check id: lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative.

AWS:      Smithy (com.amazonaws.lambda): CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, 202), UpdateEventSourceMapping (PUT /2015-03-31/event-source-mappings/{UUID}, 202, input member `Enabled` of shape Enabled/boolean), GetEventSourceMapping (GET /2015-03-31/event-source-mappings/{UUID}, 200) — all three return EventSourceMappingConfiguration carrying `State`, `StateTransitionReason` and `LastProcessingResult` (String, value vocabulary prose-only in the model). The delivery semantics themselves are recorded behavior only. On AWS, a mapping created with Enabled=true over an SQS queue reaches State "Enabled" and a message sent to the source queue is received, passed to the function as an `event.Records[*].body` batch (BatchSize=1 here) and deleted from the queue within a short, measurable latency; UpdateEventSourceMapping(Enabled=false) moves the mapping through "Disabling" to State "Disabled", after which a message sent to the queue is NOT delivered for a window several times that measured latency and remains receivable on the source queue; UpdateEventSourceMapping(Enabled=true) returns State to "Enabled" and the message that accumulated while disabled is then delivered. AWS also requires the queue's VisibilityTimeout to be >= the function's Timeout for an SQS mapping (the check asserts the resulting GetQueueAttributes VisibilityTimeout and GetFunctionConfiguration Timeout satisfy that, which the emulator does serve).
Emulator: the check is cut off at the 60 s harness budget with the disabled-window assertion never reached. Its first graded delivery stage is the warm-up over an Enabled mapping (`_wait_for_effect(..., description="warm-up delivery while enabled")`), so the budget expired before any message was ever delivered to the function; the Enabled→Disabled transition, the 45 s poller-drain wait, the absence window, the "message must remain on the queue" check and the re-enable backlog delivery were all never exercised. Hypothesis (neither the model nor the recording states it): the SQS event-source poller in the lambda crate does not receive-and-invoke for a mapping in State "Enabled", so the Enabled/Disabled distinction has no observable effect in either direction.
Why:      a client relying on AWS behavior uses Enabled=false to pause a consumer (deploy, incident, poison-message triage) and Enabled=true to drain the backlog. Against this emulator it can create, disable and re-enable a mapping while nothing is ever processed in any state — no error, no dead letter, no LastProcessingResult — so the safety property "a Disabled mapping never invokes the target" is vacuously true and a mapping that wrongly kept polling while Disabled would look identical. Any test suite asserting that negative passes for the wrong reason.
Fix:      the SQS event-source poller in the lambda crate (the component that receives from the source queue, invokes the function with a Records batch honoring BatchSize, and deletes on success), plus the Enabled/Disabling/Disabled state machine behind UpdateEventSourceMapping and the resumption of polling — including messages queued while disabled — when the mapping is re-enabled.

Traces:   lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative. Queue names, role/policy and function names, the mapping UUID, message bodies and the account id are per-run values; the function timeout 10 s / VisibilityTimeout 30 s pairing and BatchSize=1 are the check's fixed configuration.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 181/189 passed, 95.8%, 8 mismatched). The report lists this check under `### lambda__pipes__sqs` (38/41, 3 failed); the heading's two other failures are OWNED and skipped.

#### [mismatch] lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative
  Error: Check timed out after 60.0s

Expected (AWS): with a source queue (VisibilityTimeout=30), a results queue, a Lambda execution role (AWSLambdaBasicExecutionRole + AWSLambdaSQSQueueExecutionRole + sqs:SendMessage on the results queue) and a python3.12 function (Timeout=10) that forwards each record's body to the results queue, CreateEventSourceMapping(EventSourceArn=<source queue arn>, FunctionName=<fn>, BatchSize=1, Enabled=true) reaches State "Enabled"; a warm-up message is forwarded to the results queue within a measurable latency; UpdateEventSourceMapping(UUID, Enabled=false) reaches State "Disabled"; after the poller drain, a message sent while Disabled is never forwarded for at least max(60 s, 3x the warm-up latency) and is still receivable on the source queue; UpdateEventSourceMapping(UUID, Enabled=true) reaches State "Enabled" and that same message is then forwarded.

Actual (emulator): the run is cut off at the 60 s budget inside the warm-up calibration — no message is ever forwarded to the results queue while the mapping is Enabled — so the Disabled-state transition, the absence window, the source-queue retention assertion and the re-enable backlog delivery are all ungraded. The configuration reads that precede it (GetFunctionConfiguration Timeout=10, GetQueueAttributes VisibilityTimeout=30) do pass.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator).
2. Re-replay the check id in trace_ids with enough wall clock that the 60 s per-check cut-off is not what ends the run (the check sizes its absence window from a measured delivery latency and waits 45 s for poller drain).
3. Or directly: sqs:CreateQueue for a source queue with Attributes {VisibilityTimeout: "30"} and a results queue; iam:CreateRole trusting lambda.amazonaws.com, attach AWSLambdaBasicExecutionRole and AWSLambdaSQSQueueExecutionRole, put an inline policy allowing sqs:SendMessage on the results queue; lambda:CreateFunction (python3.12, Timeout=10, env RESULTS_QUEUE_URL=<results url>) whose handler forwards each event.Records[*].body to RESULTS_QUEUE_URL; lambda:CreateEventSourceMapping(EventSourceArn=<source arn>, FunctionName=<fn arn>, BatchSize=1, Enabled=true) and poll GetEventSourceMapping until State == "Enabled".
4. sqs:SendMessage to the source queue and poll the results queue.
   Expected: the body appears within a short, measurable latency.
   Actual: it never appears.
5. lambda:UpdateEventSourceMapping(UUID, Enabled=false); poll GetEventSourceMapping for State "Disabled"; wait out the poller drain; SendMessage again and watch the results queue for max(60 s, 3x the step-4 latency).
   Expected: nothing is forwarded, and sqs:ReceiveMessage on the SOURCE queue still returns that body.
6. lambda:UpdateEventSourceMapping(UUID, Enabled=true); poll for State "Enabled".
   Expected: the message queued while Disabled is now forwarded to the results queue.
   Actual: steps 4-6 are unobservable because no delivery ever happens on an Enabled mapping.

## Resolution

Cause 1 of 1 is DECLINED as a per-run wall-clock value. The whole of this report's evidence is
one duration — "Error: Check timed out after 60.0s", with no assertion graded — and no status,
error code, message or member of the create/warm-up/disable/re-enable sequence differs; the
report itself records its non-delivery claim as a "Hypothesis (neither the model nor the
recording states it)" and its own HONEST SCOPE as "not one specific wrong field value". As this
report describes the check, its host-side sequence waits 45 s for the poller to drain and then
watches for an absence over "at least max(60 s, 3x the warm-up latency)", so it spends more than
the harness's one-minute budget in its own waiting whatever the emulator costs: the key
`run#30|Timeout|time.sleep(2)` is the 30th two-second sleep of the check, which is the budget
itself.

Every observation the cause calls impossible is served, and the `Enabled` gate is now pinned
over a dimension no suite covered: `tests/all/event_source_mapping_backlog_across_pause_cycles.rs`
takes ONE mapping through repeated pause/resume cycles and asserts, per cycle, that a pass made
while it reports `Disabled` takes nothing out of its source queue (the messages sent meanwhile
all still waiting on it, nothing forwarded) and that the passes after it reports `Enabled` again
hand over exactly that backlog, each message once, including a backlog no single batch of its
`BatchSize` can hold. Its passes are the suite's own, so the absence leg is "a pass took
nothing" rather than a span of waiting.

Audited while tracing it and found already correct, so no handler changed: the pass that
receives, invokes and deletes, and the `Enabled` setting the gate is keyed on
(`src/state/sqs_poller.rs`), the poller armed by the calls that create, change and report a
mapping (`src/state/poller_supervision.rs`), the transitional `Disabling`/`Enabling` an accepted
update reports and the settle the clock owes
(`src/state/event_source_mapping.rs`, `src/ops/update_event_source_mapping.rs`), and the
`LastProcessingResult` a paused mapping stops reporting.

RESIDUAL, recorded rather than left implicit: a replay of
`lambda__pipes__sqs.sqs-esm-disabled-mapping-no-invocation-negative` still ends in
`Check timed out after 60.0s`. No call of the sequence is refused or answered wrongly.
