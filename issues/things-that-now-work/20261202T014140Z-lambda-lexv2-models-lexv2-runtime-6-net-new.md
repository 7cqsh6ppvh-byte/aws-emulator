Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.code-hook-elicit-slot-reply-without-slot-to-elicit-rejected lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected lambda__lexv2-models__lexv2-runtime.dialog-hook-elicit-slot-without-intent-name-rejected lambda__lexv2-models__lexv2-runtime.code-hook-message-with-an-undefined-content-type-is-rejected lambda__lexv2-models__lexv2-runtime.dialog-hook-reply-eliciting-an-undefined-slot-is-rejected lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected lambda__lexv2-models__lexv2-runtime.fulfillment-hook-without-lex-invoke-grant-rejected-until-granted
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-elicit-slot-reply-without-slot-to-elicit-rejected|_refusal#31|AssertionError|raise AssertionError(f"expected the call to be refused, but it returned {result!r}")
Issue-Key: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected|_refused#32|AssertionError|raise AssertionError(f"the turn was expected to be refused but succeeded: {answer!r}")
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-elicit-slot-without-intent-name-rejected|_refusal#8|AssertionError|raise AssertionError("RecognizeText succeeded on a hook reply that names no intent")
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-message-with-an-undefined-content-type-is-rejected|_refusal#11|AssertionError|raise AssertionError(f"expected the turn to be refused, but it returned {result!r}")
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-reply-eliciting-an-undefined-slot-is-rejected|_refused#6|AssertionError|raise AssertionError(f"the turn was expected to be refused but returned {got!r}")
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected|run#8|AssertionError|assert got == ("DependencyFailedException", "Invalid Lambda Response: Lambda response "
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfillment-hook-without-lex-invoke-grant-rejected-until-granted|_refusal#11|AssertionError|raise AssertionError(f"the turn was expected to be refused but answered {answer!r}")
Issue-Commit: 9e23bd1fdfe3ee2cd80684a875e1a5664ccce873

# lambda__lexv2-models__lexv2-runtime: 6 net-new causes — a malformed Lambda code-hook reply is served as a 200 turn (ElicitSlot without slotToElicit/intent, undefined slot, unlisted message contentType), the >50 KiB refusal is emulator-worded, and Lex's lambda invoke grant is never enforced

> _Note: this issue was identified against the code base at commit `9e23bd1fdfe3ee2cd80684a875e1a5664ccce873`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
The code hook is now invoked on a turn, but nothing it returns is validated and nothing about invoking it is authorized: four distinct malformed replies that AWS refuses are applied and answered 200, the one oversize refusal the emulator does produce is worded by the emulator, and a function whose resource policy does not let the bot alias invoke it is invoked anyway. Six independent causes; all six must be closed before this issue is submitted. Neighbouring issue: the open 20261127T103301Z-lambda-lexv2-models-lexv2-runtime-4-net-new.md Cause 2 covers two OTHER malformed replies (a non-object reply and a dialogAction with no type); none of the six causes below is one of those, and each check below carries its own replay key.

Cause 1 of 6: an ElicitSlot code-hook reply that omits slotToElicit is applied instead of failing the turn.
AWS: Smithy lexv2-runtime RecognizeText models DependencyFailedException with httpError 424, and DialogAction.type is required with slotToElicit naming the slot to elicit. A reply whose dialogAction.type is ElicitSlot but which carries no slotToElicit cannot be deserialized into Lex's IntentResponse, so the turn is refused with code DependencyFailedException and the message 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SlotToElicit must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]' — that whole sentence is fixed text for this error class, it carries no request-derived value. The refused turn stores no session state; the same reply naming the slot is followed and elicits it with the hook's own prompt.
Emulator: HTTP 200 with the hook's message and sessionState.dialogAction {'type': 'ElicitSlot'} (no slotToElicit member at all), intent state InProgress — the reply is stored as a legal dialog action.
Why: a client with a buggy hook is told the turn succeeded and commits a dialog state Lex would never have accepted; the next turn has an ElicitSlot action naming no slot, so the conversation cannot be driven from the response, and the client loses the parser detail that names the omitted member.
Fix: the code-hook reply deserializer/validator shared by the lexv2-runtime dialog engine behind RecognizeText and RecognizeUtterance — reject an ElicitSlot action with no slotToElicit as DependencyFailedException (424) with the message above, leaving the session untouched.
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-elicit-slot-reply-without-slot-to-elicit-rejected, lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected.

Cause 2 of 6: an ElicitSlot code-hook reply that carries no intent is applied instead of failing the turn.
AWS: same operation and error as Cause 1. A reply of type ElicitSlot whose sessionState has no intent is refused DependencyFailedException (424) with 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: Intent must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]' — all fixed text; the session keeps no intent.
Emulator: the turn succeeds (HTTP 200) and the intent-less ElicitSlot reply is applied.
Why: same as Cause 1 — the client is handed an accepted turn whose session state AWS would have rejected, and the member-naming diagnostic is lost.
Fix: the same code-hook reply validator: an ElicitSlot reply must carry sessionState.intent; otherwise refuse with the message above.
Traces: check id lambda__lexv2-models__lexv2-runtime.dialog-hook-elicit-slot-without-intent-name-rejected.

Cause 3 of 6: a hook message whose contentType is outside the modelled enum is served to the client.
AWS: Smithy lexv2-runtime Message.contentType is required and targets MessageContentType, an enum whose only values are CustomPayload, ImageResponseCard, PlainText, SSML. A hook reply carrying any other string is refused DependencyFailedException (424) with 'Invalid Lambda Response: Received invalid response from Lambda: Cannot deserialize value of type `MessageContentType` from String "<value>": not one of the values accepted for Enum class: [ImageResponseCard, CustomPayload, PlainText, SSML] at [Source: UNKNOWN; byte offset: #UNKNOWN]' — the fixed text is everything but <value>, which is the unaccepted string copied from the hook's reply; the bracketed list is AWS's own fixed ordering.
Emulator: HTTP 200, and the message is echoed verbatim with contentType 'Markdown', an enum value no Lex client can switch on.
Why: a client's renderer switches on contentType; it now receives a value outside the enum its SDK models, and a hook typo is never surfaced as the 424 AWS answers.
Fix: the code-hook reply validator must validate each reply message's contentType against MessageContentType before the reply is applied, and refuse with the message above.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-message-with-an-undefined-content-type-is-rejected.

Cause 4 of 6: an ElicitSlot reply naming a slot the intent does not define is applied instead of refused ValidationException.
AWS: RecognizeText models ValidationException with httpError 400. When a dialog hook's reply elicits a slot name that the matched intent does not declare, the turn is refused with code ValidationException and the message 'The slot to elicit is invalid.' — the whole sentence is fixed text — and the session records no intent. The same reply naming a declared slot is followed.
Emulator: HTTP 200 with sessionState.dialogAction {'type': 'ElicitSlot', 'slotToElicit': 'lockerColour'} for an intent that declares only 'size', and the undefined slot name is stored in the session.
Why: the bot now elicits a slot that does not exist; nothing will ever fill it, so the dialog deadlocks, and the authoring mistake is never reported.
Fix: after the hook reply is deserialized, resolve dialogAction.slotToElicit against the matched intent's declared slots in the built locale and refuse with the ValidationException above when it is unknown.
Traces: check id lambda__lexv2-models__lexv2-runtime.dialog-hook-reply-eliciting-an-undefined-slot-is-rejected.

Cause 5 of 6: the over-size hook-response refusal carries an emulator-authored message.
AWS: a Lambda reply larger than the 50 KiB Lex accepts is refused DependencyFailedException (424) with the message 'Invalid Lambda Response: Lambda response exceeds maximum size (<bytes> vs. 50K)' — the fixed text is 'Invalid Lambda Response: Lambda response exceeds maximum size (' , ' vs. 50K)', and <bytes> is the actual byte length of the reply the function returned.
Emulator: the code is right but the message is its own: 'Invalid Lambda Response: Received invalid response from Lambda: the response is longer than the 51200 bytes Amazon Lex V2 accepts from a Lambda function'.
Why: a client that classifies hook failures on the message text (over-size vs. unreadable reply) mis-classifies this one, and loses the actual size AWS reports.
Fix: the size guard in the code-hook invocation path of the lexv2-runtime dialog engine — emit AWS's sentence with the measured byte count.
Traces: check id lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected.

Cause 6 of 6: the function's resource policy is never consulted, so a hook the bot alias may not invoke is invoked anyway.
AWS: Lex invokes the code hook as the bot alias; it only succeeds when the function's resource policy grants lambda:InvokeFunction to lexv2.amazonaws.com for that alias ARN. Without the grant the turn is refused DependencyFailedException (424) with 'Invalid Bot Configuration: Access denied while invoking lambda function <functionArn> from <botAliasArn>. Please check the policy on this function.' — the fixed text is 'Invalid Bot Configuration: Access denied while invoking lambda function ', ' from ', and '. Please check the policy on this function.'; the two ARNs come from the alias being addressed and the attached function. The refused turn writes nothing: the session holds only the attributes the caller sent and no intent. Once the grant is added the same turn is fulfilled.
Emulator: the turn is answered HTTP 200, the function ran (its reply 'brewed <ticket>' and its sessionAttributes {'ticket': ..., 'fulfilled': 'yes'} are in the response) and the intent is Fulfilled — the policy is never evaluated.
Why: a misconfigured bot looks healthy in the emulator and then fails in AWS with a 424 the client never exercised; worse, an authorization boundary (who may invoke a function) is simply not enforced.
Fix: the code-hook invocation step must evaluate the target function's resource policy for the invoking bot-alias principal before invoking, and refuse with the DependencyFailedException above (writing no session) when invocation is not granted.
Traces: check id lambda__lexv2-models__lexv2-runtime.fulfillment-hook-without-lex-invoke-grant-rejected-until-granted.

## Evidence
Cause 1 — expected ('DependencyFailedException', 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SlotToElicit must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]'). Actual: "AssertionError: expected the call to be refused, but it returned {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'messages': [{'content': 'Which time again?', 'contentType': 'PlainText'}], 'sessionState': {'dialogAction': {'type': 'ElicitSlot'}, 'intent': {..., 'state': 'InProgress'}}}" and, for the second check, "the turn was expected to be refused but succeeded: {... 'dialogAction': {'type': 'ElicitSlot'} ...}".

Cause 2 — expected the same code with '... Intent must not be null when DialogActionType is ElicitSlot ...'. Actual: "AssertionError: RecognizeText succeeded on a hook reply that names no intent".

Cause 3 — expected ('DependencyFailedException', 'Invalid Lambda Response: Received invalid response from Lambda: Cannot deserialize value of type `MessageContentType` from String "Markdown": not one of the values accepted for Enum class: [ImageResponseCard, CustomPayload, PlainText, SSML] at [Source: UNKNOWN; byte offset: #UNKNOWN]'). Actual: "AssertionError: expected the turn to be refused, but it returned {... 'messages': [{'content': '**in transit**', 'contentType': 'Markdown'}], 'sessionState': {'dialogAction': {'type': 'Close'}, 'intent': {'name': 'TrackParcel', 'state': 'Fulfilled'}} ...}".

Cause 4 — expected ('ValidationException', 'The slot to elicit is invalid.'). Actual: "AssertionError: the turn was expected to be refused but returned {... 'dialogAction': {'type': 'ElicitSlot', 'slotToElicit': 'lockerColour'}, 'intent': {'name': 'BookLocker', 'slots': {'size': None}, 'state': 'InProgress'} ...}".

Cause 5 — expected ('DependencyFailedException', 'Invalid Lambda Response: Lambda response exceeds maximum size (51201 vs. 50K)'). Actual: ('DependencyFailedException', 'Invalid Lambda Response: Received invalid response from Lambda: the response is longer than the 51200 bytes Amazon Lex V2 accepts from a Lambda function').

Cause 6 — expected ('DependencyFailedException', 'Invalid Bot Configuration: Access denied while invoking lambda function <functionArn> from <botAliasArn>. Please check the policy on this function.'). Actual: "AssertionError: the turn was expected to be refused but answered {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'messages': [{'content': 'brewed t75911dc79238', 'contentType': 'PlainText'}], 'sessionState': {'dialogAction': {'type': 'Close'}, 'intent': {'name': 'OrderCoffee', 'state': 'Fulfilled'}, 'sessionAttributes': {'ticket': 't75911dc79238', 'fulfilled': 'yes'}}}".

## Steps to Reproduce
Common setup: create a Lambda function plus its execution role; create a Lex V2 bot with an en_US locale, an intent with sample utterances and a slot, build the locale, create a version and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function; enable the intent's dialogCodeHook and fulfillmentCodeHook.

Cause 1: have the handler return {'sessionState': {'dialogAction': {'type': 'ElicitSlot'}, 'intent': {...}}, 'messages': [...]} with no slotToElicit, then call RecognizeText with a matching utterance — observe 200 instead of 424 DependencyFailedException with the SlotToElicit sentence, and GetSession showing the stored ElicitSlot action.

Cause 2: have the handler return an ElicitSlot dialogAction with sessionState carrying only sessionAttributes (no intent) and call RecognizeText — observe 200 instead of the 'Intent must not be null' refusal.

Cause 3: have the handler return a message {'contentType': 'Markdown', 'content': '**in transit**'} and call RecognizeText — observe 200 and the Markdown message echoed, instead of the MessageContentType enum refusal.

Cause 4: have the handler return ElicitSlot naming a slot the intent does not declare ('lockerColour' on an intent declaring only 'size') and call RecognizeText — observe 200 instead of 400 ValidationException 'The slot to elicit is invalid.', then GetSession and observe the undefined slot stored.

Cause 5: have the fulfillment handler return a reply of 51201 bytes and call RecognizeText — compare the message against 'Invalid Lambda Response: Lambda response exceeds maximum size (51201 vs. 50K)'.

Cause 6: attach the function to the alias but add NO lambda:InvokeFunction resource-policy statement for lexv2.amazonaws.com / the alias ARN; call RecognizeText with a matching utterance — observe the function running and a 200 Fulfilled turn instead of 424 DependencyFailedException 'Invalid Bot Configuration: Access denied while invoking lambda function ... Please check the policy on this function.'; then add the grant with AddPermission and observe the turn fulfilled.
