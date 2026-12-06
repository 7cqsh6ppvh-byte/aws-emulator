Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear
Issue-Key: lambda|UpdateEventSourceMapping|ResourceInUseException
Issue-Commit: 80362eb9e19438fac062aefb677810824d3a08c7

# iam__lambda__logs__sqs: UpdateEventSourceMapping still refuses a freshly created SQS mapping with ResourceInUseException, so ScalingConfig can never be raised or cleared (1 cause)

> _Note: this issue was identified against the code base at commit `80362eb9e19438fac062aefb677810824d3a08c7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
REOPENS 20261130T160455Z-iam-lambda-logs-sqs-updateeventsourcemapping-refuses-a-freshly.md: its fix left the call refused. (The same refusal was also claimed fixed by 20261125T062539Z-iam-lambda-logs-sqs-updateeventsourcemapping-refuses-every-update.md and 20261117T115022Z-iam-lambda-logs-sqs-lambda-updateeventsourcemapping-refuses-a-settled-sqs-mapping-with.md.) ONE root cause, grounded in 1 failing check.

Cause 1 of 1: UpdateEventSourceMapping on an SQS event source mapping the same client has just created is refused HTTP 400 ResourceInUseException, so the mapping's ScalingConfig can neither be raised from its create value nor removed. Failing check for this cause: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear.

AWS: Smithy (lambda, com.amazonaws.lambda#AWSGirApiService) UpdateEventSourceMapping is PUT /2015-03-31/event-source-mappings/{UUID} answering HTTP 202 with an EventSourceMappingConfiguration; input member ScalingConfig is shape ScalingConfig, documented "(Amazon SQS only) The scaling configuration for the event source. To remove the configuration, pass an empty value", whose sole member MaximumConcurrency is @range min 2 max 1000. ResourceInUseException is modelled at httpError 400 and documented as "The operation conflicts with the resource's availability. For example, you tried to update an event source mapping in the CREATING state, or you tried to delete an event source mapping currently UPDATING." — AWS reserves it for a mapping genuinely in a transient phase; EventSourceMappingConfiguration.State is documented as one of Creating, Enabling, Enabled, Disabling, Disabled, Updating, Deleting, and a mapping created with Enabled=false settles at Disabled, which is updatable. Recorded behavior: after CreateEventSourceMapping(FunctionName, EventSourceArn=<queue arn>, Enabled=false, ScalingConfig={MaximumConcurrency: 2}) is accepted and echoes 2, UpdateEventSourceMapping(UUID=<that mapping>, ScalingConfig={MaximumConcurrency: 777}) is ACCEPTED (202) and its response carries ScalingConfig.MaximumConcurrency=777; GetEventSourceMapping then reports 777; and UpdateEventSourceMapping(UUID, ScalingConfig={}) is accepted and DROPS MaximumConcurrency from the response and from every later read.

Emulator: the first four steps of the check behave as recorded (create echoes the floor value 2; a create with MaximumConcurrency=1001 is refused ValidationException with exactly the modelled constraint sentence; ListEventSourceMappings reports only that one mapping), then the very next call fails: botocore.errorfactory.ResourceInUseException: An error occurred (ResourceInUseException) when calling the UpdateEventSourceMapping operation: Cannot update the event source mapping because it is in use. That is HTTP 400, Error.Code ResourceInUseException, with the whole message "Cannot update the event source mapping because it is in use." as fixed text — it names neither the mapping nor the state it is settling through, and nothing in the accepted create's 202 told the caller to wait. Hypothesis: the update path is still gated on a wall-clock transient ("Creating") window opened by the mapping's own create, and the emulator answers its own API calls faster than that window closes, so a normally paced in-process client always lands inside it; the three earlier filings of this exact refusal were each closed without removing that outcome.

Why: a client relying on AWS's behavior cannot reconfigure a mapping it just created. Create-then-tune and create-then-clear are what the SDKs, the CLI, CloudFormation's AWS::Lambda::EventSourceMapping update path and CDK all do, and they get a terminal 400 that a client is not expected to retry; SQS maximum concurrency is therefore unreachable past its create value and can never be removed. There is also no pollable observable that would let a caller wait the condition out before the refusal.

Fix: the UpdateEventSourceMapping handler's availability gate and the event-source-mapping lifecycle state it reads — the window in which a mapping is unavailable to an update must not be one a normally paced client falls inside; an update arriving after the create has been acknowledged must answer 202, must store the new ScalingConfig, and an empty ScalingConfig must remove MaximumConcurrency from the response and from every later Get/ListEventSourceMappings read.

Traces: iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear ([error], ResourceInUseException on UpdateEventSourceMapping). The guard and settle delay previously cited for this refusal live in services/service-com-amazonaws-lambda-awsgirapiservice/src/ops/update_event_source_mapping.rs and services/service-com-amazonaws-lambda-awsgirapiservice/src/state/event_source_mapping.rs.

## Evidence
Replay of suite simparity-behavioral-aws-v1 against the booted emulator: 1206/1450 passed (83.2%), 205 mismatched, 39 errored, bootstrap_signal false. Service heading iam__lambda__logs__sqs: 1/2 (50%), 1 failed; the failing id is the one below and it is marked neither OWNED nor ALREADY FILED.

[error] iam__lambda__logs__sqs.esm-scaling-config-floor-and-overflow-then-clear
  File "context.py", line 123, in wrapper -> return func(*args, **kwargs)
  File "client.py", line 1094, in _make_api_call -> raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ResourceInUseException: An error occurred (ResourceInUseException) when calling the UpdateEventSourceMapping operation: Cannot update the event source mapping because it is in use.

Assertions that PASSED before it, so the defect is isolated to the update: CreateEventSourceMapping(Enabled=False, ScalingConfig={'MaximumConcurrency': 2}) echoed MaximumConcurrency=2; a create with MaximumConcurrency=1001 was refused ValidationException with exactly "1 validation error detected: Value '1001' at 'scalingConfig.maximumConcurrency' failed to satisfy constraint: Member must have value less than or equal to 1000"; ListEventSourceMappings(FunctionName=...) returned exactly that one mapping.

Expected (AWS): UpdateEventSourceMapping(UUID=<floor mapping>, ScalingConfig={'MaximumConcurrency': 777}) -> HTTP 202 with ScalingConfig.MaximumConcurrency=777; GetEventSourceMapping(UUID) -> 777; UpdateEventSourceMapping(UUID, ScalingConfig={}) -> HTTP 202 with no MaximumConcurrency; GetEventSourceMapping(UUID) -> no MaximumConcurrency.
Actual (emulator): HTTP 400, Error.Code 'ResourceInUseException', Error.Message 'Cannot update the event source mapping because it is in use.' (entirely fixed text). The UUID, function name and queue name are per-run values and are not the requirement; the status, code, message and the acceptance of the update are.

Smithy consulted (services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json): UpdateEventSourceMapping PUT /2015-03-31/event-source-mappings/{UUID}, http code 202, output EventSourceMappingConfiguration, errors InvalidParameterValueException(400)/ResourceConflictException(409)/ResourceInUseException(400)/ResourceNotFoundException(404)/ServiceException(500)/TooManyRequestsException(429); shape ScalingConfig doc "To remove the configuration, pass an empty value" with MaximumConcurrency @range 2..1000; shape ResourceInUseException doc "...you tried to update an event source mapping in the CREATING state..."; EventSourceMappingConfiguration.State doc listing Creating/Enabling/Enabled/Disabling/Disabled/Updating/Deleting.

Prior filings of this same refusal are all in the fixed set (20261117T115022Z, 20261125T062539Z, 20261130T160455Z), so none of them covers this run's failure.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator, then replay simparity-behavioral-aws-v1; the id in trace_ids reproduces the ResourceInUseException above.
2. Create an SQS queue and an execution role Lambda will accept, then lambda.CreateFunction (python3.12, 128 MB, Timeout 15) and wait for State=Active.
3. lambda.CreateEventSourceMapping(FunctionName=<fn>, EventSourceArn=<queue arn>, Enabled=False, ScalingConfig={'MaximumConcurrency': 2}) — accepted, echoes 2.
4. In the same client session with no sleep, call lambda.UpdateEventSourceMapping(UUID=<that UUID>, ScalingConfig={'MaximumConcurrency': 777}).
   Expected: HTTP 202 with ScalingConfig.MaximumConcurrency=777.
   Observed: HTTP 400 ResourceInUseException 'Cannot update the event source mapping because it is in use.'
5. Then lambda.GetEventSourceMapping(UUID) and lambda.UpdateEventSourceMapping(UUID, ScalingConfig={}).
   Expected: the read reports 777, and the empty ScalingConfig update is accepted and removes MaximumConcurrency from the response and from every later read.
   Observed: unreachable — the sequence never gets past step 4.
6. Re-replay the id in trace_ids to confirm the fix.
