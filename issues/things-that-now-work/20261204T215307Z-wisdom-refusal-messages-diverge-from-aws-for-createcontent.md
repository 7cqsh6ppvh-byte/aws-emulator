Issue-Source: trace-sweep-divergence
Issue-Trace: qconnect-kb-error-paths
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: qconnect-kb-error-paths qconnect-send-message-and-retrieve-rejections
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: wisdom|CreateContent|4xx->4xx|$.message
Issue-Key: wisdom|SendMessage|4xx->4xx|status
Issue-Related: 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md
Issue-Commit: 4f11b8c8ab83dc02a9217e107fe4795e6015b0af

# wisdom refusal messages diverge from AWS for CreateContent uploadId and SendMessage DATA type

> _Note: this issue was identified against the code base at commit `4f11b8c8ab83dc02a9217e107fe4795e6015b0af`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateContent

## Description
Two net-new causes, both in the Q in Connect / Wisdom (service token `wisdom`) refusal path: the emulator reaches a 4xx for a request AWS also refuses, but the refusal it serves is not AWS's refusal. In one case the message text is re-cased, in the other the whole refusal is the wrong one (wrong status, wrong error shape, wrong message) because the handler never evaluates the precondition AWS evaluates and falls through to a generic association lookup. Both are reported with empty `owned_by` by the replay, so no open issue carries their replay key. Related but DISTINCT open issues that must not be regressed by the fix: 20261129T165116Z-wisdom-input-constraint-rejections-return-unmodeled-badrequestexception-invalid.md (generic 'Invalid request body' replacing ValidationException sentences, covers SendMessage task#3 and Retrieve task#6) and 20261204T020202Z-wisdom-content-plane-answers-from-state-instead-of.md (DeleteContent/SearchContent answering from state instead of pre-resolution 400s). Neither covers the two causes below.

Cause 1 of 2 - CreateContent re-cases the invalid-uploadId refusal message.
AWS: Smithy (com.amazonaws.qconnect) CreateContent POST /knowledgeBases/{knowledgeBaseId}/contents; uploadId -> UploadId, @required, @length {min:1,max:1200}, documented as 'A pointer to the uploaded asset. This value is returned by StartContentUpload'. Modeled errors: AccessDeniedException(403), ConflictException(409), ResourceNotFoundException(404), ServiceQuotaExceededException(402), UnauthorizedException(401), ValidationException(400). The model does not state the refusal text for an uploadId that is not a live upload pointer, so: recorded behavior only - the recording shows AWS refusing with HTTP 400 and body message "Invalid uploadId". That message is entirely FIXED text - there are no variable parts, in particular the supplied uploadId value is NOT interpolated into it - and the member name inside it is spelled exactly as the model spells the member, lowerCamelCase `uploadId`.
Emulator: HTTP 400 (status matches, error shape matches) with body message "Invalid Upload Id" - the same sentence re-cased into title case with the member name split into three words.
Why: the message is part of the contract for this error class. A client that branches on, logs, asserts on, or surfaces the refusal text (test suites and SDK error-mapping helpers routinely match the exact message, since ValidationException carries no distinguishing code for this case) sees a string AWS never emits, so the invalid-upload-pointer condition is not recognised and is reported to the operator as an unknown validation failure.
Fix: CreateContent's uploadId validation in the wisdom/qconnect content handler - the literal it raises must be the AWS text `Invalid uploadId`, not a prettified/title-cased variant. Audit the neighbouring refusal literals for the same re-casing.
Traces: qconnect-kb-error-paths#task#3.

Cause 2 of 2 - SendMessage never applies the DATA-message-type precondition and answers 404 from an unrelated association lookup.
AWS: Smithy (com.amazonaws.qconnect) SendMessage POST /assistants/{assistantId}/sessions/{sessionId}/message; type -> MessageType, @required, enum [TEXT, TOOL_USE_RESULT, DATA]; modeled errors include ValidationException(400) ('The input fails to satisfy the constraints specified by a service') and ResourceNotFoundException(404) ('The specified resource does not exist'). AIAgentType enum includes ORCHESTRATION. The model documents `type` only as 'The message type' and does not state the cross-field rule, so: recorded behavior only - the recording shows that when type is DATA and the session's resolved AI agent is not of type ORCHESTRATION, AWS refuses the request BEFORE any resource lookup, with HTTP 400 and body message "Cannot send DATA message: this message type is only supported for AI Agents with type ORCHESTRATION." The whole sentence is FIXED text; its only variable-looking parts are the message type name (`DATA`, taken from the request's `type`) and the required agent type name (`ORCHESTRATION`, an AIAgentType value from the model). This is a 400 class refusal (a request-level precondition), not a 404.
Emulator: HTTP 404 with x-amzn-errortype: ResourceNotFoundException and body message "Could not find Active Association of type KNOWLEDGE_BASE" - i.e. the DATA/ORCHESTRATION precondition is not evaluated at all, and the request instead falls through into the assistant-association resolution shared with Retrieve, which reports a missing KNOWLEDGE_BASE association. Status, error shape and message are all wrong.
Why: a client gets a retriable-looking 'resource not found' for a request that is permanently invalid for this session's agent configuration. SDK callers that treat ResourceNotFoundException as 'create the missing knowledge-base association and retry' will loop forever, and callers that catch ValidationException to surface a user-fixable configuration error never see it. The message also misdirects the operator to a knowledge base that has nothing to do with the failure.
Fix: SendMessage's handler/validation in the wisdom/qconnect message plane - evaluate the type==DATA vs resolved AI agent type precondition up front and raise ValidationException(400) with the AWS sentence, ahead of (and independently of) the KNOWLEDGE_BASE association resolution that currently swallows this path.
Traces: qconnect-send-message-and-retrieve-rejections#task#4.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up true, bootstrap_signal false, 198 steps, 163 passed, score 82.3%).

Cause 1 - fixture qconnect-kb-error-paths, step task#3, service wisdom, operation CreateContent, verdict mismatch, expected_status 400 / actual_status 400.
  detail: $.message: value_mismatch (expected 'Invalid uploadId', got 'Invalid Upload Id')
  divergence_key: service=wisdom|CreateContent|status=400->400|keys=$.message
  owned_by: [] (not covered by any open issue); stub_path: "" (operation is implemented)

Cause 2 - fixture qconnect-send-message-and-retrieve-rejections, step task#4, service wisdom, operation SendMessage, verdict mismatch, expected_status 400 / actual_status 404.
  detail: status: expected 400, got 404
          $.message: value_mismatch (expected 'Cannot send DATA message: this message type is only supported for AI Agents with type ORCHESTRATION.', got 'Could not find Active Association of type KNOWLEDGE_BASE')
          $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'ResourceNotFoundException')
  divergence_key: service=wisdom|SendMessage|status=400->404|keys=$.message,$headers.x-amzn-errortype,status
  owned_by: [] (not covered by any open issue); stub_path: "" (operation is implemented)

Model evidence (smithy_query on services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json):
  CreateContent.uploadId -> UploadId @required @length{min:1,max:1200}; errors include ValidationException httpError 400.
  SendMessage.type -> MessageType @required, enum values [TEXT, TOOL_USE_RESULT, DATA]; errors include ValidationException httpError 400 and ResourceNotFoundException httpError 404.
  AIAgentType values include ORCHESTRATION.
  Neither the uploadId refusal text nor the DATA/ORCHESTRATION precondition is stated in the model; both are taken from the recorded responses.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus() against the emulator built from this checkout.
2. Cause 1: fixture qconnect-kb-error-paths, step task#3 - POST /knowledgeBases/{knowledgeBaseId}/contents with an uploadId that is not a live StartContentUpload pointer. Observe HTTP 400 whose body message is 'Invalid Upload Id'; AWS answers HTTP 400 with message 'Invalid uploadId'.
3. Cause 2: fixture qconnect-send-message-and-retrieve-rejections, step task#4 - POST /assistants/{assistantId}/sessions/{sessionId}/message with "type":"DATA" against a session whose AI agent is not of type ORCHESTRATION. Observe HTTP 404, x-amzn-errortype: ResourceNotFoundException, message 'Could not find Active Association of type KNOWLEDGE_BASE'; AWS answers HTTP 400 ValidationException with message 'Cannot send DATA message: this message type is only supported for AI Agents with type ORCHESTRATION.'
4. Both causes must be closed before submitting: re-replay qconnect-kb-error-paths#task#3 AND qconnect-send-message-and-retrieve-rejections#task#4 and confirm each reports AWS's status, error shape and message.
