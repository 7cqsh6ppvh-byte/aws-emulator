Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent
Issue-Shape-Id: com.amazonaws.lexruntimev2#AWSDeepSenseRunTimeServiceApi2_0
Issue-Key: lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent|run#5|AssertionError|assert _says(first) == ["Shall I book a suite room?"], (
Issue-Commit: 5fa7f818df4c0d6afc8a416fdc3304e10db0393a

# lexv2-runtime: prompt messages are served with their {SlotName} placeholders unresolved — the intent confirmation prompt reads "Shall I book a {RoomKind} room?" instead of the rendered "Shall I book a suite room?"

> _Note: this issue was identified against the code base at commit `5fa7f818df4c0d6afc8a416fdc3304e10db0393a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
One net-new root cause on the pure lexv2-runtime dialog engine (no Lambda code hook anywhere in this flow).

Cause 1 of 1: the dialog engine returns an authored prompt message verbatim, without substituting the session's slot values for the {SlotName} placeholders the message template contains. Failing check id: lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent.

AWS: recorded behavior only for the rendering rule — the Smithy model (com.amazonaws.lexruntimev2) only types the carrier: Message.content targets Text (@length 1..1024, @sensitive) and is documented as "The text of the message", and DialogAction.type's ConfirmIntent value is "The next action is asking the user if the intent is complete and ready to be fulfilled. This is a yes/no question such as 'Place the order?'". The rule is Lex V2 message-template behavior: a message authored in lexv2-models (here intentConfirmationSetting.promptSpecification.messageGroups[].message.plainTextMessage.value) may reference slots of the intent as {SlotName}, and when Lex plays that message it renders it with the session's current slot values before putting it in RecognizeText/RecognizeUtterance/GetSession's messages[]. The fixed text of the served message is exactly what the author stored; the variable parts are the {SlotName} references, each replaced by that slot's value from the session state (the resolved/interpreted value). A slot reference that is unfilled renders empty. Concretely, for an authored prompt "Shall I book a {RoomKind} room?" in a session whose RoomKind slot holds interpretedValue "suite", AWS serves content "Shall I book a suite room?" — "suite" is the state-supplied value, not part of the template. The same rendering applies to every authored message the engine plays: slot elicitation prompts, the confirmation prompt, declinationResponse and intentClosingSetting.closingResponse.

Emulator: the confirmation turn comes back 200 with the correct next step (sessionState.dialogAction.type == "ConfirmIntent") but with messages == [{content: "Shall I book a {RoomKind} room?", contentType: "PlainText"}] — the stored template is echoed with the literal brace placeholder intact, so no slot value is interpolated.

Why: the message text is the only thing an end user ever sees. A client built on AWS reads messages[].content and speaks or prints it; against the emulator the user is asked to confirm a booking of a "{RoomKind} room", so the confirmation gate is unintelligible, any client-side assertion or snapshot on the rendered prompt fails, and a client that parses the played-back prompt to echo the chosen value gets a brace-literal instead of the value it sent. Because the brace text is valid content, nothing errors: the defect is silent and reaches production transcripts.

Fix: the message-rendering step of the lexv2-runtime dialog engine — wherever an authored messageGroup from the built locale is turned into a runtime Message (shared by slot prompts, the confirmation prompt, declination and closing responses), expand {SlotName} references against the session's slot values before serializing, instead of copying the template string through.

Relation to open issues: 20261202T222106Z-lexv2-runtime-a-lambda-free-bot-skips-the.md (open) is grounded in the SAME check but its recorded key is the earlier assertion `assert step == "ConfirmIntent"` — the ConfirmIntent step now runs, and the check stops one assertion later on the unrendered prompt text. That issue does not carry this check's current replay key and names the rendering only in passing while describing the step ordering, so it does not cover this cause; this one must be fixed independently of it.

Traces: check id lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent (the rest of that check — the "no" branch Failed/Denied, the declinationResponse, slot retention and the GetSession read-back of both the declined and confirmed sessions — is blocked behind this assertion and unobserved).

## Evidence
Check lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent, [mismatch]:

  File "check_lexv2_runtime_get_session_reports_a_declined_confirmation_as_a_failed_intent.py", line 197, in run
    assert _says(first) == ["Shall I book a suite room?"]
  AssertionError: confirmation prompt read ['Shall I book a {RoomKind} room?']

Setup: intent BookRoom with a Required slot RoomKind (custom slot type, TopResolution, values single/double/suite) and intentConfirmationSetting.promptSpecification message "Shall I book a {RoomKind} room?".

Request: RecognizeText(botId, botAliasId=<DRAFT test alias>, localeId="en_US", sessionId=<fresh>, text="book a suite room").

Expected (AWS), HTTP 200:
  sessionState.dialogAction.type == "ConfirmIntent"
  messages == [{"content": "Shall I book a suite room?", "contentType": "PlainText"}]
Fixed text: "Shall I book a " + " room?" — exactly as authored. Variable part: the {RoomKind} reference, replaced by the slot value held in the session ("suite" here, coming from the request's utterance); the value is not part of the requirement, the substitution is.

Actual (emulator), HTTP 200:
  sessionState.dialogAction.type == "ConfirmIntent"   (correct)
  messages == [{"content": "Shall I book a {RoomKind} room?", "contentType": "PlainText"}]

No HTTP status, error code or error message diverges — every call returns 200. The divergence is the served message text.

## Steps to Reproduce
1. Create an IAM role assumable by lexv2.amazonaws.com. No Lambda function and no alias code hook are involved.
2. CreateBot (dataPrivacy.childDirected=false, idleSessionTTLInSeconds=300) and CreateBotLocale for en_US with nluIntentConfidenceThreshold 0.40; wait for NotBuilt.
3. CreateSlotType "RoomKindType" with sampleValues single/double/suite and valueSelectionSetting.resolutionStrategy=TopResolution.
4. CreateIntent "BookRoom" with sample utterances including "book a {RoomKind} room"; CreateSlot "RoomKind" of that slot type, slotConstraint Required, with a prompt specification.
5. UpdateIntent on BookRoom with slotPriorities naming the slot, intentConfirmationSetting.promptSpecification message "Shall I book a {RoomKind} room?" (maxRetries 1), declinationResponse "Fine, nothing was booked.", and intentClosingSetting.closingResponse "Your room is booked.".
6. BuildBotLocale, wait for Built, and resolve the bot's own DRAFT test alias via ListBotAliases.
7. RecognizeText(sessionId=<fresh>, text="book a suite room") against that alias and read messages[0].content: observe the literal "Shall I book a {RoomKind} room?" where AWS serves "Shall I book a suite room?".
