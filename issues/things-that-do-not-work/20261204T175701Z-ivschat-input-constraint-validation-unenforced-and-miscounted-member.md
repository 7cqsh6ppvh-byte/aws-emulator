Issue-Source: trace-sweep-divergence
Issue-Trace: ivschat-send-event-refusals
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ivschat-send-event-refusals ivschat-delete-message-refusals
Issue-Shape-Id: com.amazonaws.ivschat#AmazonInteractiveVideoServiceChat
Issue-Key: ivschat|SendEvent|4xx->2xx|$.Code
Issue-Key: ivschat|SendEvent|4xx->2xx|$.Details
Issue-Key: ivschat|SendEvent|4xx->2xx|$.Message
Issue-Key: ivschat|SendEvent|4xx->2xx|$.RequestID
Issue-Key: ivschat|SendEvent|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: ivschat|SendEvent|4xx->2xx|status
Issue-Key: ivschat|DeleteMessage|4xx->4xx|$.Details.fieldList[*].message
Issue-Key: ivschat|DeleteMessage|4xx->4xx|$.Message
Issue-Commit: d88637b76140a11a30662c46103715cfed992ddb

# ivschat input constraint validation: unenforced and miscounted member limits

> _Note: this issue was identified against the code base at commit `d88637b76140a11a30662c46103715cfed992ddb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendEvent

## Description
Two causes, both in how the ivschat emulator applies the input constraints AWS applies before an operation does any work. Both are request-validation defects on the same service: one limit is not enforced at all, the other is enforced but measured in the wrong unit, so the ValidationException message reports a wrong value.

Cause 1 of 2: SendEvent does not enforce the documented 1 KB limit on the `attributes` map, so an oversized event is accepted instead of refused.
AWS: Smithy model com.amazonaws.ivschat#SendEvent — input member `attributes` (EventAttributes, map<String,String>) is documented "Application-defined metadata to attach to the event sent to clients. The maximum length of the metadata is 1 KB total." SendEvent models ValidationException (HTTP 400, members `message` required, `reason` required of ValidationExceptionReason, `fieldList` of ValidationExceptionField). AWS refuses a request whose attributes payload exceeds that 1 KB total with HTTP 400, `x-amzn-errortype` naming ValidationException, body Code "ValidationException", Message "Request member: attributes failed to satisfy the constraints: attributes payload size exceeded", and Details {"reason": "FIELD_VALIDATION_FAILED", "fieldList": [{"name": "attributes", "message": "attributes payload size exceeded"}]}. In that message the fixed text is "Request member: ", " failed to satisfy the constraints: " and the per-field text "attributes payload size exceeded"; the only variable part is the offending member name, taken from the request — here `attributes`, which is also the `name` of the single fieldList entry. `reason` is the modeled enum value FIELD_VALIDATION_FAILED. RequestID and x-amzn-errortype are per-run/shape values and are not asserted literally.
Emulator: the step replays SendEvent with an attributes payload over 1 KB and the emulator answers HTTP 200 with a minted operation id. Replay reports: status expected 400, got 200; $.Code missing (expected 'ValidationException'); $.Message missing (expected 'Request member: attributes failed to satisfy the constraints: attributes payload size exceeded'); $.Details missing (expected {'fieldList': [{'message': 'attributes payload size exceeded', 'name': 'attributes'}], 'reason': 'FIELD_VALIDATION_FAILED'}); $.RequestID and $headers.x-amzn-errortype missing. The handler validates only the room's existence and then mints an id; nothing measures the attributes payload.
Why: a client that relies on AWS rejecting an oversized event payload sees the emulator accept it and return a success id. Code paths that size, trim, split or surface an error for event metadata are never exercised, and tests asserting the documented 400/ValidationException pass against AWS but fail against the emulator (or, worse, the emulator trains the client to send payloads AWS will reject in production).
Fix: SendEvent's input validation — add the documented attributes payload-size check to the SendEvent request validation path (before the handler body does its work), raising the modeled ValidationException with reason FIELD_VALIDATION_FAILED and a single fieldList entry for `attributes`, so the serializer emits the 400 shape above.
Traces: ivschat-send-event-refusals#task#7 (SendEvent, mismatch, expected 400, got 200).

Cause 2 of 2: DeleteMessage's `reason` length refusal reports the wrong measured length in its ValidationException message.
AWS: Smithy model com.amazonaws.ivschat#DeleteMessage — input member `reason` targets Reason, a string with @length min 1 max 256; DeleteMessage models ValidationException (HTTP 400). AWS refuses an over-long `reason` with the message "DeleteMessage.reason is required to have a maximum length of 256, found <n>", repeated as the fieldList entry's `message`. Fixed text: "<Operation>.<member> is required to have a maximum length of ", ", found ". Variable parts: the operation and member name (DeleteMessage.reason), the modeled maximum (256, from the @length trait) and <n>, the length of the value actually supplied — measured the way AWS measures a @length constraint on a string, i.e. in characters of the string, not in encoded bytes.
Emulator: the emulator does produce HTTP 400 with the right error class and message template, but computes <n> wrongly: for the recorded request it reports "...maximum length of 256, found 271" where AWS reports "...found 257", on both $.Message and $.Details.fieldList[0].message. Hypothesis: the validator measures the UTF-8 encoded byte length instead of the string's character length, so a value containing multi-byte characters counts higher than the length AWS reports (and, at the boundary, a value AWS accepts could be refused).
Why: the error message is part of the contract. A client that parses or asserts the reported length — or that trims the value to the reported overage before retrying — computes the wrong correction, and the limit the emulator enforces is not the limit AWS enforces for any non-ASCII reason string.
Fix: the shared constraint validator that walks DELETE_MESSAGE_INPUT_SCHEMA before the handler runs (the handler at services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/ops/delete_message.rs:150 documents that modeled constraints are refused ahead of it) — measure a string @length constraint in characters rather than encoded bytes, and report that same count as <n> in the message and in the fieldList entry.
Traces: ivschat-delete-message-refusals#task#5 (DeleteMessage, mismatch, 400 vs 400, $.Message and $.Details.fieldList[0].message).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 57 steps, 54 passed, 3 mismatched, score 94.7%).

Cause 1 — fixture ivschat-send-event-refusals, step task#7, operation SendEvent, verdict mismatch, expected_status 400, actual_status 200:
  status: expected 400, got 200
  $.Code: missing (expected 'ValidationException', got None)
  $.Message: missing (expected 'Request member: attributes failed to satisfy the constraints: attributes payload size exceeded', got None)
  $.Details: missing (expected {'fieldList': [{'message': 'attributes payload size exceeded', 'name': 'attributes'}], 'reason': 'FIELD_VALIDATION_FAILED'}, got None)
  $.RequestID: missing; $headers.x-amzn-errortype: missing
  Model backing the expectation: SendEventRequest.attributes doc "The maximum length of the metadata is 1 KB total."; SendEvent errors include ValidationException (httpError 400) with required `message`/`reason` and `fieldList`; ValidationExceptionReason values UNKNOWN_OPERATION | FIELD_VALIDATION_FAILED | OTHER.
  Code: services/service-com-amazonaws-ivschat-amazoninteractivevideoservicechat/src/ops/send_event.rs:144-175 — handle() checks only store.room(...) then mint_operation_id(); no attributes size check anywhere.

Cause 2 — fixture ivschat-delete-message-refusals, step task#5, operation DeleteMessage, verdict mismatch, expected_status 400, actual_status 400:
  $.Message: value_mismatch (expected 'DeleteMessage.reason is required to have a maximum length of 256, found 257', got 'DeleteMessage.reason is required to have a maximum length of 256, found 271')
  $.Details.fieldList[0].message: same value_mismatch
  Model backing the expectation: DeleteMessageRequest.reason -> Reason, string @length {min:1, max:256}.
  Only the measured-length value diverges; status, error class and message template already match, so the defect is the unit the length is measured in (bytes vs characters), not the wording.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout (the replay harness does this automatically).
2. Call replay_wire_corpus() for trace set simparity-wire-aws-v1.

Cause 1: replay fixture ivschat-send-event-refusals, step task#7 — POST /SendEvent with a valid existing roomIdentifier ARN, a valid eventName, and an `attributes` map whose total payload exceeds 1 KB. AWS answers HTTP 400 with x-amzn-errortype ValidationException and body Code 'ValidationException', Message 'Request member: attributes failed to satisfy the constraints: attributes payload size exceeded', Details.reason 'FIELD_VALIDATION_FAILED' and one fieldList entry {name: 'attributes', message: 'attributes payload size exceeded'}. The emulator answers HTTP 200 with a minted id.

Cause 2: replay fixture ivschat-delete-message-refusals, step task#5 — POST /DeleteMessage with a valid roomIdentifier and 12-char id and a `reason` string that is 257 characters long but longer than 257 bytes when UTF-8 encoded. AWS answers HTTP 400 ValidationException with Message 'DeleteMessage.reason is required to have a maximum length of 256, found 257' (and the same text in Details.fieldList[0].message). The emulator answers the same 400 but reports 'found 271' — the encoded byte count — in both places.
