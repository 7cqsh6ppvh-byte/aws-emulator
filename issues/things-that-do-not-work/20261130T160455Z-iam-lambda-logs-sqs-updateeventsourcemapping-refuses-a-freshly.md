Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear
Issue-Key: lambda|UpdateEventSourceMapping|ResourceInUseException
Issue-Commit: feaab6452a0ec8f55e1bd722a6dcb14d89723372

# iam__lambda__logs__sqs: UpdateEventSourceMapping refuses a freshly created SQS mapping with ResourceInUseException, so ScalingConfig.MaximumConcurrency can never be raised or cleared

> _Note: this issue was identified against the code base at commit `feaab6452a0ec8f55e1bd722a6dcb14d89723372`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
ONE net-new root cause, grounded in 1 failing check (Cause 1 of 1).

NOTE ON OWNERSHIP: none of the 22 open event-source-mapping filings (e.g. 20261027T180000Z-lambda-an-sqs-event-source-mapping-never-consumes-or-delivers.md, 20261029T065131Z-lambda-sfn-sqs-the-enabled-false-event-source.md) describes this refusal — they are all about a mapping never DELIVERING records — and the suite marked this failure neither OWNED nor ALREADY FILED. The sibling failure under the same heading, iam__lambda__logs__sqs.sqs-esm-record-message-attribute-carries-list-value-members, IS owned by 20261127T143715Z-iam-lambda-logs-sqs-sqs-event-source-mapping-records-omit-the-messageattributes.md and is not part of this issue.

Cause 1 of 1: UpdateEventSourceMapping is gated on a wall-clock `Creating` window opened by the mapping's own CreateEventSourceMapping, and the emulator answers its own API calls faster than that window closes, so a client that creates a mapping and then updates it in its next few calls is refused HTTP 400 ResourceInUseException instead of being accepted. The mapping's ScalingConfig can therefore never be raised from its create value nor cleared, and no caller can tell when the window has closed because the response is a terminal refusal rather than a retryable state.
Failing check for this cause: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear.

AWS: Smithy (lambda, restJson1, com.amazonaws.lambda) UpdateEventSourceMapping is PUT /2015-03-31/event-source-mappings/{UUID} answering HTTP 202 with an EventSourceMappingConfiguration; its input carries ScalingConfig, whose single member MaximumConcurrency is @range min 2 max 1000 and whose own documentation is "(Amazon SQS only) The scaling configuration for the event source. To remove the configuration, pass an empty value". ResourceInUseException is modelled at httpError 400 and documented as "The operation conflicts with the resource's availability. For example, you tried to update an event source mapping in the CREATING state, or you tried to delete an event source mapping currently UPDATING." — i.e. AWS reserves it for a mapping that is genuinely still being stood up. Recorded behavior: CreateEventSourceMapping(FunctionName, EventSourceArn=<queue arn>, Enabled=false, ScalingConfig={MaximumConcurrency: 2}) is accepted and echoes the floor value 2; a second create with MaximumConcurrency=1001 is refused ValidationException with the message `1 validation error detected: Value '1001' at 'scalingConfig.maximumConcurrency' failed to satisfy constraint: Member must have value less than or equal to 1000` (fixed text apart from the submitted value and the member path); ListEventSourceMappings then reports only the first mapping; and UpdateEventSourceMapping(UUID=<that mapping>, ScalingConfig={MaximumConcurrency: 777}) is ACCEPTED, its response carries ScalingConfig.MaximumConcurrency=777, a subsequent GetEventSourceMapping reports 777, and a further UpdateEventSourceMapping(UUID=<same>, ScalingConfig={}) is accepted and DROPS the member from both the response and later reads.
Emulator: the first four steps behave as recorded (the create echoes 2, the 1001 create is refused with the exact ValidationException sentence, the listing shows one mapping), and then the very next call fails: `botocore.errorfactory.ResourceInUseException: An error occurred (ResourceInUseException) when calling the UpdateEventSourceMapping operation: Cannot update the event source mapping because it is in use.` — HTTP 400, code ResourceInUseException, fixed message text `Cannot update the event source mapping because it is in use.` naming neither the mapping nor the state it is settling through. The refusal comes from the `is_creating()` guard in the UpdateEventSourceMapping handler, which refuses while the record's state is still `Creating`; the record leaves `Creating` only once an emulator-chosen settle delay falls due, so an in-process client that reaches the update within that delay is refused deterministically. Nothing in the 202 contract tells the caller to wait, and no state is reported that a caller could poll on before the refusal.
Why: a client relying on AWS's behavior cannot reconfigure a mapping it just created — the common create-then-tune and create-then-clear sequences that every SDK, the CLI, CloudFormation's AWS::Lambda::EventSourceMapping update path and CDK perform fail with a 400 the client is not expected to retry. ScalingConfig is unreachable past its create value, so SQS maximum-concurrency cannot be raised, lowered or removed at all.
Fix: the UpdateEventSourceMapping handler's availability gate and the event-source-mapping lifecycle state it reads (the `Creating` window and the instant it is owed at) — the window a mapping is unavailable to an update in must not be one a normally paced client falls inside; an update arriving after the create has been acknowledged must be accepted with 202, must store the new ScalingConfig, and an empty ScalingConfig must remove the member from the response and from every later GetEventSourceMapping/ListEventSourceMappings read.
Traces: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear. Handler guard: services/service-com-amazonaws-lambda-awsgirapiservice/src/ops/update_event_source_mapping.rs lines 485-494 (`if record.is_creating() { return Err(resource_in_use("Cannot update the event source mapping because it is in use.")) }`); state: services/service-com-amazonaws-lambda-awsgirapiservice/src/state/event_source_mapping.rs line 129 (EVENT_SOURCE_MAPPING_SETTLE_DELAY) and lines 846-848 (`is_creating`).

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 1071/1450 passed (73.9%), 296 mismatched, 83 errored, bootstrap_signal false. Service heading iam__lambda__logs__sqs: 0/2 (0%), 2 failed; the other failure is OWNED, this id is the one that survives.

[error] iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear
  File "context.py", line 123, in wrapper -> return func(*args, **kwargs)
  File "client.py", line 1094, in _make_api_call -> raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ResourceInUseException: An error occurred (ResourceInUseException) when calling the UpdateEventSourceMapping operation: Cannot update the event source mapping because it is in use.

Assertions that PASSED before it (so the defect is isolated to the update): CreateEventSourceMapping with Enabled=false and ScalingConfig={MaximumConcurrency: 2} echoed MaximumConcurrency=2; a create with MaximumConcurrency=1001 was refused ValidationException with exactly `1 validation error detected: Value '1001' at 'scalingConfig.maximumConcurrency' failed to satisfy constraint: Member must have value less than or equal to 1000`; ListEventSourceMappings(FunctionName=...) returned exactly the one mapping.

Expected (AWS): UpdateEventSourceMapping(UUID=<floor mapping>, ScalingConfig={'MaximumConcurrency': 777}) -> HTTP 202 with ScalingConfig.MaximumConcurrency=777; GetEventSourceMapping(UUID) -> ScalingConfig.MaximumConcurrency=777; UpdateEventSourceMapping(UUID, ScalingConfig={}) -> HTTP 202 with NO MaximumConcurrency; GetEventSourceMapping(UUID) -> no MaximumConcurrency.
Actual (emulator): HTTP 400, Error.Code 'ResourceInUseException', Error.Message 'Cannot update the event source mapping because it is in use.' The UUID and function/queue names are per-run values; the status, code and message text are the requirement, and AWS's own documented condition for this error is a mapping in the CREATING state.

Smithy consulted (services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json): UpdateEventSourceMapping PUT /2015-03-31/event-source-mappings/{UUID} code 202, output EventSourceMappingConfiguration, errors InvalidParameterValue(400)/ResourceConflict(409)/ResourceInUse(400)/ResourceNotFound(404)/Service(500)/TooManyRequests(429); shape ScalingConfig.MaximumConcurrency @range 2..1000 with doc "To remove the configuration, pass an empty value"; shape ResourceInUseException doc "...you tried to update an event source mapping in the CREATING state...".

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1; the id in trace_ids reproduces as the ResourceInUseException above.
2. Create an SQS queue and an execution role Lambda will accept, then lambda.CreateFunction (python3.12, 128 MB, Timeout 15) and wait for State=Active.
3. lambda.CreateEventSourceMapping(FunctionName=<fn>, EventSourceArn=<queue arn>, Enabled=False, ScalingConfig={'MaximumConcurrency': 2}). Expected and observed: accepted, ScalingConfig.MaximumConcurrency=2.
4. Immediately (within the same client session, no sleep) call lambda.UpdateEventSourceMapping(UUID=<that UUID>, ScalingConfig={'MaximumConcurrency': 777}).
   Expected: HTTP 202 with ScalingConfig.MaximumConcurrency=777.
   Observed: HTTP 400 ResourceInUseException 'Cannot update the event source mapping because it is in use.'
5. Then call lambda.GetEventSourceMapping(UUID=<same>) and lambda.UpdateEventSourceMapping(UUID=<same>, ScalingConfig={}).
   Expected: the read reports 777, and the empty ScalingConfig update is accepted and removes MaximumConcurrency from the response and from every later read.
   Observed: unreachable — the sequence never gets past step 4.
6. Re-replay the id in trace_ids to confirm the fix.
