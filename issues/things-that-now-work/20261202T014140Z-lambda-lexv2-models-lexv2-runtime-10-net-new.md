Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.code-hook-event-lists-slot-values-for-a-multi-valued-slot-even-holding-one lambda__lexv2-models__lexv2-runtime.code-hook-event-maps-a-single-valued-slot-as-scalar-and-a-multi-valued-slot-as-list lambda__lexv2-models__lexv2-runtime.fulfillment-hook-sees-list-shape-for-multi-valued-slot-and-scalar-otherwise lambda__lexv2-models__lexv2-runtime.multi-valued-slot-reaches-the-fulfillment-hook-as-a-list-of-scalar-values lambda__lexv2-models__lexv2-runtime.code-hook-list-shaped-reply-for-a-single-valued-slot-is-stored-as-a-scalar-value lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-disabled-confirmed-intent-skips-lambda-negative lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-receives-its-label-and-the-users-answer lambda__lexv2-models__lexv2-runtime.unrecognized-confirmation-answer-retries-through-the-elicitation-code-hook lambda__lexv2-models__lexv2-runtime.disabled-elicitation-code-hook-is-not-invoked-on-slot-retry lambda__lexv2-models__lexv2-runtime.optional-slot-fills-at-intent-elicitation-or-from-the-dialog-hook lambda__lexv2-models__lexv2-runtime.resume-intent-hook-restores-the-paused-intent-from-session-attributes lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function lambda__lexv2-models__lexv2-runtime.delegating-dialog-hook-is-shown-the-proposed-slot-elicitation lambda__lexv2-models__lexv2-runtime.dialog-hook-event-names-dialog-code-hook-as-its-source lambda__lexv2-models__lexv2-runtime.dialog-code-hook-failed-intent-gets-the-failure-response lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-is-skipped-and-its-success-response-still-plays lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-plays-its-success-response-without-calling-the-function lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-sends-success-response-without-invoking-the-function lambda__lexv2-models__lexv2-runtime.fulfillment-code-hook-is-called-only-while-active lambda__lexv2-models__lexv2-runtime.fallback-intent-fulfillment-hook-receives-the-session-attributes
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-lists-slot-values-for-a-multi-valued-slot-even-holding-one|run#5|AssertionError|assert two.get("toppings", {}).get("shape") == "List", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-maps-a-single-valued-slot-as-scalar-and-a-multi-valued-slot-as-list|run#32|JSONDecodeError|seen = json.loads(contents[0])
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfillment-hook-sees-list-shape-for-multi-valued-slot-and-scalar-otherwise|_turn#4|AssertionError|assert (state["intent"]["name"], state["intent"]["state"]) == (_INTENT, "Fulfilled"), (
Issue-Key: lambda__lexv2-models__lexv2-runtime.multi-valued-slot-reaches-the-fulfillment-hook-as-a-list-of-scalar-values|run#11|TypeError|assert toppings["shape"] == "List", f"the multi-valued slot arrived as {toppings!r}"
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-list-shaped-reply-for-a-single-valued-slot-is-stored-as-a-scalar-value|run#31|AssertionError|assert set(craft) == {"value"} and craft["value"]["interpretedValue"] == "rowboat", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-disabled-confirmed-intent-skips-lambda-negative|converse#18|AssertionError|assert action == "ConfirmIntent", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-receives-its-label-and-the-users-answer|run#22|AssertionError|assert opening["dialogAction"]["type"] == "ConfirmIntent", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.unrecognized-confirmation-answer-retries-through-the-elicitation-code-hook|run#15|AssertionError|assert asked == ("ConfirmIntent", None, plain * 2, "None"), (
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-elicitation-code-hook-is-not-invoked-on-slot-retry|run#26|AssertionError|assert on_calls == [want], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.optional-slot-fills-at-intent-elicitation-or-from-the-dialog-hook|run#20|AssertionError|assert finish == ("Close", "ReadyForFulfillment"), (
Issue-Key: lambda__lexv2-models__lexv2-runtime.resume-intent-hook-restores-the-paused-intent-from-session-attributes|run#9|AssertionError|assert (state["intent"]["name"], state["sessionAttributes"].get("pauses")) == (_PAUSE, "1"), (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function|run#8|AssertionError|assert json.loads(second["sessionAttributes"]["log"]) == [
Issue-Key: lambda__lexv2-models__lexv2-runtime.delegating-dialog-hook-is-shown-the-proposed-slot-elicitation|run#19|AssertionError|assert attrs2 == {"calls": "2", "call1": "DialogCodeHook/ElicitSlot:Nights",
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-names-dialog-code-hook-as-its-source|run#12|AssertionError|assert trail == ["DialogCodeHook", "DialogCodeHook", "FulfillmentCodeHook"], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-code-hook-failed-intent-gets-the-failure-response|run#9|AssertionError|assert _ON_SUCCESS in said and _ON_FAILURE not in said, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-is-skipped-and-its-success-response-still-plays|run#14|AssertionError|assert off[3] == [_DONE], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-plays-its-success-response-without-calling-the-function|run#21|AssertionError|assert off_said == ["TellJoke done"], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-sends-success-response-without-invoking-the-function|run#24|AssertionError|assert _PLAIN_DONE in said, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfillment-code-hook-is-called-only-while-active|run#38|AssertionError|assert idle.get("messages") is None, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.fallback-intent-fulfillment-hook-receives-the-session-attributes|run#42|AssertionError|assert l_said == [f"FulfillmentCodeHook|FallbackIntent|{ticket}"], (
Issue-Commit: 9e23bd1fdfe3ee2cd80684a875e1a5664ccce873

# lambda__lexv2-models__lexv2-runtime: 10 net-new dialog-engine causes — multi-valued slots never fill, a List hook reply is not collapsed to a scalar, the confirmation step never runs, slot-retry/elicitation hooks are skipped, an optional slot blocks fulfillment, no intent switching, a wrong proposedNextState with no fulfillment pass, fulfillment success/failure responses never play, messages serialized as [] instead of omitted, and a later turn of a session is not fulfilled

> _Note: this issue was identified against the code base at commit `9e23bd1fdfe3ee2cd80684a875e1a5664ccce873`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
With the code hook now invoked, the dialog engine driving it diverges at ten independent points. All ten must be closed before this issue is submitted. The Lex V2 code-hook event/response is not a Smithy shape (recorded behavior only, AWS reference: the Lex V2 Lambda input/response format and 'fulfillment' documentation); statements about SessionState/Slot/Shape/IntentState come from the lexv2-runtime Smithy model.

Cause 1 of 10: a multi-valued slot never fills, so no slot ever has shape List.
AWS: Smithy Shape enum = Scalar | List | Composite, and Slot.values is 'a list of one or more values that the user provided for the slot'. A slot authored with multipleValuesSetting.allowMultipleValues = true is filled with shape 'List' and a values list of Scalar slots (one per value heard, each with its own interpretedValue/resolvedValues), both in the code-hook event and in the turn's sessionState; a single-valued slot of the same intent stays shape 'Scalar'.
Emulator: the multi-valued slot is never filled — the hook and the turn see it as null ('extras': None, the hook reading None), the intent stays InProgress and is never fulfilled; one check's hook log is empty (the harness JSON-decode fails) and another dereferences the null slot.
Why: list slots ('toppings', 'passengers') are a core authoring feature; a bot built on one can never complete a turn here, and a hook that iterates slot['values'] crashes.
Fix: the slot-capture stage of the lexv2-runtime dialog engine must honour the slot's multipleValuesSetting — accumulate the heard values and serialize shape List with the per-value Scalar entries.
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-event-lists-slot-values-for-a-multi-valued-slot-even-holding-one, lambda__lexv2-models__lexv2-runtime.code-hook-event-maps-a-single-valued-slot-as-scalar-and-a-multi-valued-slot-as-list, lambda__lexv2-models__lexv2-runtime.fulfillment-hook-sees-list-shape-for-multi-valued-slot-and-scalar-otherwise, lambda__lexv2-models__lexv2-runtime.multi-valued-slot-reaches-the-fulfillment-hook-as-a-list-of-scalar-values.

Cause 2 of 10: a List-shaped hook reply for a single-valued slot is stored as a List instead of collapsed to a scalar.
AWS: recorded behavior — when a code hook returns a slot as {'shape': 'List', 'value': V, 'values': [...]} for a slot whose multipleValuesSetting is off, Lex keeps the single value: the stored and returned slot is {'value': V, 'shape': 'Scalar'} with no values list.
Emulator: the reply is echoed as given — {'value': {...}, 'shape': 'List', 'values': [{'value': {...}, 'shape': 'Scalar'}]}.
Why: the client's SDK models a single-valued slot as Scalar; it now receives a List shape with a values list for a slot that cannot have several values, so value-reading code that trusts the authored arity breaks.
Fix: the code-hook reply application must normalize a returned slot against the authored slot's multipleValuesSetting, dropping shape List/values for a single-valued slot.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-list-shaped-reply-for-a-single-valued-slot-is-stored-as-a-scalar-value.

Cause 3 of 10: the intent confirmation step never runs — the turn closes instead of asking.
AWS: Smithy DialogAction.type includes ConfirmIntent ('asking the user if the intent is complete and ready to be fulfilled') and ConfirmationState = Confirmed | Denied | None. When the intent declares an intentConfirmationSetting and all required slots are filled, the turn ends with dialogAction.type 'ConfirmIntent' and the confirmation prompt; the user's answer sets confirmationState Confirmed (then fulfillment runs) or Denied (then the declination response plays and the intent is closed); an unrecognized answer re-plays the confirmation prompt.
Emulator: the opening turn ends with dialogAction.type 'Close' — confirmation is skipped entirely, so neither the prompt, nor confirmationState, nor the declination path exists.
Why: confirmation is the user-facing safety step before a booking/payment is fulfilled. The emulator fulfills without ever asking, which both diverges and removes a guard the client's conversation depends on.
Fix: the dialog-engine step ordering — after required slots are filled, run the intent's intentConfirmationSetting (prompt, confirmationState handling, declinationResponse, retries) before fulfillment.
Traces: check ids lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-disabled-confirmed-intent-skips-lambda-negative, lambda__lexv2-models__lexv2-runtime.confirmation-code-hook-receives-its-label-and-the-users-answer, lambda__lexv2-models__lexv2-runtime.unrecognized-confirmation-answer-retries-through-the-elicitation-code-hook.

Cause 4 of 10: the slot-elicitation code hook is not invoked on a slot retry.
AWS: recorded behavior — when an answer does not capture the slot and the slot's capture/elicitation code hook is enabled, Lex invokes the function for that retry (with the step's invocationLabel) before re-playing the prompt.
Emulator: no invocation happens at all on the retry (the hook log stays empty).
Why: retry hooks are where clients fix up or re-prompt on bad input; the function is silently skipped, so the bot re-asks without the client's logic ever running.
Fix: the slot-capture/retry branch of the dialog engine must invoke the configured elicitation code hook (and respect its enabled flag).
Traces: check id lambda__lexv2-models__lexv2-runtime.disabled-elicitation-code-hook-is-not-invoked-on-slot-retry.

Cause 5 of 10: an optional slot is never elicited and blocks the intent from becoming ReadyForFulfillment.
AWS: Smithy IntentState includes ReadyForFulfillment. An intent whose remaining slot is not required is not blocked by it: once the required slots are filled the intent reaches ReadyForFulfillment (the optional slot stays null unless a hook elicits it or the user volunteers it).
Emulator: after the required slot fills, the turn ends ('Close', 'InProgress') — the optional slot is neither elicited nor ignored, so the intent never becomes ready.
Why: a client polling intent.state to know when to fulfill waits forever; the dialog deadlocks on a slot AWS treats as optional.
Fix: the slot-filling/readiness computation in the dialog engine must consider only required slots (slotPriorities / required flag) when deciding ReadyForFulfillment.
Traces: check id lambda__lexv2-models__lexv2-runtime.optional-slot-fills-at-intent-elicitation-or-from-the-dialog-hook.

Cause 6 of 10: an utterance that matches a different intent mid-dialog does not switch intents.
AWS: recorded behavior — while an intent is in progress, input is still run through NLU; an utterance matching another intent switches the active intent to it (and invokes that intent's hooks), which is how a 'pause/resume' design parks and restores an intent through session attributes.
Emulator: the in-progress intent stays active — 'pause' left intent ReserveTable InProgress and the PauseChat intent was never matched or run.
Why: a client cannot implement any interruption flow (cancel, help, pause) because the bot cannot leave the current intent.
Fix: the intent-matching stage must re-run NLU on each turn of an in-progress dialog and switch the active intent when another intent matches.
Traces: check id lambda__lexv2-models__lexv2-runtime.resume-intent-hook-restores-the-paused-intent-from-session-attributes.

Cause 7 of 10: the delegating dialog hook is handed the wrong proposedNextState and the fulfillment pass never happens.
AWS: recorded behavior — a dialog code hook that replies Delegate hands the next step back to Lex; the event's `proposedNextState` carries Lex's proposal only while there IS one (the slot elicitation it is about to perform) and is absent on the pass where Lex has nothing to propose; once all slots are filled the turn continues into the fulfillment pass, i.e. the function is invoked again with invocationSource 'FulfillmentCodeHook'.
Emulator: the later dialog call still carries a proposal ('ElicitSlot:Speed', 'Close:') where none is due, and no fulfillment invocation ever follows — the recorded sources are ['DialogCodeHook', 'DialogCodeHook'].
Why: a hook that branches on proposedNextState (the documented way to inspect and override Lex's plan) is fed a plan AWS does not send, and the fulfillment logic of every delegating bot is never reached.
Fix: the dialog engine's delegate handling — compute proposedNextState only when a next step is proposed, and advance a filled, delegated intent into the FulfillmentCodeHook pass.
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function, lambda__lexv2-models__lexv2-runtime.delegating-dialog-hook-is-shown-the-proposed-slot-elicitation, lambda__lexv2-models__lexv2-runtime.dialog-hook-event-names-dialog-code-hook-as-its-source.

Cause 8 of 10: the intent's fulfillment success/failure responses never play.
AWS: recorded behavior — the intent's fulfillmentCodeHook carries a postFulfillmentStatusSpecification with a successResponse and a failureResponse: when the hook closes the intent Fulfilled, Lex plays the successResponse message; when it closes it Failed, the failureResponse; and when the fulfillment code hook is DISABLED (enabled/active false) Lex treats fulfillment as successful and still plays the successResponse without calling any function.
Emulator: the turn comes back with messages [] in all of those cases — neither response specification is ever played.
Why: for many bots the only thing the user hears at the end of a turn is this configured response; the conversation ends silently, and a client cannot distinguish success from failure from the turn's messages.
Fix: the fulfillment stage of the dialog engine must apply the intent's postFulfillmentStatusSpecification (success/failure) and treat a disabled fulfillment hook as a successful fulfillment that still plays the successResponse.
Traces: check ids lambda__lexv2-models__lexv2-runtime.dialog-code-hook-failed-intent-gets-the-failure-response, lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-is-skipped-and-its-success-response-still-plays, lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-plays-its-success-response-without-calling-the-function, lambda__lexv2-models__lexv2-runtime.disabled-fulfillment-hook-sends-success-response-without-invoking-the-function.

Cause 9 of 10: a turn with no messages serializes messages as [] instead of omitting the member.
AWS: Smithy RecognizeTextResponse.messages is an optional list (length 0..10). When a turn produces no message — e.g. the matched intent's fulfillment code hook is inactive, so no function runs and no response is configured — AWS omits the member entirely, so an SDK reports no 'messages' key at all.
Emulator: the member is always present, serialized as [].
Why: a client distinguishing 'no messages' from 'an empty message list' (an `if 'messages' in response` / `response.get('messages') is None` test, which is what the recording asserts) takes the wrong branch on every silent turn.
Fix: the RecognizeText response serializer must omit messages when the turn produced none, rather than emitting an empty list.
Traces: check id lambda__lexv2-models__lexv2-runtime.fulfillment-code-hook-is-called-only-while-active.

Cause 10 of 10: a later turn of an existing session is not fulfilled by the hook.
AWS: recorded behavior — a second utterance in the same session that again matches FallbackIntent invokes that intent's fulfillment code hook exactly as the first did, with the session's stored sessionAttributes, and the hook's message is returned (the client need send no sessionState on that turn).
Emulator: the later turn comes back with no messages at all, so the hook's reply (and the stored ticket it reads) is absent, while the first turn of the same session worked.
Why: a client that keeps a session alive across turns sees the hook stop running after the first turn — the session appears to go mute, and the state the hook maintains stops advancing.
Fix: the dialog engine's turn entry path must re-resolve and invoke the matched intent's code hooks for every turn of an existing session, reading sessionAttributes from the stored session when the request carries none.
Traces: check id lambda__lexv2-models__lexv2-runtime.fallback-intent-fulfillment-hook-receives-the-session-attributes.

## Evidence
Cause 1 — "the two-topping slot reached the hook as None, expected shape List"; "json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)" (the hook log attribute was never written); "'I want a thin flatbread with olive and mushroom' ended in intent {'name': 'OrderFlatbread', 'slots': {'extras': None, 'base': {... 'shape': 'Scalar'}}, 'state': 'InProgress'}, expected OrderFlatbread Fulfilled"; "TypeError: 'NoneType' object is not subscriptable" at assert toppings['shape'] == 'List'.

Cause 2 — "RecognizeText returned the slot as {'value': {'originalValue': 'rowboat', 'interpretedValue': 'rowboat', 'resolvedValues': ['rowboat']}, 'shape': 'List', 'values': [{'value': {...}, 'shape': 'Scalar'}]}, expected one scalar value whose interpreted value is the hook's 'rowboat', with no shape List and no values list".

Cause 3 — "the desk opening turn ended with 'Close', expected 'ConfirmIntent'"; "the opening turn's dialog action was 'Close', expected 'ConfirmIntent'"; "filling the slot gave ('Close', None, '<DialogCodeHook:-><DialogCodeHook:->', 'None'), expected the confirmation prompt and no labelled call".

Cause 4 — "the enabled retry hook produced [], expected one call {'label': 'CoffeeSizeMissed', 'source': 'DialogCodeHook', 'size': None}".

Cause 5 — "once the required slot filled the turn ended ('Close', 'InProgress'), expected ('Close', 'ReadyForFulfillment'): the optional slot is never elicited".

Cause 6 — "'pause' ended in intent {'name': 'ReserveTable', 'slots': {'Seating': None, 'Guests': {...}}, 'state': 'InProgress'} with attributes {'parked': '{\"Guests\": ...}'}, expected PauseChat run once by its hook".

Cause 7 — "the hook events logged '[\"DialogCodeHook||ElicitSlot:Speed\", \"DialogCodeHook|Wrap|ElicitSlot:Speed\"]', expected a dialog invocation with Wrap captured and no proposed next step, then fulfillment"; "after the slot was filled the hook recorded {'call1': 'DialogCodeHook/ElicitSlot:Nights', 'call2': 'DialogCodeHook/Close:', 'calls': '2'}, expected a second DialogCodeHook call carrying no proposal"; "after the slot was filled the function recorded sources ['DialogCodeHook', 'DialogCodeHook']".

Cause 8 — "a succeeding hook produced messages []; expected the success response 'Your balance lookup went through.' and not the failure response"; "the disabled intent returned messages [], expected only its success response 'your membership is updated', as if the hook had returned successfully"; "a disabled hook's turn said [], expected only the success response"; "the unhooked turn said []; a disabled hook counts as a successful one, so the success response 'Opening hours request handled.' is due".

Cause 9 — assertion `assert idle.get("messages") is None` → "an inactive fulfillment hook's turn returned messages []; the function must not have been called": the member is present-and-empty where AWS omits it.

Cause 10 — "the second fallback turn answered [], expected the stored ticket again" (expected ['FulfillmentCodeHook|FallbackIntent|<ticket>']), while the first fallback turn of the same session produced it.

## Steps to Reproduce
Common setup: Lambda function + execution role; Lex V2 bot with an en_US locale, built, a version and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function.

Cause 1: author a slot with multipleValuesSetting.allowMultipleValues=true plus a single-valued slot, utter a phrase filling both, and echo the event's slots — observe the multi-valued slot null and the intent stuck InProgress.

Cause 2: for a single-valued slot, have the hook return {'shape': 'List', 'value': V, 'values': [{'shape':'Scalar','value':V}]} — observe the List shape echoed back.

Cause 3: give the intent an intentConfirmationSetting, fill the required slots — observe dialogAction 'Close' instead of 'ConfirmIntent'; then answer 'yes'/'no'/garbage and observe no confirmationState handling, declination response or re-prompt.

Cause 4: enable the slot's elicitation/capture code hook and answer the prompt with input the slot type cannot capture — observe no invocation.

Cause 5: declare a required slot and a non-required slot; fill the required one — observe ('Close','InProgress') instead of ReadyForFulfillment.

Cause 6: start intent A (leaving a slot open), then utter a phrase matching intent B — observe intent A still active.

Cause 7: have the dialog hook always reply Delegate and record event.get('proposedNextState') and event['invocationSource'] — observe a proposal on the pass that should carry none and no FulfillmentCodeHook invocation.

Cause 8: configure the intent's fulfillmentCodeHook postFulfillmentStatusSpecification successResponse/failureResponse; run (a) a hook closing the intent Fulfilled, (b) one closing it Failed, (c) the same intent with the fulfillment hook disabled — observe messages [] in all three.

Cause 9: match an intent whose fulfillment code hook is inactive and inspect the raw response — observe a 'messages' member equal to [].

Cause 10: in one session, send an unmatched utterance (FallbackIntent, fulfillment hook attached) with sessionState.sessionAttributes {'ticket': T}; then send a second unmatched utterance with NO sessionState — observe no messages on the second turn.
