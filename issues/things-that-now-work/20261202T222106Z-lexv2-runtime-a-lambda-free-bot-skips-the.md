Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent
Issue-Shape-Id: com.amazonaws.lexruntimev2#AWSDeepSenseRunTimeServiceApi2_0
Issue-Key: lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent|run#5|AssertionError|assert step == "ConfirmIntent", (
Issue-Commit: 438ffdaab231d46c23985f6c98275e29abbf0ac4

# lexv2-runtime: a Lambda-free bot skips the intent confirmation step — RecognizeText closes and fulfills instead of asking ConfirmIntent, so the Denied/declination path and GetSession's Failed read-back do not exist

> _Note: this issue was identified against the code base at commit `438ffdaab231d46c23985f6c98275e29abbf0ac4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
One net-new root cause, on the pure lexv2-runtime dialog engine (no Lambda code hook involved anywhere in this flow).

Cause 1 of 1: an intent that declares an intentConfirmationSetting is never confirmed — the turn that fills the last required slot goes straight to Close + fulfillment, so no ConfirmIntent step, no confirmationState transition, no declinationResponse, and nothing for GetSession to read back as Failed/Denied.

AWS: Smithy (lexruntimev2) DialogActionType enum = Close | ConfirmIntent | Delegate | ElicitIntent | ElicitSlot | None, and DialogAction.type documents ConfirmIntent as "The next action is asking the user if the intent is complete and ready to be fulfilled. This is a yes/no question such as 'Place the order?'". Intent.confirmationState targets ConfirmationState = Confirmed | Denied | None, documented as "Indicates whether the intent has been Confirmed, Denied, or None if the confirmation stage has not yet been reached"; Intent.state targets IntentState = Failed | Fulfilled | InProgress | ReadyForFulfillment | Waiting | FulfillmentInProgress, with Failed = "The bot failed to fulfill the intent". Behavior (recorded behavior only for the step ordering, which is not a Smithy shape): when every required slot of the matched intent is filled and the intent carries an intentConfirmationSetting, the turn ends with sessionState.dialogAction.type = "ConfirmIntent" and plays the confirmation prompt, with the prompt's authored message text rendered with the session's slot values substituted for its {SlotName} placeholders (the fixed text is whatever the author put in intentConfirmationSetting.promptSpecification; the variable parts are the slot values from the session). The next turn's answer then decides the branch: an affirmative answer sets intent.confirmationState = "Confirmed" and runs fulfillment (intent.state becomes "Fulfilled", the intentClosingSetting.closingResponse plays, dialogAction.type = "Close"); a negative answer sets intent.confirmationState = "Denied", leaves intent.state = "Failed", plays the intentConfirmationSetting.declinationResponse message and sets dialogAction.type = "Close". The declined intent keeps the slot values it had collected. GetSession on either session reads the same stored sessionState.intent back — name, state ("Failed" for the declined one, "Fulfilled" for the confirmed twin), confirmationState ("Denied"/"Confirmed") and the retained slots with their interpretedValue.

Emulator: the very first turn of a fully-slotted utterance comes back with sessionState.dialogAction.type = "Close" and the closing response already played, i.e. the intent is fulfilled without ever being confirmed. Because the ConfirmIntent step never happens, the whole downstream branch is unreachable: there is no confirmation prompt to answer, the yes/no answer on the following turn is not interpreted as a confirmation, confirmationState is never set to Confirmed or Denied, the declinationResponse never plays, intent.state never reaches "Failed" by declination, and GetSession therefore can never report the declined intent as Failed/Denied with its slots retained.

This is distinct from — and must be fixed independently of — Cause 3 of the open issue 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-10-net-new.md ("the intent confirmation step never runs"): that issue is filed against service lambda__lexv2-models__lexv2-runtime and its checks all drive the step through an alias-attached Lambda code hook, whereas this check uses no Lambda at all and additionally asserts the declination response, the Failed/Denied terminal state, slot retention across the declination, and the GetSession read-back of both the declined and the confirmed session. That issue does not carry this check's replay key, so it does not cover it.

Why: confirmation is the user-facing safety gate in front of every booking, order or payment intent. A client built on AWS sends a fully-slotted utterance and expects to be asked "Shall I book a suite room?" before anything is committed; against the emulator the booking is silently fulfilled on that same turn. Worse, the client's "no" branch is dead code: it can never observe confirmationState "Denied" or intent.state "Failed", so cancel/decline handling and any audit read via GetSession are untestable and, in the emulator's world, an order the user refused is already fulfilled.

Fix: the step ordering in the lexv2-runtime dialog engine. After the required slots are filled and before the fulfillment/closing stage, run the matched intent's intentConfirmationSetting — emit dialogAction.type ConfirmIntent with the rendered prompt, interpret the next turn's answer into Intent.confirmationState, and on Denied take the declination path (play declinationResponse, set intent.state Failed, dialogAction Close) while leaving the collected slots in place. The stored session written by that turn must be what GetSession serializes, so the confirmed and declined terminal states both read back.

Traces: check id lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent.

## Evidence
Check lexv2-runtime.get-session-reports-a-declined-confirmation-as-a-failed-intent, [mismatch]:

  AssertionError: a fully slotted request should be confirmed first, got 'Close' saying ['Your room is booked.']

Expected (AWS): the first RecognizeText of "book a suite room" against an intent whose required slot is filled by the utterance and which declares intentConfirmationSetting returns sessionState.dialogAction.type == "ConfirmIntent" and messages == [the rendered confirmation prompt] — here the authored prompt "Shall I book a {RoomKind} room?" rendered with the session's slot value, i.e. "Shall I book a suite room?" (fixed text from the author's promptSpecification; "suite" is the request/state-supplied slot value filling the {RoomKind} placeholder).

Actual (emulator): sessionState.dialogAction.type == "Close" and messages == ["Your room is booked."] — the intentClosingSetting.closingResponse, played on the first turn. The check stops there, so the rest of the divergence is blocked behind it and unobserved: the subsequent assertions that a "no" answer yields intent (name, state, confirmationState) == ("BookRoom", "Failed", "Denied") with messages == [the declinationResponse] and dialogAction "Close"; that GetSession on that session reads the same ("BookRoom", "Failed", "Denied") with slots["RoomKind"].value.interpretedValue still "suite"; and that the twin session answering "yes" yields ("Fulfilled", "Confirmed") with the closing response and a GetSession state of "Fulfilled".

No HTTP error is involved: every call returns 200: the divergence is the dialog state machine's step ordering, not a status, error code or message.

## Steps to Reproduce
1. Create an IAM role assumable by lexv2.amazonaws.com and a Lex V2 bot with one en_US locale (nluIntentConfidenceThreshold 0.40). No Lambda function and no alias code hook are needed.
2. In the DRAFT locale create a custom slot type (TopResolution) with values single/double/suite, an intent BookRoom with sample utterances including "book a {RoomKind} room", and a Required slot RoomKind of that type with a prompt specification.
3. UpdateIntent on BookRoom with slotPriorities naming the slot, an intentConfirmationSetting whose promptSpecification message is "Shall I book a {RoomKind} room?" (maxRetries 1) and whose declinationResponse is "Fine, nothing was booked.", plus an intentClosingSetting whose closingResponse is "Your room is booked.".
4. BuildBotLocale and wait for Built; use the bot's own DRAFT test alias.
5. RecognizeText(sessionId=<fresh>, text="book a suite room") — observe sessionState.dialogAction.type == "Close" with messages ["Your room is booked."] instead of "ConfirmIntent" with ["Shall I book a suite room?"].
6. In that same session, RecognizeText(text="no") and then GetSession(sessionId=...) — observe that the intent is never ("Failed", "Denied"), the declination response never plays, and GetSession cannot report the declined intent. Repeat with "yes" in a twin session and observe that confirmationState is never "Confirmed" either.
