Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: qconnect.get-next-message-token-from-another-session-rejected
Issue-Shape-Id: com.amazonaws.qconnect#WisdomService
Issue-Key: qconnect.get-next-message-token-from-another-session-rejected|run#26|AssertionError|code == "ResourceNotFoundException"
Issue-Commit: 2f6cf32ee316cd0c98a390b7a08a14b1d6610b64

# qconnect GetNextMessage refuses a foreign/unknown nextMessageToken with the wrong ResourceNotFoundException message ("Message does not exist." instead of "Message <id> not found under Session <sessionId>")

> _Note: this issue was identified against the code base at commit `2f6cf32ee316cd0c98a390b7a08a14b1d6610b64`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetNextMessage

## Description
Cause 1 of 1: GetNextMessage's ResourceNotFoundException for a nextMessageToken that names no message of the addressed session carries a fixed, context-free sentence instead of AWS's message-and-session wording.

AWS: Smithy (services/service-com-amazonaws-qconnect-wisdomservice/smithy-model/com-amazonaws-qconnect-wisdomservice.json) models GetNextMessage GET /assistants/{assistantId}/sessions/{sessionId}/messages/next with required httpLabel members assistantId and sessionId (UuidOrArn) and required httpQuery nextMessageToken (NextToken, @length 1..2048), and declares ResourceNotFoundException (httpError 404, documented only as "The specified resource does not exist."). The model does not state the message text, so for the wording this is recorded behavior only: when a token issued by one session of an assistant is replayed against a SIBLING session of the same assistant, AWS refuses it with HTTP 404, code ResourceNotFoundException, and a message whose FIXED text is "Message " + " not found under Session " and whose VARIABLE parts are (a) the identifier of the message the token addresses and (b) the sessionId taken verbatim from the request path — i.e. `Message <messageId> not found under Session <sessionId>`. The refusal is per-session: the same token still resolves, repeatedly and identically, in the session that issued it, and the refused read must not graft the request or reply message into the sibling session's transcript.

Emulator: the HTTP status (404) and the error code (ResourceNotFoundException) are right, but the message is the service-wide fixed string "Message does not exist." — no message identifier and no session identifier at all. The replay reports the sibling-session read answered with ('ResourceNotFoundException', 'Message does not exist.'). The handler builds this refusal as `message_not_found(&input.next_message_token)`, which passes the single constant `crate::state::MESSAGE_MESSAGE_NOT_FOUND` as the message and puts the token in `resourceName`; the message is never composed from the request's token/message id and sessionId.

Why: a client cannot tell WHICH message and WHICH session a 404 is about. Agent-desktop and conversation-routing clients that fan a single assistant out over many concurrent sessions parse or log this message to attribute a cross-session token replay to the offending session; with one undifferentiated sentence for every missing message, the session-isolation boundary is invisible in the error, mis-attributed in logs, and any client that matches on AWS's wording (prefix "Message ", suffix " not found under Session <id>") fails to recognise the condition.

Fix: the GetNextMessage handler's not-found construction — services/service-com-amazonaws-qconnect-wisdomservice/src/ops/get_next_message.rs — must compose the ResourceNotFoundException message from the request rather than emit a constant: fixed text "Message " ... " not found under Session ", with the message identifier the token addresses and the request's sessionId interpolated. The shared `crate::state::MESSAGE_MESSAGE_NOT_FOUND` constant is the wrong granularity for this error class; keep resourceName as-is. Status and code already match and must not change.

Traces: qconnect.get-next-message-token-from-another-session-rejected (the session-isolation check: a nextMessageToken from session A replayed on sibling session B of the same assistant).

## Evidence
Check: qconnect.get-next-message-token-from-another-session-rejected

Expected (AWS): HTTP 404, Error.Code = "ResourceNotFoundException", Error.Message matching the template `Message <messageId> not found under Session <sessionId>` — fixed text "Message " and " not found under Session "; variable parts = the message identifier the nextMessageToken addresses and the sessionId from the request URI.

Actual (emulator): HTTP 404, Error.Code = "ResourceNotFoundException", Error.Message = "Message does not exist."

Assertion from the replay:
  AssertionError: the other session's token was answered with ('ResourceNotFoundException', 'Message does not exist.'), expected ResourceNotFoundException naming the token as a message not found under the session it was replayed against

Source of the constant message: services/service-com-amazonaws-qconnect-wisdomservice/src/ops/get_next_message.rs lines 248-255 (`fn message_not_found` -> `not_found(crate::state::MESSAGE_MESSAGE_NOT_FOUND, next_message_token)`), reached from line 213 (`.ok_or_else(|| message_not_found(&input.next_message_token))?`).

Note: everything else in the check held — the code and status are correct, the token still returned the same reply in its own session, and the reply was not listed in the sibling session. Only the message wording diverges.

## Steps to Reproduce
1. CreateAssistant(type=AGENT); wait for assistant status ACTIVE.
2. CreateKnowledgeBase(knowledgeBaseType=CUSTOM); wait for status ACTIVE; CreateAssistantAssociation(associationType=KNOWLEDGE_BASE) binding it to the assistant.
3. CreateSession twice on that assistant -> two distinct sessionIds, A ("talking") and B ("sibling").
4. SendMessage(assistantId, sessionId=A, type=TEXT, message={value:{text:{value:"Is gift wrapping available?"}}}) -> capture nextMessageToken T.
5. GetNextMessage(assistantId, sessionId=A, nextMessageToken=T) -> 200, the reply for that request.
6. GetNextMessage(assistantId, sessionId=B, nextMessageToken=T) -> refused.
   Observed: 404 ResourceNotFoundException with Message "Message does not exist."
   Expected: 404 ResourceNotFoundException with Message "Message <messageId> not found under Session <B's sessionId>".
