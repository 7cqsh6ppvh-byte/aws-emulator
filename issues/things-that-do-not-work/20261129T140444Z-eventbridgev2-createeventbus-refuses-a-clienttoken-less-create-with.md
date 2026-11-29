Issue-Source: trace-sweep-divergence
Issue-Trace: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eventbridgev2-subscriber-delivers-published-event-to-sqs
Issue-Shape-Id: com.amazonaws.eventbridgev2#AWSEventsV2
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|$.CreationTime
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|$.EventBusArn
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|$.Name
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|$.State
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|$.StorageConfiguration
Issue-Key: eventbridgev2|CreateEventBus|2xx->4xx|status
Issue-Commit: a6cbcbff877f28179d9717d749dc1c1c75d727a6

# eventbridgev2 CreateEventBus refuses a ClientToken-less create with HTTP 400 InvalidInputException instead of minting the bus

> _Note: this issue was identified against the code base at commit `a6cbcbff877f28179d9717d749dc1c1c75d727a6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventBus

## Description
ONE cause on service token eventbridgev2 (sdkId EventBridgeV2, AWSEventsV2, rpcv2Cbor; model services/service-com-amazonaws-eventbridgev2-awseventsv2/smithy-model/com-amazonaws-eventbridgev2-awseventsv2.json).

Cause 1 of 1: CreateEventBus refuses a create whose request carries no ClientToken with HTTP 400 InvalidInputException where the recording shows AWS answering HTTP 200 and minting the bus (fixture eventbridgev2-subscriber-delivers-published-event-to-sqs, step task#4).

AWS: Smithy (com.amazonaws.eventbridgev2#CreateEventBus) marks ONLY Name as @required (EventBusName, @length 1..256, @pattern ^[A-Za-z0-9][\.\-_A-Za-z0-9]*$). ClientToken is OPTIONAL and @idempotencyToken (@length 1..64, @pattern ^[\u0021-\u007E]+$), i.e. a member a code-generated client may fill in for idempotent retry, not a parameter the create requires; StorageConfiguration.RetentionPeriodInDays is @range 1..365. The operation's modeled refusals are ConcurrentModificationException (409), IdempotentParameterMismatchException (409), InvalidStateException (409), LimitExceededException (400), ResourceAlreadyExistsException (409) plus the service-common AccessDeniedException (403), InvalidInputException (400, "A request parameter is missing or not valid."), InternalException (500) and ThrottlingException (429). Recorded behavior for this step: HTTP 200 whose body carries EventBusArn (arn:aws:events:<region>:<account>:event-busv2/<bus name>/<25-char lowercase-alphanumeric id>, per the modeled EventBusArn pattern), Name echoing the requested bus name, State 'CREATING' (BusState; provisioning is asynchronous and the bus transitions to ACTIVE later), CreationTime and StorageConfiguration {RetentionPeriodInDays, RetentionWindowStartTime}. The ARN id, the generated bus-name suffix and the timestamps in that body are per-run values asserted by shape only and are NOT requirements; the requirement is that a model-valid create with no ClientToken SUCCEEDS with 200 and that body's members present.

Emulator: answers HTTP 400 with no body members at all — replay: "status: expected 200, got 400" plus $.EventBusArn, $.Name, $.State, $.CreationTime and $.StorageConfiguration all reported missing (got None). The refusal is the service-common InvalidInputException whose Message is the fixed text "<member> is required" with the modeled member name ClientToken substituted — i.e. "ClientToken is required" (fixed text; 'ClientToken' is the modeled member name, nothing of the request or of state is interpolated). The handler decides it from the request alone, before the store is touched, so no bus is minted.

Why: a client that creates an event bus without supplying an idempotency token — which the model permits and SDK-less/rpcv2Cbor callers routinely do — gets a 400 parameter fault for a legal create and never obtains a bus. Everything hanging off that bus is then impossible: in this very fixture the subsequent event-source/subscriber/publish steps are blocked (8 blocked steps) and the SQS leg never receives the published event. A control loop reading 'InvalidInputException' concludes its request was malformed and will not retry.

Fix: the CreateEventBus handler's pre-store request validation, and the shared client-token helper in this service's state module that the sibling creates reuse — an OMITTED ClientToken must not be refused; the Some(token) idempotent-replay and IdempotentParameterMismatchException paths are unaffected. NOTE for the fixer: the companion recording eventbridgev2-create-event-bus-validation-errors#task#1 DOES record HTTP 400 / InvalidInputException / 'ClientToken is required' and currently passes, so a blanket removal of the rule breaks it while the present blanket reinstatement breaks this step. The two must be reconciled, and both steps must pass together. Hypothesis (neither the model nor either recording states it): the differentiator is a token that is PRESENT but cannot satisfy @length min 1 / @pattern ^[\u0021-\u007E]+$ (empty or blank) — that is the parameter fault — whereas a wholly ABSENT member is a legal non-idempotent create; the current helper collapses both cases by treating None and the empty string alike.

Related issues, named because they look similar and do NOT cover this step: open 20261127T021207Z-eventbridgev2-creates-no-longer-refuse-a-clienttoken-less.md reports the OPPOSITE direction (a 200 where the validation-errors fixture records a 400) and explicitly states this step passed at that time; the resolved issues 20261116T144630Z, 20261118T173127Z and 20261121T184930Z filed this same refusal and are marked fixed, so this is a reopening of that behaviour and not covered by them. Replay reported owned_by empty and stub_path empty for this cluster.

Traces: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#4.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health 200 and the data listener accepting): 19 fixtures replayed, 212 steps — 201 passed, 3 mismatched, 8 blocked, 0 errored, score 94.8%, 3 divergence clusters.

[mismatch] eventbridgev2 CreateEventBus, fixture eventbridgev2-subscriber-delivers-published-event-to-sqs, step task#4, cluster of 1 (affected: eventbridgev2-subscriber-delivers-published-event-to-sqs#task#4), stub_path empty, owned_by empty:
  divergence_key: service=eventbridgev2|CreateEventBus|status=200->400|keys=$.CreationTime,$.EventBusArn,$.Name,$.State,$.StorageConfiguration,status
  status: expected 200, got 400
  $.CreationTime: missing (expected '<shaped-not-asserted>', got None)
  $.EventBusArn: missing (expected an event-busv2 ARN of the created bus, got None)
  $.Name: missing (expected the requested bus name, got None)
  $.State: missing (expected 'CREATING', got None)
  $.StorageConfiguration: missing (expected {'RetentionPeriodInDays': 1, 'RetentionWindowStartTime': '<shaped-not-asserted>'}, got None)

Expected: HTTP 200 with EventBusArn / Name / State 'CREATING' / CreationTime / StorageConfiguration present, and the bus left in the store. The recorded ARN id, bus-name suffix and timestamps are per-run values ('<shaped-not-asserted>') and are not requirements.
Actual: HTTP 400 carrying the service-common InvalidInputException (Message 'ClientToken is required' — wholly fixed text with the modeled member name) and none of the output members; no bus is created, which is why the 8 downstream steps of the fixture are blocked.

Code carrying the behaviour in the CURRENT checkout (orientation only): services/service-com-amazonaws-eventbridgev2-awseventsv2/src/ops/create_event_bus.rs:218-223 refuses the request up front via crate::state::states_no_idempotency_token(input.client_token.as_deref()) with crate::state::idempotency_token_required(); services/service-com-amazonaws-eventbridgev2-awseventsv2/src/state.rs:186-203 defines that helper as client_token.is_none_or(str::is_empty) and the message as format!("{CLIENT_TOKEN_MEMBER} is required"), so an OMITTED token and an empty one are refused identically.

Model evidence (smithy_query on services/service-com-amazonaws-eventbridgev2-awseventsv2/smithy-model/com-amazonaws-eventbridgev2-awseventsv2.json): CreateEventBusRequest required = {Name}; ClientToken @idempotencyToken, @length 1..64, @pattern ^[\u0021-\u007E]+$, NOT required; output members EventBusArn/Name/Description/EncryptionConfiguration/StorageConfiguration(StorageConfigurationOutput: RetentionPeriodInDays @range 1..365, RetentionWindowStartTime)/State(BusState: CREATING|CREATE_FAILED|UPDATING|UPDATE_FAILED|DELETING|ACTIVE|DELETE_FAILED)/StateReason/CreationTime; errors as listed above with InvalidInputException @httpError 400.

## Steps to Reproduce
1. git_clone this repository, then call replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Replay fixture eventbridgev2-subscriber-delivers-published-event-to-sqs up to step task#4: its earlier steps (the SQS queue and IAM setup) pass.
3. Step task#4 sends the recorded rpcv2Cbor AWSEventsV2.CreateEventBus request — Name a model-valid bus name, StorageConfiguration.RetentionPeriodInDays 1, and NO ClientToken member.
4. Observe HTTP 400 with the service-common InvalidInputException ('ClientToken is required') and no output members, where HTTP 200 with EventBusArn / Name / State 'CREATING' / CreationTime / StorageConfiguration was recorded.
5. Confirm nothing was minted: ListEventBuses / DescribeEventBus for that name finds no bus, and the fixture's remaining steps (CreateSubscriber, PutEvents and the delivery checks) are blocked for want of it.
6. Before submitting, re-replay BOTH eventbridgev2-subscriber-delivers-published-event-to-sqs#task#4 and eventbridgev2-create-event-bus-validation-errors#task#1 (which records 400 / InvalidInputException / 'ClientToken is required') and confirm they pass TOGETHER: a blanket reinstatement of the rule breaks the first, a blanket removal breaks the second.
7. After the fix, re-replay eventbridgev2-subscriber-delivers-published-event-to-sqs#task#4 and confirm the recorded status and output members.
