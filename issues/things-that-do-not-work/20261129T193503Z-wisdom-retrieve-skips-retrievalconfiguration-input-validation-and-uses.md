Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-retrieve-validation
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-retrieve-validation
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|Retrieve|4xx->4xx|status
Issue-Key: wisdom|Retrieve|4xx->2xx|$.message
Issue-Key: wisdom|Retrieve|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: wisdom|Retrieve|4xx->2xx|status
Issue-Key: wisdom|Retrieve|2xx->2xx|$.errors[*]
Issue-Related: 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md
Issue-Commit: 3ed6e73ad0f66bad827d2809553532a68891edfa

# wisdom Retrieve skips retrievalConfiguration input validation and uses non-AWS association-not-found messages

> _Note: this issue was identified against the code base at commit `3ed6e73ad0f66bad827d2809553532a68891edfa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Retrieve

## Description
The Q in Connect / Wisdom emulator's Retrieve handler never validates the members of the required retrievalConfiguration structure, so requests AWS refuses with a 400 ValidationException instead fall through into association resolution (producing a 404) or succeed outright (producing a 200). Where that resolution does report per-association failures in the response's errors list, it emits its own internal wording rather than AWS's sentence. Three causes, all on Retrieve, all rooted in the same place: the operation's input-validation step runs no checks on retrievalConfiguration, and the association-lookup error text is not AWS's.

These three causes are net-new; none is carried by an open issue. The related open issue 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md covers input-constraint rejections that DO reach a refusal but carry the wrong error shape and message (BadRequestException / 'Invalid request body'); the causes below are rejections that never happen at all (the request is answered 404 or 200), plus a successful response whose per-item error messages are wrong. A fix for that issue alone does not close these, and a fix for these must keep producing the shaped ValidationException sentence that issue requires.

Cause 1 of 3 - Retrieve accepts retrievalConfiguration.numberOfResults = 0 and answers 404 instead of refusing it.
AWS: Smithy (com.amazonaws.qconnect) Retrieve.retrievalConfiguration -> RetrievalConfiguration, @required; its numberOfResults member targets Integer and carries documentation 'The number of results to retrieve.' with no @range in the on-disk model, so the lower bound is recorded behavior only: the recording shows AWS refusing numberOfResults = 0 with HTTP 400 and body message "1 validation error detected: Value '0' at 'retrievalConfiguration.numberOfResults' failed to satisfy constraint: Member must have value greater than or equal to 1". Fixed text of that template: "<n> validation error detected: Value '<supplied value>' at '<member path>' failed to satisfy constraint: Member must have value greater than or equal to <min>"; the variable parts are the error count, the supplied value and the member path taken from the request, and the minimum (1). ValidationException is modeled on Retrieve with httpError 400; the validation refusal precedes any resource lookup, so no 404 is reachable for this request.
Emulator: HTTP 404 with x-amzn-errortype: ResourceNotFoundException and message 'Assistant Association does not exist.' - the out-of-range numberOfResults is not inspected at all, so the request proceeds to association resolution and is refused for a different, wrong reason.
Why: a client gets a retryable-looking resource error for what is actually a malformed request. Code that branches on ValidationException to repair the request parameter never runs, and code that branches on ResourceNotFoundException concludes the assistant association was deleted and may re-create or re-associate resources that are in fact present. The status code is wrong too, so HTTP-level 4xx classification (400 client-input vs 404 missing-resource) misroutes.
Fix: Retrieve's input validation - the numberOfResults bound must be checked before any association lookup and must raise the shaped ValidationException with the rendered 'greater than or equal to' sentence.
Traces: qconnect-retrieve-validation#task#2 (expected 400 validation sentence, got 404 ResourceNotFoundException 'Assistant Association does not exist.').

Cause 2 of 3 - Retrieve accepts more than five assistantAssociationIds and answers 200 instead of refusing the request.
AWS: Smithy (com.amazonaws.qconnect) RetrievalConfiguration.knowledgeSource -> KnowledgeSource (union), member assistantAssociationIds -> AssistantAssociationIdList, a list with @length min 1 max 5. The recording shows AWS refusing a six-element list with HTTP 400 and body message "1 validation error detected: Value '[<id>, <id>, ...]' at 'retrievalConfiguration.knowledgeSource.assistantAssociationIds' failed to satisfy constraint: Member must have length less than or equal to 5". Fixed text: "<n> validation error detected: Value '[<supplied list, comma-space separated>]' at '<member path>' failed to satisfy constraint: Member must have length less than or equal to <max>"; the variable parts are the error count, the supplied list rendered from the request, the member path, and the modeled maximum (5). The ids in the recording are per-run values that fill the template, not part of it. ValidationException(400) is modeled on Retrieve.
Emulator: HTTP 200 - no refusal at all, no message and no x-amzn-errortype header. The @length max on the list is not enforced anywhere in the Retrieve path.
Why: the request is silently over-quota. A client that exceeds the documented list bound receives a success it would never receive from AWS, so it cannot discover the five-association limit and will build code that works only against the emulator. Worse, the operation's output errors list is itself modeled @length max 5, so a request with six sources cannot be represented faithfully in the response and results silently differ from AWS.
Fix: Retrieve's input validation - enforce AssistantAssociationIdList's @length {min:1,max:5} on retrievalConfiguration.knowledgeSource.assistantAssociationIds before executing the retrieval, raising ValidationException with the rendered 'length less than or equal to' sentence.
Traces: qconnect-retrieve-validation#task#4 (expected 400 validation sentence, got 200 with no error body).

Cause 3 of 3 - Retrieve's per-association RESOURCE_NOT_FOUND entries in the response errors list carry the emulator's internal message instead of AWS's.
AWS: Smithy (com.amazonaws.qconnect) RetrieveResponse.errors -> RetrieveErrorList (@length max 5) of RetrieveError{associationId @required Uuid, code @required RetrieveErrorCode [ACCESS_DENIED, RESOURCE_NOT_FOUND, VALIDATION_ERROR, THROTTLED, DEPENDENCY_FAILED, INTERNAL_SERVER_ERROR], message @required String @length max 1024}. The model does not fix the message text, so the wording is recorded behavior only: for an association id that does not resolve, AWS returns HTTP 200 and one errors entry per unresolved id with code RESOURCE_NOT_FOUND and message 'Could not find the specified association.' That sentence is entirely fixed text - it interpolates nothing; the per-entry variable part is associationId, echoed from the request.
Emulator: HTTP 200 with the right structure, the right associationId echoes and the right code RESOURCE_NOT_FOUND, but every entry's message is 'Assistant Association does not exist.' - the emulator's internal resource-not-found string, reused inside the partial-failure list.
Why: the errors list is the documented partial-failure channel for Retrieve, and its message is a requirement. A client that surfaces, logs, matches or asserts on the AWS sentence sees different text for the same condition, so message-based handling and user-facing error display diverge from AWS even though the status and code match.
Fix: Retrieve's response serialization / the association-resolution path that populates RetrieveResponse.errors - the RESOURCE_NOT_FOUND entry message must be AWS's fixed sentence for an unresolved association, distinct from the top-level ResourceNotFoundException message used for a 404 refusal.
Traces: qconnect-retrieve-validation#task#5 (five errors entries, each with the wrong message).

## Evidence
Cause 1 - fixture qconnect-retrieve-validation step task#2, operation Retrieve, status expected 400 / actual 404.
  expected $.message: "1 validation error detected: Value '0' at 'retrievalConfiguration.numberOfResults' failed to satisfy constraint: Member must have value greater than or equal to 1"
  actual   $.message: "Assistant Association does not exist." (value_mismatch)
  expected $headers.x-amzn-errortype: a shape compatible with the recorded 400 validation refusal; actual: "ResourceNotFoundException" (shape_mismatch).
  divergence_key: service=wisdom|Retrieve|status=400->404|keys=$.message,$headers.x-amzn-errortype,status

Cause 2 - fixture qconnect-retrieve-validation step task#4, operation Retrieve, status expected 400 / actual 200.
  expected $.message: "1 validation error detected: Value '[<six association ids>]' at 'retrievalConfiguration.knowledgeSource.assistantAssociationIds' failed to satisfy constraint: Member must have length less than or equal to 5"
  actual   $.message: absent (missing) - the emulator returned a 200 success body with no message
  expected $headers.x-amzn-errortype: shaped validation error; actual: absent (missing).
  divergence_key: service=wisdom|Retrieve|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

Cause 3 - fixture qconnect-retrieve-validation step task#5, operation Retrieve, status expected 200 / actual 200 (shape/content mismatch on five entries).
  expected $.errors[0..4]: {associationId: <echoed request id>, code: "RESOURCE_NOT_FOUND", message: "Could not find the specified association."}
  actual   $.errors[0..4]: {associationId: <same echoed id>, code: "RESOURCE_NOT_FOUND", message: "Assistant Association does not exist."}
  Only the message member diverges; associationId and code match on every entry.
  divergence_key: service=wisdom|Retrieve|status=200->200|keys=$.errors[0],$.errors[1],$.errors[2],$.errors[3],$.errors[4]

Model evidence: smithy_query query=closure operation=Retrieve on services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json - RetrievalConfiguration.numberOfResults -> Integer (no @range in model; the >= 1 bound is recorded behavior only); KnowledgeSource.assistantAssociationIds -> AssistantAssociationIdList @length {min:1,max:5}; RetrieveError.message @required @length max 1024 with RetrieveErrorCode including RESOURCE_NOT_FOUND; ValidationException httpError 400 and ResourceNotFoundException httpError 404 both modeled on Retrieve.

## Steps to Reproduce
1. Clone the repo and replay the wire corpus (replay_wire_corpus) against the emulator built from this checkout.
2. Cause 1: fixture qconnect-retrieve-validation, step task#2 - POST /assistants/{assistantId}/retrieve with retrievalConfiguration.numberOfResults = 0. Observe HTTP 404 ResourceNotFoundException 'Assistant Association does not exist.' instead of HTTP 400 with the validation sentence "1 validation error detected: Value '0' at 'retrievalConfiguration.numberOfResults' failed to satisfy constraint: Member must have value greater than or equal to 1".
3. Cause 2: fixture qconnect-retrieve-validation, step task#4 - POST the same URI with retrievalConfiguration.knowledgeSource.assistantAssociationIds carrying six ids. Observe HTTP 200 instead of HTTP 400 with the sentence "1 validation error detected: Value '[...]' at 'retrievalConfiguration.knowledgeSource.assistantAssociationIds' failed to satisfy constraint: Member must have length less than or equal to 5".
4. Cause 3: fixture qconnect-retrieve-validation, step task#5 - POST the same URI with up to five association ids that do not resolve. Observe HTTP 200 whose errors entries each carry message 'Assistant Association does not exist.' instead of 'Could not find the specified association.' (associationId and code RESOURCE_NOT_FOUND are already correct).
5. Re-replay qconnect-retrieve-validation steps task#2, task#4 and task#5 after the fix; all three must match, and the already-passing Retrieve steps plus qconnect-retrieve-validation#task#6 (owned by the BadRequestException issue) must not regress.
