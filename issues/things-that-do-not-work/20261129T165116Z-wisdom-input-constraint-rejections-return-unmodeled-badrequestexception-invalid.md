Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-retrieve-validation
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-retrieve-validation qconnect-send-message-and-retrieve-rejections
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|Retrieve|4xx->4xx|$.message
Issue-Key: wisdom|Retrieve|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: wisdom|SendMessage|4xx->4xx|$.message
Issue-Key: wisdom|SendMessage|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: dc7e8ca26ac19c39914d40aab92c008f76ab1610

# wisdom: input-constraint rejections return unmodeled BadRequestException 'Invalid request body' instead of the ValidationException detail sentence

> _Note: this issue was identified against the code base at commit `dc7e8ca26ac19c39914d40aab92c008f76ab1610`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Retrieve

## Description
The Q in Connect / Wisdom emulator collapses every input-constraint rejection onto one generic refusal: HTTP 400 with x-amzn-errortype: BadRequestException and the body {"message":"Invalid request body"}. AWS refuses these two requests with the shaped ValidationException and its standard "N validation error detected: ..." sentence, which names the offending member and the constraint it failed. Two distinct constraint classes are affected (an @length bound on a string member, and an enum value set on a string member), so the fix is in the shared input-validation layer rather than in one handler. Both causes below are net-new; neither is carried by any open issue. The two existing open issues 20261129T064201Z-wisdom-searchcontent-refuses-an-out-of-set-searchexpression.md and 20261129T104651Z-wisdom-createassistant-refuses-an-over-length-name-with.md describe the OPPOSITE direction (emulator emitting a shaped ValidationException sentence where AWS answers with the plain 400 'Invalid request body'), so whatever fixes this must be per-operation/per-member and must not regress those two.

Cause 1 of 2 - Retrieve rejects an over-length retrievalQuery with the wrong error shape and message.
AWS: Smithy (com.amazonaws.qconnect) Retrieve.retrievalQuery -> NonEmptySensitiveString, @required, @length min 1 max 4096; Retrieve's modeled errors are AccessDeniedException(403), ConflictException(409), DependencyFailedException(424), RequestTimeoutException(408), ResourceNotFoundException(404), ServiceQuotaExceededException(402), ThrottlingException(400), ValidationException(400) - BadRequestException is NOT modeled on this operation. The recorded response is HTTP 400 whose body message is the AWS validation sentence "1 validation error detected: Value at 'retrievalQuery' failed to satisfy constraint: Member must have length less than or equal to 4096". Fixed text of that template: "<n> validation error detected: Value at '<member>' failed to satisfy constraint: Member must have length less than or equal to <max>"; the variable parts are the error count, the member path taken from the request ('retrievalQuery'), and the modeled maximum (4096). The error shape carrying it is ValidationException (httpError 400).
Emulator: HTTP 400 with x-amzn-errortype: BadRequestException and message "Invalid request body" - the member name, the constraint and the limit are all dropped, and the error type is one the operation does not model.
Why: an SDK client catching ValidationException (or branching on x-amzn-errortype) never sees it, so a request that AWS rejects as a typed validation error surfaces as an unmodeled BadRequestException; the message also carries no indication of WHICH field was too long, so client-side field-level error reporting and retry/repair logic built on AWS's sentence cannot work.
Fix: Retrieve's input validation plus the shared error serializer for the qconnect/wisdom service - the @length check must raise ValidationException with the rendered validation sentence, not the catch-all BadRequestException/'Invalid request body' path.
Traces: qconnect-retrieve-validation#task#6 (expected 400 ValidationException sentence, got 400 BadRequestException 'Invalid request body').

Cause 2 of 2 - SendMessage rejects an out-of-set message type with the wrong error shape and message.
AWS: Smithy (com.amazonaws.qconnect) SendMessage.type -> MessageType, @required, enum values [TEXT, TOOL_USE_RESULT, DATA]; SendMessage's modeled errors are the same set as Retrieve's and again do NOT include BadRequestException, while ValidationException(400) is modeled. The recorded response is HTTP 400 with message "1 validation error detected: Value 'VOICE' at 'type' failed to satisfy constraint: Member must satisfy enum value set: [DATA, TEXT, TOOL_USE_RESULT]". Fixed text: "<n> validation error detected: Value '<supplied value>' at '<member>' failed to satisfy constraint: Member must satisfy enum value set: [<sorted enum values>]"; the variable parts are the error count, the rejected value and the member path taken from the request, and the enum's value set taken from the model (rendered sorted, comma-space separated). The error shape is ValidationException.
Emulator: HTTP 400 with x-amzn-errortype: BadRequestException and message "Invalid request body".
Why: same client breakage as Cause 1, and additionally a client cannot discover the accepted enum values from the refusal, which is the entire purpose of AWS's enum validation sentence.
Fix: SendMessage's input validation plus the same shared error serializer - enum violations must produce ValidationException with the rendered enum-value-set sentence.
Traces: qconnect-send-message-and-retrieve-rejections#task#3 (expected 400 ValidationException enum sentence, got 400 BadRequestException 'Invalid request body').

## Evidence
Cause 1 - fixture qconnect-retrieve-validation step task#6, operation Retrieve, status expected 400 / actual 400.
  expected $.message: "1 validation error detected: Value at 'retrievalQuery' failed to satisfy constraint: Member must have length less than or equal to 4096"
  actual   $.message: "Invalid request body"
  expected $headers.x-amzn-errortype: a shape compatible with the recorded ValidationException refusal; actual: "BadRequestException" (reported shape_mismatch).

Cause 2 - fixture qconnect-send-message-and-retrieve-rejections step task#3, operation SendMessage, status expected 400 / actual 400.
  expected $.message: "1 validation error detected: Value 'VOICE' at 'type' failed to satisfy constraint: Member must satisfy enum value set: [DATA, TEXT, TOOL_USE_RESULT]"
  actual   $.message: "Invalid request body"
  expected $headers.x-amzn-errortype: shaped validation error; actual: "BadRequestException" (reported shape_mismatch).

Model evidence: smithy_query operation=Retrieve,SendMessage on services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json - retrievalQuery @length {min:1,max:4096}; MessageType values [TEXT, TOOL_USE_RESULT, DATA]; ValidationException httpError 400 modeled on both operations, BadRequestException modeled on neither.

## Steps to Reproduce
1. Replay the wire corpus (replay_wire_corpus) against the emulator built from this checkout.
2. Cause 1: fixture qconnect-retrieve-validation, step task#6 - POST /assistants/{assistantId}/retrieve with a retrievalQuery longer than 4096 characters. Observe HTTP 400 with x-amzn-errortype: BadRequestException and body {"message":"Invalid request body"} instead of a ValidationException whose message is "1 validation error detected: Value at 'retrievalQuery' failed to satisfy constraint: Member must have length less than or equal to 4096".
3. Cause 2: fixture qconnect-send-message-and-retrieve-rejections, step task#3 - POST /assistants/{assistantId}/sessions/{sessionId}/message with "type":"VOICE". Observe HTTP 400 BadRequestException 'Invalid request body' instead of a ValidationException whose message is "1 validation error detected: Value 'VOICE' at 'type' failed to satisfy constraint: Member must satisfy enum value set: [DATA, TEXT, TOOL_USE_RESULT]".
4. Re-replay both fixture steps after the fix; both must report the shaped validation error and the rendered sentence.
