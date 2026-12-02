Issue-Source: trace-sweep-divergence
Issue-Trace: eventbridgev2-event-source-and-subscriber-reference-missing-bus
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eventbridgev2-event-source-and-subscriber-reference-missing-bus
Issue-Shape-Id: com.amazonaws.eventbridgev2#AWSEventsV2
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|$.Message
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|$.__type
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|status
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# eventbridgev2 CreateSubscriber resolves the named event bus before refusing a ClientToken-less create, answering 404 ResourceNotFoundException instead of 400 InvalidInputException

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSubscriber

## Description
ONE cause, on service token eventbridgev2 (sdkId EventBridgeV2, AWSEventsV2 v2025-05-15, rpcv2Cbor; model services/service-com-amazonaws-eventbridgev2-awseventsv2/smithy-model/com-amazonaws-eventbridgev2-awseventsv2.json).

Cause 1 of 1: CreateSubscriber answers HTTP 404 ResourceNotFoundException for a create that is BOTH missing its ClientToken and names an event bus that does not exist, where the recording shows HTTP 400 InvalidInputException / 'ClientToken is required' (fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#3).

AWS: recorded behavior only for the client-token requirement itself. Smithy (com.amazonaws.eventbridgev2#CreateSubscriber) marks Name, EventBusArn and InvokeConfiguration @required and models ClientToken as @idempotencyToken with @length 1..64 and @pattern ^[\u0021-\u007E]+$ — i.e. not @required — and models BOTH InvalidInputException (errorKind client, @httpError 400, 'A request parameter is missing or not valid.') and ResourceNotFoundException (errorKind client, @httpError 404) among this operation's errors. The recorded response for this step is HTTP 400 with __type 'com.amazon.nexus.v20250515.exceptions#InvalidInputException' and Message 'ClientToken is required', even though the request's EventBusArn names a bus that was never created. So the requirement has two halves: (a) for this request shape the service treats the absent/unusable client token as a parameter fault of the InvalidInputException class, and (b) parameter-level refusals of that class are answered BEFORE the event bus the request names is resolved, so the 400 wins whenever both faults are present. The message 'ClientToken is required' is wholly fixed text — it interpolates nothing from the request or from state, and the token 'ClientToken' in it is the modeled member name, not a request value.

Emulator: HTTP 404 with __type 'ResourceNotFoundException' and Message 'Event bus not found: <bus name taken from the request's EventBusArn>'. No client-token requirement is enforced anywhere on the path: the modelled front door (src/service.rs override_operation -> validation::refusal_table) only refuses what the model constrains, and ClientToken is not @required there, so nothing refuses its absence; the handler then locks the store and resolves the named bus, and that lookup is the error that is answered. Both the status/code and the message diverge, and the emulator's message interpolates the requested bus name where the required answer is the fixed 'ClientToken is required'.

Why: a client gets the wrong diagnosis and the wrong retry class. A 404 ResourceNotFoundException tells it to create or wait for an event bus, when the real defect is in its own request parameters; retry and alarm logic keyed on 400 (permanent, fix the request) vs 404 (resource missing) takes the wrong branch, and a caller that omits a required parameter goes hunting a non-existent resource problem. Conversely, a well-formed create against a genuinely missing bus and a malformed create against the same bus are indistinguishable.

Fix: the CreateSubscriber handler's validation ordering in services/service-com-amazonaws-eventbridgev2-awseventsv2/src/ops/create_subscriber.rs — the request-only refusals already answered ahead of the store (requested_run_state, filter_configuration_fault, invoke_configuration_fault) must be joined by the client-token requirement, raised from the request alone and before the store is locked and the bus resolved, so a request invalid in itself is refused for that and never reaches the bus lookup. Keep the ResourceNotFoundException path for requests whose own parameters are valid, and keep the existing Some(token) idempotent-replay / IdempotentParameterMismatchException behavior for creates that do state a token. The handler's own comment at create_subscriber.rs:404-408 asserts that a create stating no token is 'refused for it at this service's front door (crate::service::validation)' — that refusal does not exist, since the model does not mark ClientToken @required, so the rule has to be stated explicitly rather than assumed.

Traces: eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#3.

Open issues named because they look similar and do NOT carry this step's replay key (replay reported owned_by empty for this cluster, so it is filed here): 20261113T174325Z-eventbridgev2-subscriber-error-paths-answer-the-wrong-status.md describes the same shape of fault as its 'Cause 5 of 7' and even names this fixture step in its prose, but its Issue-Trace/Issue-Step bind eventbridgev2-create-subscriber-filter-and-target-validation#task#3 and its Issue-Trace-Ids list bare fixture ids, so this step is not in its replay pointer; 20261127T021207Z-eventbridgev2-creates-no-longer-refuse-a-clienttoken-less.md carries the SIBLING steps task#1/task#2 of the same ordering fault on CreateEventBus and CreateEventSource and explicitly excludes this CreateSubscriber step; 20261129T140444Z-eventbridgev2-createeventbus-refuses-a-clienttoken-less-create-with.md reports the OPPOSITE direction (a 400 where a 200 was recorded) on CreateEventBus, so a blanket reinstatement of the client-token rule across every create must be reconciled against it rather than applied unconditionally.

## Evidence
Replay of wire corpus simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, '/__admin/health answered 200 and the data listener accepts'): 19 fixtures replayed, 212 steps — 209 passed, 3 mismatched, 0 blocked, 0 errored, score 98.6%, 3 divergence clusters. Two clusters carry a non-empty owned_by (20261127T021207Z-eventbridgev2-creates-no-longer-refuse-a-clienttoken-less.md) and are not re-filed; the cluster below is the only one with owned_by empty and stub_path empty.

[mismatch] Cause 1 — eventbridgev2 CreateSubscriber, fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#3 (cluster of 1, affected: eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#3):
  divergence_key: service=eventbridgev2|CreateSubscriber|status=400->404|keys=$.Message,$.__type,status
  status: expected 400, got 404
  $.__type: value_mismatch (expected 'com.amazon.nexus.v20250515.exceptions#InvalidInputException', got 'ResourceNotFoundException')
  $.Message: value_mismatch (expected 'ClientToken is required', got 'Event bus not found: sim2real-probe-ebv2-missing')
  Expected: HTTP 400, __type 'com.amazon.nexus.v20250515.exceptions#InvalidInputException', Message 'ClientToken is required' (entirely fixed text; the only variable-looking token, 'ClientToken', is the modeled member name) — the parameter fault answered before the named bus is resolved, and no subscriber created.
  Actual: HTTP 404, __type 'ResourceNotFoundException', Message 'Event bus not found: <name>' where <name> is interpolated from the request's EventBusArn; the recorded run's value 'sim2real-probe-ebv2-missing' is that run's generated bus name and is not itself part of the requirement.

Model references (same model file, via smithy_query operation=CreateSubscriber): CreateSubscriberRequest required = {Name, EventBusArn, InvokeConfiguration}; ClientToken @idempotencyToken, @length 1..64, @pattern ^[\u0021-\u007E]+$, NOT required; errors include InvalidInputException (client, httpError 400) and ResourceNotFoundException (client, httpError 404), alongside IdempotentParameterMismatchException/409, AccessDeniedException/403, InvalidStateException/409, LimitExceededException/400, ResourceAlreadyExistsException/409, ThrottlingException/429, InternalException/500.

Code carrying the behavior in the CURRENT checkout (orientation only): services/service-com-amazonaws-eventbridgev2-awseventsv2/src/ops/create_subscriber.rs:283-322 — the request-only refusals that DO run before the store (requested_run_state, filter_configuration_fault, invoke_configuration_fault), none of which concerns ClientToken; :324-334 — state.settle_lifecycles(now) then `let Some(bus) = state.bus(&input.event_bus_arn) else { ... crate::state::event_bus_not_found(&input.event_bus_arn) }`, the 404 actually served; :399-409 — the client token is consulted only as `crate::state::idempotency_token_of(input.client_token.as_deref())` for idempotent replay, under a comment claiming a token-less create was already refused at the front door; services/service-com-amazonaws-eventbridgev2-awseventsv2/src/service.rs:166-200 — that front door refuses only model-stated violations, and the model does not mark ClientToken @required.

## Steps to Reproduce
1. git_clone this repo, then replay_wire_corpus (trace set simparity-wire-aws-v1), which builds and boots the emulator from the checkout.
2. Cause 1 — fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#3: send that fixture's recorded rpcv2Cbor AWSEventsV2.CreateSubscriber request, whose EventBusArn names an event bus that was never created and which carries no usable ClientToken. Observe HTTP 404 / __type 'ResourceNotFoundException' / Message 'Event bus not found: <requested bus name>' where HTTP 400 / __type 'com.amazon.nexus.v20250515.exceptions#InvalidInputException' / Message 'ClientToken is required' was recorded — i.e. the bus lookup is reached before any parameter check.
3. Confirm the ordering half independently: repeat the same CreateSubscriber request WITH a valid ClientToken (1..64 chars matching ^[\u0021-\u007E]+$) and confirm 404 ResourceNotFoundException is then the correct answer. The 400 must win only while the parameter fault is present.
4. Confirm nothing is minted by the refused create: after step 2, list/describe subscribers on that bus name and confirm no subscriber exists.
5. Reconcile before submitting: re-replay the sibling create steps that bound the same rule in both directions — eventbridgev2-create-event-bus-validation-errors#task#1 and eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#2 (open issue 20261127T021207Z) and the 200-expecting create behind open issue 20261129T140444Z — and confirm they pass together with this step; a blanket reinstatement or a blanket removal of the client-token rule breaks one side.
6. After the fix, re-replay eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#3 and confirm the recorded status, __type and Message are all answered.
