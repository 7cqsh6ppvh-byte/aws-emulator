Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sqs.fifo-queue-as-dead-letter-target-rejected-and-the-standard-queue-keeps-receiving lambda__sqs.sqs-esm-more-than-five-filters-rejected
Issue-Key: lambda__sqs.fifo-queue-as-dead-letter-target-rejected-and-the-standard-queue-keeps-receiving|run#17|AssertionError|assert (code, message) == (
Issue-Key: lambda__sqs.sqs-esm-more-than-five-filters-rejected|run#10|AssertionError|assert got == _TOO_MANY_FILTERS, f"six filters gave {got!r}"
Issue-Commit: f5c9921c7c34073d7cbcc8e505dbb93f9897ab19

# lambda__sqs: 2 net-new causes — the FIFO-dead-letter-queue refusal and the >5-FilterCriteria refusal are emulator-authored messages instead of AWS's wording

> _Note: this issue was identified against the code base at commit `f5c9921c7c34073d7cbcc8e505dbb93f9897ab19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateFunctionConfiguration

## Description
TWO net-new root causes (Cause 1 of 2, Cause 2 of 2), both in the lambda crate's refusal wording, grounded in the two failing behavioral checks under the suite heading `### lambda__sqs` that the report marks neither "ALREADY FILED" nor "OWNED by". Both causes share one service, so they are bundled here; a fixer must close BOTH before submitting and re-replay both check ids in trace_ids.

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and both crates behind these checks, services/service-com-amazonaws-lambda-awsgirapiservice and services/service-com-amazonaws-sqs-amazonsqs, are in the bootstrapped set and answering: both calls below were served with a modeled 400 InvalidParameterValueException, only with the wrong message text. The gate's crate tokens never join a composite suite heading by exact equality, so the heading was resolved to its component crates, both bootstrapped. Filed as fidelity findings.

No open or fixed issue carries either cause (searches for "dead letter" and "filter patterns" return nothing covering these two refusal texts); the two open lambda__sqs issues 20261109T185037Z-lambda-sqs-3-net-new-causes-dotnet-go-java-ruby.md and 20261110T232651Z-lambda-sqs-2-net-new-causes-asynchronous-invocations.md own other checks under this heading and describe delivery/runtime causes, not these messages.

=== Cause 1 of 2: UpdateFunctionConfiguration's refusal of a FIFO queue as DeadLetterConfig.TargetArn is emulator-authored prose ===
Failing check id: lambda__sqs.fifo-queue-as-dead-letter-target-rejected-and-the-standard-queue-keeps-receiving.
AWS:      Smithy (com.amazonaws.lambda) — UpdateFunctionConfiguration (PUT /2015-03-31/functions/{FunctionName}/configuration) takes DeadLetterConfig whose TargetArn is "The Amazon Resource Name (ARN) of an Amazon SQS queue or Amazon SNS topic" (@length 0..10000, pattern ^(arn:(aws[a-zA-Z-]*)?:[a-z0-9-.]+:.*)|()$), and declares InvalidParameterValueException (errorKind client, httpError 400, "One of the parameters in the request is not valid"). The model does not enumerate which queues are eligible; the recorded behavior is that a FIFO queue (a `.fifo` ARN) is refused HTTP 400 InvalidParameterValueException with message `Invalid dead letter queue ARN: FIFO SQS queue is not supported for dead letter configuration` — the whole sentence is fixed text for this error class, with no value interpolated from the request — and that the refused update leaves the previously accepted DeadLetterConfig (the standard queue) in place, so a subsequent failed asynchronous invocation still dead-letters to that standard queue.
Emulator: the same call is refused with the right code, InvalidParameterValueException, but the message `The provided dead letter config DeadLetterConfig(targetArn=arn:aws:sqs:<region>:<account>:<name>.fifo) is invalid.` — emulator-authored prose that additionally leaks a Rust-style debug rendering of the request structure (`DeadLetterConfig(targetArn=...)`) and names no reason.
Why:      a client matching AWS's documented message (or asserting on it in a test suite, as this check does) does not recognise the refusal, and the message tells the developer nothing about WHY the ARN was rejected — the real constraint, that FIFO queues cannot be dead-letter targets, is exactly the information the sentence exists to carry. The leaked internal struct rendering is also not a shape any AWS SDK ever shows a user.
Fix:      the UpdateFunctionConfiguration handler's DeadLetterConfig validation in the lambda crate (and the identical check on CreateFunction, which must word it the same way) must answer this class with AWS's fixed sentence and stop rendering the request structure into the message.

=== Cause 2 of 2: CreateEventSourceMapping's refusal of more than five FilterCriteria filters is emulator-authored prose ===
Failing check id: lambda__sqs.sqs-esm-more-than-five-filters-rejected.
AWS:      Smithy (com.amazonaws.lambda) — CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, success 202) takes FilterCriteria ("An object that contains the filters for an event source") whose Filters is a FilterList, and declares InvalidParameterValueException (errorKind client, httpError 400). The model states no cardinality, so the per-mapping quota is recorded behavior: five filters are accepted and a sixth is refused HTTP 400 InvalidParameterValueException with message `Too many filter patterns, maximum allowed 5 patterns, provided 6 patterns.` — fixed text `Too many filter patterns, maximum allowed `, ` patterns, provided `, ` patterns.`, with the allowed count (the quota, 5 by default) and the provided count (the number of Filters in the request) as its variable parts — and nothing is created.
Emulator: refused with the right code, InvalidParameterValueException, but the message `Maximum number of filters in FilterCriteria is 5` — emulator-authored wording that states neither how many patterns the request provided nor AWS's sentence.
Why:      a client or SDK test keyed on AWS's sentence does not match, and the operator loses the provided-count half of the message, which is what tells them how far over the quota their template is — the information AWS puts in the message precisely because the quota is per-mapping and adjustable.
Fix:      the CreateEventSourceMapping handler's FilterCriteria cardinality validation in the lambda crate (and UpdateEventSourceMapping, which must word the same class identically) must emit AWS's sentence with the allowed and provided counts substituted.

Traces:   the two check ids in trace_ids. Queue names, account id, region and the generated function names in the quoted messages are per-run values; the fixed text and which parts are substituted are stated per cause above.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 1739/1931 passed, 90.1%). Per-service line: `lambda__sqs 11/22` region of the report lists these two among the heading's failures; all other failures under `### lambda__sqs` are marked OWNED and skipped.

#### [mismatch] lambda__sqs.fifo-queue-as-dead-letter-target-rejected-and-the-standard-queue-keeps-receiving
  File "check_lambda__sqs_fifo_queue_as_dead_letter_target_rejected_and_the_standard_queue_keeps_receiving.py", line 183, in run -> assert (code, message) == (...)
  AssertionError: a FIFO dead-letter queue answered 'InvalidParameterValueException': 'The provided dead letter config DeadLetterConfig(targetArn=arn:aws:sqs:us-west-2:000000000000:sim2real-xsvc-fifo-2296f4d8fd8b.fifo) is invalid.'
  Expected: ("InvalidParameterValueException", "Invalid dead letter queue ARN: FIFO SQS queue is not supported for dead letter configuration")
  Actual:   ("InvalidParameterValueException", "The provided dead letter config DeadLetterConfig(targetArn=<the FIFO queue ARN>) is invalid.")
  Context: the positive control immediately before it — UpdateFunctionConfiguration with the STANDARD queue's ARN under the same execution-role grant — was accepted, so only the FIFO leg diverges. The legs after the assertion (the refused update must leave DeadLetterConfig pointing at the standard queue, and an Event invoke of a failing handler must dead-letter to that standard queue while the FIFO queue stays empty) were never reached.

#### [mismatch] lambda__sqs.sqs-esm-more-than-five-filters-rejected
  File "check_lambda__sqs_sqs_esm_more_than_five_filters_rejected.py", line 43, in run -> assert got == _TOO_MANY_FILTERS
  AssertionError: six filters gave ('InvalidParameterValueException', 'Maximum number of filters in FilterCriteria is 5')
  Expected: ("InvalidParameterValueException", "Too many filter patterns, maximum allowed 5 patterns, provided 6 patterns.")
  Actual:   ("InvalidParameterValueException", "Maximum number of filters in FilterCriteria is 5")
  Context: the check also creates a mapping WITH five filters (the quota) as its positive control, so the divergence is purely the sixth-filter refusal message.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator).
2. Re-replay both check ids in trace_ids.
3. Cause 1 directly: sqs:CreateQueue a standard queue and a FIFO queue (<name>.fifo, FifoQueue=true); iam:CreateRole for lambda with sqs:SendMessage on both ARNs; lambda:CreateFunction (python3.12, a handler that raises); lambda:PutFunctionEventInvokeConfig MaximumRetryAttempts=0; lambda:UpdateFunctionConfiguration with DeadLetterConfig={"TargetArn": <standard queue arn>} — accepted; then lambda:UpdateFunctionConfiguration with DeadLetterConfig={"TargetArn": <FIFO queue arn>}.
   Expected: HTTP 400 InvalidParameterValueException, message `Invalid dead letter queue ARN: FIFO SQS queue is not supported for dead letter configuration`; GetFunctionConfiguration still reports DeadLetterConfig.TargetArn = the standard queue; an Event invoke that fails then lands on the standard queue and never on the FIFO queue.
   Actual: HTTP 400 InvalidParameterValueException with `The provided dead letter config DeadLetterConfig(targetArn=<the FIFO arn>) is invalid.`
4. Cause 2 directly: sqs:CreateQueue two standard queues; iam:CreateRole granting sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on both; lambda:CreateFunction (a no-op handler); lambda:CreateEventSourceMapping(EventSourceArn=<queue A>, FunctionName=<fn>, FilterCriteria={"Filters":[5 patterns]}) — accepted; then the same call against <queue B> with 6 patterns.
   Expected: HTTP 400 InvalidParameterValueException, message `Too many filter patterns, maximum allowed 5 patterns, provided 6 patterns.` and no mapping created.
   Actual: HTTP 400 InvalidParameterValueException with `Maximum number of filters in FilterCriteria is 5`.
