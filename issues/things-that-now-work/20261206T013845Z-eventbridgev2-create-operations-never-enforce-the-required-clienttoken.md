Issue-Source: trace-sweep-divergence
Issue-Trace: eventbridgev2-create-event-bus-validation-errors
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: eventbridgev2-create-event-bus-validation-errors eventbridgev2-event-source-and-subscriber-reference-missing-bus
Issue-Shape-Id: com.amazonaws.eventbridgev2#AWSEventsV2
Issue-Key: eventbridgev2|CreateEventBus|4xx->2xx|$.Message
Issue-Key: eventbridgev2|CreateEventBus|4xx->2xx|$.__type
Issue-Key: eventbridgev2|CreateEventBus|4xx->2xx|status
Issue-Key: eventbridgev2|CreateEventSource|4xx->4xx|$.Message
Issue-Key: eventbridgev2|CreateEventSource|4xx->4xx|$.__type
Issue-Key: eventbridgev2|CreateEventSource|4xx->4xx|status
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|$.Message
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|$.__type
Issue-Key: eventbridgev2|CreateSubscriber|4xx->4xx|status
Issue-Commit: 0718644a683bced12958bbfa91e8a60f4bc245b1

# eventbridgev2 Create* operations never enforce the required ClientToken, returning success or ResourceNotFoundException instead of InvalidInputException

> _Note: this issue was identified against the code base at commit `0718644a683bced12958bbfa91e8a60f4bc245b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventBus

## Description
The emulator's eventbridgev2 resource-creation operations do not implement the ClientToken presence check that AWS applies to this service's Create* family, and on the two operations that also take an EventBusArn it performs the referenced-bus lookup before any input validation. A request that omits ClientToken is therefore either accepted outright or refused for the wrong reason, with the wrong HTTP status and the wrong error shape. Three causes, one root fault, all on the eventbridgev2 service.

Cause 1 of 3: CreateEventBus accepts a request with no ClientToken. Fixture eventbridgev2-create-event-bus-validation-errors, step task#1.
AWS: Smithy model com-amazonaws-eventbridgev2-awseventsv2, CreateEventBus.ClientToken -> ClientToken, @idempotencyToken, @length min 1 max 64, @pattern ^[\u0021-\u007E]+$; modeled error InvalidInputException with @httpError 400. The member is not @required in the model, but the recorded AWS response shows the service enforces it at runtime (the SDK normally auto-fills an idempotency token, so a request that reaches the service without one is rejected): recorded behavior is HTTP 400 with the awsJson error discriminator __type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException" and Message = "ClientToken is required". In that message the entire text "ClientToken is required" is fixed text for this error class; its only variable part is the input member name, which is "ClientToken" for this member. Nothing in it is derived from the request payload or from emulator state.
Emulator: returns HTTP 200 with a normal CreateEventBus success body. Replay reports status: expected 400, got 200; $.__type missing (expected 'com.amazon.nexus.v20250515.exceptions#InvalidInputException', got None); $.Message missing (expected 'ClientToken is required', got None). The bus is created as a side effect.
Why: a client that relies on AWS rejecting a token-less create will, against the emulator, silently create a non-idempotent resource. Retry logic that depends on IdempotentParameterMismatchException/idempotent replay has no token to key on, so a retried create duplicates or clobbers a bus, and negative tests asserting the 400 pass only against AWS.
Fix: CreateEventBus's input validation in the eventbridgev2 handler — add the ClientToken presence check and emit InvalidInputException (400) from it before any state mutation.
Traces: eventbridgev2-create-event-bus-validation-errors#task#1.

Cause 2 of 3: CreateEventSource reports the missing bus instead of the missing ClientToken. Fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#2.
AWS: Smithy: CreateEventSource input requires Name, EventBusArn and Configuration; ClientToken is @idempotencyToken with @length 1..64 and @pattern ^[\u0021-\u007E]+$; errors include both InvalidInputException (@httpError 400) and ResourceNotFoundException (@httpError 404). Recorded behavior: for a request that both omits ClientToken and names a non-existent event bus, AWS answers HTTP 400, __type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException", Message = "ClientToken is required" — i.e. input validation is evaluated before the referenced-resource lookup. Fixed text: "ClientToken is required"; variable part: the member name only.
Emulator: returns HTTP 404 with __type = "ResourceNotFoundException" and Message = "Event bus not found: <bus-name>" (replay: status expected 400, got 404; $.__type value_mismatch; $.Message value_mismatch). Besides the ordering fault, the discriminator is an unqualified "ResourceNotFoundException" rather than the service's fully qualified com.amazon.nexus.v20250515.exceptions#... form, and the message text is emulator-authored.
Why: a client gets a 404 for what AWS classifies as a 400 client-input fault. Retryable/terminal classification and error-branching by code both go the wrong way: callers that create-the-bus-then-retry on ResourceNotFoundException will loop against the emulator, and callers that surface "fix your request" on InvalidInputException never do so.
Fix: CreateEventSource's validation in the eventbridgev2 handler — run ClientToken (and other input) validation before the EventBusArn state lookup, and emit the qualified InvalidInputException discriminator from the serializer.
Traces: eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#2.

Cause 3 of 3: CreateSubscriber has the identical ordering fault. Fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#3.
AWS: Smithy: CreateSubscriber input requires Name, EventBusArn and InvokeConfiguration; ClientToken is @idempotencyToken with @length 1..64 and @pattern ^[\u0021-\u007E]+$; errors include InvalidInputException (@httpError 400) and ResourceNotFoundException (@httpError 404). Recorded behavior: HTTP 400, __type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException", Message = "ClientToken is required", for a request missing ClientToken whose EventBusArn names a bus that does not exist. Fixed text: "ClientToken is required"; variable part: the member name only.
Emulator: returns HTTP 404 with __type = "ResourceNotFoundException" and Message = "Event bus not found: <bus-name>" (replay: status expected 400, got 404; $.__type and $.Message both value_mismatch).
Why: same as cause 2 — the wrong status class and the wrong error code for a malformed request, so client-side error handling for subscriber creation branches incorrectly and the idempotency token is never required.
Fix: CreateSubscriber's validation in the eventbridgev2 handler — same reordering and same InvalidInputException emission as cause 2; the check belongs in shared Create* input validation so all three operations share it.
Traces: eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#3.

Not covered by any open issue: the four open eventbridgev2 issues concern subscriber SNS delivery (20261113T094431Z-...), PutRawEvents per-entry wording (20261118T030000Z-...), GetResourcePolicy's ResourceNotFoundException message (20261120T125732Z-...) and PutEvents against a non-ACTIVE bus (20261127T111942Z-...). None of them touches ClientToken validation or Create* validation ordering.

## Evidence
Replay of trace set simparity-wire-aws-v1 (19 fixtures, 212 steps, 209 passed, 3 mismatched).

Cause 1 — eventbridgev2-create-event-bus-validation-errors#task#1, CreateEventBus:
  expected: HTTP 400, $.__type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException", $.Message = "ClientToken is required"
  actual:   HTTP 200, no $.__type, no $.Message (success body returned)
  detail: "status: expected 400, got 200 / $.__type: missing / $.Message: missing"

Cause 2 — eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#2, CreateEventSource:
  expected: HTTP 400, $.__type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException", $.Message = "ClientToken is required"
  actual:   HTTP 404, $.__type = "ResourceNotFoundException", $.Message = "Event bus not found: <bus-name>"

Cause 3 — eventbridgev2-event-source-and-subscriber-reference-missing-bus#task#3, CreateSubscriber:
  expected: HTTP 400, $.__type = "com.amazon.nexus.v20250515.exceptions#InvalidInputException", $.Message = "ClientToken is required"
  actual:   HTTP 404, $.__type = "ResourceNotFoundException", $.Message = "Event bus not found: <bus-name>"

Model evidence (services/service-com-amazonaws-eventbridgev2-awseventsv2/smithy-model/com-amazonaws-eventbridgev2-awseventsv2.json): all three operations declare a ClientToken member (@idempotencyToken, @length 1..64, @pattern ^[\u0021-\u007E]+$) and all three list InvalidInputException with @httpError 400; CreateEventSource and CreateSubscriber additionally list ResourceNotFoundException with @httpError 404, which the emulator is returning in its place.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay fixture eventbridgev2-create-event-bus-validation-errors, step task#1 — a CreateEventBus (awsJson target AWSEventsV2.CreateEventBus) carrying a valid Name and no ClientToken member. Observe HTTP 200 and a success body; AWS answers HTTP 400 with __type "com.amazon.nexus.v20250515.exceptions#InvalidInputException" and Message "ClientToken is required".
4. Cause 2: replay fixture eventbridgev2-event-source-and-subscriber-reference-missing-bus, step task#2 — a CreateEventSource whose EventBusArn names an event bus that was never created and whose payload omits ClientToken. Observe HTTP 404 / ResourceNotFoundException / "Event bus not found: <bus-name>"; AWS answers HTTP 400 / InvalidInputException / "ClientToken is required".
5. Cause 3: replay the same fixture, step task#3 — a CreateSubscriber against that same non-existent bus with no ClientToken. Observe the same 404 ResourceNotFoundException instead of the 400 InvalidInputException.
6. Each of the three steps must pass before the issue is closed.

## Resolution note (for the next sweep of this service)
Resolved by requiring the member: a call of this service whose input declares `ClientToken` is
refused `400` `InvalidInputException` / `ClientToken is required` when the request states no value
that member could carry — the member omitted, or stated with a value of zero length — decided from
the request alone, before any resource the request names is resolved. All three steps above pass.

This rule has been filed in BOTH directions several times (20261116T144630Z, 20261118T173127Z,
20261121T184930Z, 20261125T160355Z, 20261127T021207Z, 20261129T140444Z), because the corpus itself
disagrees about it: the three steps above record `400` / "ClientToken is required" for a create
carrying no `ClientToken`, while `eventbridgev2-subscriber-delivers-published-event-to-sqs#task#4`
records `200` for a `CreateEventBus` whose stored request also carries no `ClientToken`, and will
diverge under this rule. The two readings were reconciled in favour of the requirement because the
evidence is asymmetric, not because the 200 was overlooked: a recorded `400` whose `Message` names
the member can only come from the service enforcing it, whereas a recorded `200` whose request
lacks a member every code-generated client fills in automatically ("The SDK generates one
automatically when the field is omitted" — the member's own documentation) is equally consistent
with that generated token not being part of the recording. The earlier reconciliation attempt
(refuse a stated-but-empty token, serve an omitted one) was implemented and does NOT separate the
two: the request replayed for the validation-errors step states the member not at all. A sweep that
re-files the 200-expecting step should weigh that asymmetry rather than flip the rule back.
