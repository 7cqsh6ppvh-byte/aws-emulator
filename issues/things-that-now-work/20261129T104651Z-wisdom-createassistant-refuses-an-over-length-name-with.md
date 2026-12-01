Issue-Source: trace-sweep-divergence
Issue-Trace: wisdom-assistant-creation-errors
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: wisdom-assistant-creation-errors
Issue-Shape-Id: com.amazonaws.wisdom#WisdomService
Issue-Key: wisdom|CreateAssistant|4xx->4xx|$.message
Issue-Key: wisdom|CreateAssistant|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: 2be4f5ca0893d88ecbca6ce7a9100715afe86670

# wisdom CreateAssistant refuses an over-length name with the shaped ValidationException constraint sentence instead of the 400 BadRequestException Invalid request body refusal

> _Note: this issue was identified against the code base at commit `2be4f5ca0893d88ecbca6ce7a9100715afe86670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAssistant

## Description
ONE net-new root cause found by replaying the wire corpus (trace set simparity-wire-aws-v1) against the `wisdom` service. The `wisdom` wire key is served by the QConnect crate (services/service-com-amazonaws-qconnect-wisdomservice/src/service.rs documents that the legacy com-amazonaws-wisdom-wisdomservice crate answers only under its own administrative registration key), so this is a defect of that crate's input-refusal path.

=== Cause 1 of 1: a body member that breaks its modeled @length bound on CreateAssistant is refused as a shaped ValidationException constraint violation instead of AWS's body-level refusal ===

AWS: Smithy (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json) - CreateAssistant is POST /assistants; its required `name` targets `Name` with @length min 1 max 255 and @pattern ^[a-zA-Z0-9\s_.,-]+ ; the operation models AccessDeniedException (403), ConflictException (409), ServiceQuotaExceededException (402), UnauthorizedException (401) and ValidationException (400) - it declares NO BadRequestException, and neither does any other operation of either model of this endpoint. The CLASSIFICATION of an over-long `name` inside the request BODY is therefore recorded behavior only: the recording shows the live service refuses a `name` longer than 255 characters (the recorded request sends a 303-character value that satisfies the @pattern) with HTTP 400, header `x-amzn-errortype: BadRequestException` and body `{"message":"Invalid request body"}`. That message is entirely FIXED text - it carries no part taken from the request or from state: it names neither the rejected value, nor the member path `name`, nor the limit 255. Hypothesis: the live front door rejects the body when it is read against the shape, BEFORE any member-level constraint renderer runs, so this class is the deserialization-boundary refusal rather than the validation one.

Emulator: the status class is right (400), but the error code and the message are not. It answers `x-amzn-errortype: ValidationException` with the shared constraint sentence `1 validation error detected: Value '<the name sent>' at 'name' failed to satisfy constraint: Member must have length less than or equal to 255`. In that emulator sentence the fixed text is `1 validation error detected: Value '` / `' at '` / `' failed to satisfy constraint: Member must have length less than or equal to `, the quoted value is the `name` taken from the request, `name` is the member path and `255` is the limit from the model - none of which AWS sends for this refusal. The refusal comes from the centralized request walk, not from the handler: services/service-com-amazonaws-qconnect-wisdomservice/src/service.rs `override_refusal` (~lines 423-455) hands EVERY framework-level refusal of this service to `service_common::aws_validation_refusal` (via `in_lexicographic_enum_order`), and the CreateAssistant handler itself never inspects `name`'s length.

Why: a client's error handling keys on the error CODE, not only on the status. A caller written against AWS that matches the fixed text `Invalid request body` (or the recorded `BadRequestException` code) to detect a body it must rebuild never matches on the emulator; conversely a caller that catches the modeled `ValidationException` catches this on the emulator and does not catch it in production, so the branch it takes - and whatever it re-renders to its own user from the message - differs between the two. The emulator is also strictly more informative than the service, which lets a client ship a dependency on member paths and limits AWS never discloses for this class.

Fix: the input-refusal classification for CreateAssistant in the QConnect crate - the request walk's refusal seam (`override_refusal` in services/service-com-amazonaws-qconnect-wisdomservice/src/service.rs) and the boundary it delegates to. A body member whose value the service will not bind must be refused with HTTP 400, the recorded non-ValidationException error type and the fixed body `{"message":"Invalid request body"}`, while the shaped ValidationException stays for the constraint classes AWS does render that way (this service's httpLabel @pattern, @range and query @length refusals, which pass in this corpus).

Traces: wisdom-assistant-creation-errors#task#1.

Not covered by any open issue: the replay reported this cluster with an EMPTY owned_by and no stub_path. Open issue 20261129T064201Z-wisdom-searchcontent-refuses-an-out-of-set-searchexpression.md is the SAME family on a different operation and a different constraint (an out-of-set enum token in the SearchContent `searchExpression`); its cause 1 covers only that operation's enum path, so closing it must not be assumed to close this one - a fix must be applied to the CreateAssistant body path too, and the direction per operation must stay as recorded (open issue 20261127T234914Z-wisdom-seven-wire-divergences-in-the-knowledge-base.md contains the MIRROR-IMAGE defect for StartImportJob, where the emulator sends BadRequestException and AWS renders the ValidationException sentence).

## Evidence
Replay of trace set simparity-wire-aws-v1 against this checkout: 18 fixtures, 128 steps - 105 passed, 23 mismatched, 0 errored, 0 blocked, score 82.0%, emulator_up=true, bootstrap_signal=false, 11 divergence clusters (every one service `wisdom`). This cluster carries stub_path="" and owned_by=[] (net-new), affected_count 1.

wisdom-assistant-creation-errors#task#1, CreateAssistant, divergence_key `wisdom|CreateAssistant|status=400->400|keys=$.message,$headers.x-amzn-errortype` - status matched (400 expected, 400 actual), the error code and the message diverged:

  $headers.x-amzn-errortype expected (AWS, recorded): 'BadRequestException'
  $headers.x-amzn-errortype actual   (emulator):      'ValidationException'
  $.message expected (AWS, recorded): 'Invalid request body'
  $.message actual   (emulator):      "1 validation error detected: Value 'xxxxxxxx…(303 x characters)…xxx' at 'name' failed to satisfy constraint: Member must have length less than or equal to 255"

Fixed vs variable parts: AWS's message for this class is 100% fixed text ('Invalid request body'); there is no request- or state-derived part to render, and the error code is fixed too. In the emulator's message the only non-fixed parts are the quoted `name` value (from the request), the member path `name` and the limit `255` (from the model) - AWS sends none of them here. The 303-character value in the recording is one run's filler; the requirement is the refusal class for ANY `name` past the modeled 255, not that literal string.

Model grounding (smithy_query, services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json): CreateAssistant http = POST /assistants, success 200; input = {clientToken (ClientToken, @length 1..4096, @idempotencyToken), name (Name, required, @length 1..255, @pattern ^[a-zA-Z0-9\s_.,-]+), type (AssistantType, required), description (Description, @length 1..255, @pattern …), tags (Tags), serverSideEncryptionConfiguration}; errors = AccessDeniedException 403, ConflictException 409, ServiceQuotaExceededException 402, UnauthorizedException 401, ValidationException 400. The legacy com.amazonaws.wisdom model declares the identical input constraints. Neither model declares `BadRequestException`, so the recorded code and sentence are taken from the recording, not from the model.

Code grounding: services/service-com-amazonaws-qconnect-wisdomservice/src/service.rs, `override_refusal` (~423-455) sends every framework refusal through `service_common::aws_validation_refusal`, stating explicitly that EVERY modeled input constraint of this model is refused "the one way: 400 with … ValidationException" - which is why a @length violation in the body cannot currently be answered as the recorded body-level refusal.

## Steps to Reproduce
Boot the emulator from this checkout and replay fixture `wisdom-assistant-creation-errors` of trace set simparity-wire-aws-v1, step `task#1`. Minimal reproduction:

1) POST /assistants signed for `wisdom` with body {"name":"<any value matching ^[a-zA-Z0-9\\s_.,-]+ that is longer than 255 characters>","type":"AGENT"}.
2) Observe the emulator's response: HTTP 400, header `x-amzn-errortype: ValidationException`, body message "1 validation error detected: Value '<the name sent>' at 'name' failed to satisfy constraint: Member must have length less than or equal to 255".
3) AWS answers HTTP 400 with header `x-amzn-errortype: BadRequestException` and body {"message":"Invalid request body"}.

Re-replay wisdom-assistant-creation-errors#task#1 to confirm the fix, and check it did not regress the steps of this corpus that already pass - in particular the path-label @pattern, @range and query @length refusals of this service, which must keep answering the shaped 400 ValidationException with AWS's constraint sentence.
