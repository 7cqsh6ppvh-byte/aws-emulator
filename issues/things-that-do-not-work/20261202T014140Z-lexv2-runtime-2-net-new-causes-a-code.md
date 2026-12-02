Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-runtime.recognize-text-reports-a-code-hook-reply-without-session-state lexv2-runtime.recognize-utterance-reports-a-code-hook-reply-without-session-state lexv2-runtime.put-session-delegated-fulfillment-reports-a-code-hook-reply-without-session-state lexv2-runtime.fulfillment-hook-session-attributes-carry-into-the-next-turn
Issue-Shape-Id: com.amazonaws.lexruntimev2#AWSDeepSenseRunTimeServiceApi2_0
Issue-Key: lexv2-runtime.recognize-text-reports-a-code-hook-reply-without-session-state|_refusal#7|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {result!r}")
Issue-Key: lexv2-runtime.recognize-utterance-reports-a-code-hook-reply-without-session-state|_refusal#8|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {result!r}")
Issue-Key: lexv2-runtime.put-session-delegated-fulfillment-reports-a-code-hook-reply-without-session-state|_refusal#7|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {result!r}")
Issue-Key: lexv2-runtime.fulfillment-hook-session-attributes-carry-into-the-next-turn|run#8|AssertionError|assert first["requestAttributes"] == {"answered": seed[::-1]}, (
Issue-Commit: 9e23bd1fdfe3ee2cd80684a875e1a5664ccce873

# lexv2-runtime: 2 net-new causes — a code-hook reply with no sessionState is served as a successful turn on RecognizeText/RecognizeUtterance/PutSession instead of refused DependencyFailedException, and a turn reports the caller's requestAttributes instead of the ones the hook returned

> _Note: this issue was identified against the code base at commit `9e23bd1fdfe3ee2cd80684a875e1a5664ccce873`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
Two independent causes on the runtime's code-hook reply handling; both must be closed before this issue is submitted.

Cause 1 of 2: a Lambda code-hook reply that carries no sessionState is applied and the turn answered 200.
AWS: Smithy lexv2-runtime RecognizeText, RecognizeUtterance and PutSession all model DependencyFailedException with httpError 424, and SessionState is the shape a code-hook reply must return. A reply with no sessionState cannot be deserialized into Lex's IntentResponse, so the call is refused with code DependencyFailedException and the message 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SessionState must not be null at [Source: UNKNOWN; byte offset: #UNKNOWN]' — the whole sentence is fixed text for this error class, with no request-derived part. Because the turn is refused, the session is not created: a following GetSession for that sessionId is itself refused. The identical flow with a well-formed reply is fulfilled with the hook's own message.
Emulator: all three doors answer 200 and apply the stateless reply — RecognizeText returns messages [{'content': 'stateless reply', 'contentType': 'PlainText'}] with sessionState.intent.state 'ReadyForFulfillment'; RecognizeUtterance returns the encoded x-amz-lex-* headers for the same turn; PutSession returns the encoded x-amz-lex-session-state header and a session id. The reply is never validated.
Why: a client with a buggy hook is told its turn succeeded and commits a conversation state AWS would have rejected, and it loses the one diagnostic AWS gives — the parser sentence naming the missing member. It also keeps a phantom session the refusal should never have created.
Fix: the code-hook reply deserializer/validator shared by the lexv2-runtime dialog engine behind RecognizeText, RecognizeUtterance and PutSession — require sessionState on a hook reply and map its absence to DependencyFailedException (424) with the message above, writing no session.
Traces: check ids lexv2-runtime.recognize-text-reports-a-code-hook-reply-without-session-state, lexv2-runtime.recognize-utterance-reports-a-code-hook-reply-without-session-state, lexv2-runtime.put-session-delegated-fulfillment-reports-a-code-hook-reply-without-session-state.

Cause 2 of 2: the turn's requestAttributes echo what the caller sent instead of what the code hook returned.
AWS: Smithy RecognizeTextResponse.requestAttributes is a StringMap. Recorded behavior: when the invoked code hook returns requestAttributes in its reply, those are the attributes the turn reports back (the hook's set, not the caller's), and the hook's sessionAttributes carry into the next turn of the session.
Emulator: the response carries the caller's own request attributes verbatim ({'marker': <sent value>}) and the hook's returned map ({'answered': <value the hook computed>}) is dropped.
Why: a client reading requestAttributes off the turn to pick up what the hook decided (a correlation marker it rewrote, a routing tag) reads back its own input, so the hook's answer is silently lost and the client cannot tell the hook ran.
Fix: the code-hook reply application in the lexv2-runtime turn path — apply the reply's requestAttributes to the response instead of echoing the request's.
Traces: check id lexv2-runtime.fulfillment-hook-session-attributes-carry-into-the-next-turn.

## Evidence
Cause 1 — expected ('DependencyFailedException', 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SessionState must not be null at [Source: UNKNOWN; byte offset: #UNKNOWN]'). Actual, RecognizeText: "AssertionError: expected a refusal, the call succeeded: {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'messages': [{'content': 'stateless reply', 'contentType': 'PlainText'}], 'sessionState': {'dialogAction': {'type': 'Close'}, 'intent': {'name': 'TrackParcel', 'state': 'ReadyForFulfillment'}, 'sessionAttributes': {'hookReply': 'stateless', ...}}}". Actual, RecognizeUtterance: HTTP 200 with x-amz-lex-input-mode 'Text' and the encoded x-amz-lex-messages/-interpretations/-session-state headers. Actual, PutSession: HTTP 200 with contentType 'text/plain; charset=utf-8', an encoded x-amz-lex-session-state header and a sessionId.

Cause 2 — assertion `assert first["requestAttributes"] == {"answered": seed[::-1]}` → "AssertionError: the turn returned request attributes {'marker': 'kf1b50f8dd31d'}, expected the hook's answer {'answered': 'd13dd8f05b1fk'}": the response echoes the attribute the caller sent instead of the one the hook returned.

## Steps to Reproduce
Setup: a Lambda function and role; a Lex V2 bot with a built en_US locale, a version and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function; the intent's fulfillment code hook enabled.

Cause 1: have the handler return a reply with messages but NO 'sessionState' key. Then (a) call RecognizeText with a matching utterance, (b) call RecognizeUtterance with the same utterance as a text/plain body, (c) call PutSession with a delegated dialogAction that reaches fulfillment. Each should be refused 424 DependencyFailedException with the 'SessionState must not be null' sentence and leave no session (GetSession refused); observe HTTP 200 and an applied turn in all three.

Cause 2: call RecognizeText with requestAttributes {'marker': M} and have the hook return requestAttributes {'answered': reversed(M)} in its reply — observe the response's requestAttributes equal to {'marker': M}.
