Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-sentiment-only-when-the-alias-detects-it
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots|run#11|AssertionError|assert (only.get("resolvedContext") or {}).get("intent") == _INTENT, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots|run#42|AssertionError|assert matching[0].get("resolvedContext") == {"intent": _INTENT}, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription|run#29|AssertionError|assert only["intent"] == "OpenTracker", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment|run#14|AssertionError|assert steps == want, f"a captured zone left the steps {steps!r}, expected {want!r}"
Issue-Key: lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label|run#35|AssertionError|assert labelled == [retry, late_retry, capture], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function|run#7|AssertionError|assert state["sessionAttributes"].get("path") == "success", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event|run#30|AssertionError|assert live == [_CONTEXT], f"after fulfilment the active contexts were {live!r}"
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-sentiment-only-when-the-alias-detects-it|run#5|KeyError|heard = json.loads(answer["sessionState"]["sessionAttributes"]["labels"])
Issue-Commit: e736a2c9b2bb0fd41fe4d92f2626f963b7a54749

# lambda__lexv2-models__lexv2-runtime: 6 net-new causes in the code-hook event and dialog engine — transcriptions carry no resolvedContext, the capture step is unlabelled and runs the fulfillment hook, retry/capture hook passes never happen, a delegating reply skips the success step, fulfilled output contexts are not activated, and hook sessionAttributes do not reach the turn

> _Note: this issue was identified against the code base at commit `e736a2c9b2bb0fd41fe4d92f2626f963b7a54749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
6 net-new causes on the Lex V2 code-hook/dialog path of this heading, each with its own failing check ids. All six must be closed. The code-hook event and reply are not Smithy shapes, so event members are recorded behavior only (AWS reference: Lex V2 'Interpreting the input event format' / 'lambda-input-response-format'); session-state and authoring statements are from the lexruntimev2 and lexmodelsv2 models.

Cause 1 of 6: the event's transcriptions are present but carry no resolvedContext, so the hook cannot see which intent a transcription resolved to.
AWS:      Recorded behavior only (the lexruntimev2 model has no Transcription shape; the event is not modeled). Every code-hook event carries a transcriptions list; each entry carries the transcription text, its transcriptionConfidence, its resolvedSlots AND a resolvedContext object naming the intent that transcription resolved to — {"intent": "<intent name>"} for a transcription that matched an intent. For a typed RecognizeText turn there is exactly one entry, at full confidence, whose resolvedContext names the matched intent.
Emulator: the transcriptions list now exists, but every entry's resolvedContext is absent/None, on both the dialog and the ranked-transcription legs: "the typed transcription resolved context None, expected intent 'ReserveCabin'", "the transcription's resolvedContext is None, expected intent 'BookLesson'", "transcription resolved to intent None, expected 'OpenTracker'". The intent names are this check's bots; the requirement is that resolvedContext.intent names whichever intent the transcription resolved to.
Why:      resolvedContext is how a hook second-guesses NLU — it is the only per-transcription statement of what Lex concluded. Without it a hook that re-ranks or audits alternatives cannot tell a matched transcription from an unmatched one, and reads None for every entry.
Fix:      The code-hook event builder in the lexv2-runtime dialog engine behind RecognizeText/RecognizeUtterance — populate each transcription's resolvedContext (intent) alongside the resolvedSlots it already emits.
Traces:   lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots, lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots, lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription.

Cause 2 of 6: on the slot-capture pass the event carries no invocationLabel, and the pass is delivered as a FulfillmentCodeHook invocation instead of the DialogCodeHook.
AWS:      Smithy (com.amazonaws.lexmodelsv2): SlotCaptureSetting.codeHook is a DialogCodeHookInvocationSetting whose invocationLabel "indicates the dialog step from which the dialog code hook is happening". Recorded behavior: each configured dialog step invokes the hook with invocationSource 'DialogCodeHook' and that step's own invocationLabel — the opening step, the retry step and the capture step are three DialogCodeHook invocations carrying their three labels; the FulfillmentCodeHook pass happens only at fulfillment.
Emulator: over the captured session the steps recorded are 'DialogCodeHook:opening,DialogCodeHook:zoneRetry,DialogCodeHook:,FulfillmentCodeHook:' where 'DialogCodeHook:opening,DialogCodeHook:zoneRetry,DialogCodeHook:zoneRetry,DialogCodeHook:zoneCaptured' is due — the third pass has no label and the capture pass is reported as a fulfillment invocation. (The label values are this bot's configuration.)
Why:      invocationSource and invocationLabel together tell one function which step it serves. Reporting the capture step as fulfillment makes a hook run its fulfillment branch before the slot is validated, and the missing label leaves it unable to branch at all.
Fix:      The code-hook event builder plus the dialog engine's step dispatch — the capture step must invoke the DialogCodeHook with the SlotCaptureSetting.codeHook invocationLabel, and FulfillmentCodeHook must be reserved for the fulfillment pass.
Traces:   lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment.

Cause 3 of 6: the later retry and capture invocations of a slot-elicitation code hook never happen — only the first uncaptured pass reaches the function.
AWS:      Smithy (com.amazonaws.lexmodelsv2): SlotCaptureSetting.elicitationCodeHook is called when Lex does not capture a value and .codeHook after it does. Recorded behavior: over a retry sequence the function is called once per elicitation attempt and once on capture, each call carrying its own label and the slot value as it then stands — a second uncaptured answer calls the elicitation hook again (with the value it did hear) and the capturing answer calls the capture hook.
Emulator: only the first call is made: the labelled calls over the session are [{'label': 'SizeNotCaught', 'source': 'DialogCodeHook', 'size': None}] where three were due (the second retry with the heard value, then the capture).
Why:      Retry/validation logic lives in those later calls; a bot that re-elicits and then validates on capture never runs either, so a user's corrected answer is processed without the author's hook.
Fix:      The dialog engine's slot-elicitation retry loop — invoke the configured elicitation code hook on every uncaptured attempt and the capture code hook on capture, not only on the first attempt.
Traces:   lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label.

Cause 4 of 6: a delegating hook reply does not make Lex take the step's configured success path.
AWS:      Smithy (com.amazonaws.lexmodelsv2): DialogCodeHookInvocationSetting carries a required postCodeHookSpecification. Recorded behavior: with the hook's invocation enabled and the hook returning Delegate, Lex takes the success branch of that specification, so the success step's own effects (its response and the session attributes it sets, here path=success) are applied.
Emulator: after the function delegated, the session attributes are {'ran': 'CheckBalanceStart'} — only what the hook itself wrote — and the success step's path=success is never applied, i.e. postCodeHookSpecification is ignored.
Why:      The success/failure branch is the author's wiring between a hook's verdict and the conversation; ignored, the dialog does not advance and the author's configured response and next step are dead.
Fix:      The lexv2-runtime post-code-hook stage must evaluate the invoking step's postCodeHookSpecification and apply the matching branch's response, next step and state.
Traces:   lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function.

Cause 5 of 6: an intent's output contexts are not activated when the intent is fulfilled, so no active context reaches the next turn or its hook event.
AWS:      Smithy (com.amazonaws.lexruntimev2): SessionState.activeContexts is a list (0..20) of ActiveContext{name (required), timeToLive (required), contextAttributes (required)}, documented as "A context can be activated when a previous intent is fulfilled". Recorded behavior: once an intent with output contexts is fulfilled, those contexts are reported on the turn's sessionState and handed to the next turn's code-hook event until their timeToLiveInSeconds/turnsToLive expires.
Emulator: after fulfilment the active contexts are [] — the intent's output context is never activated, so the following turn's hook event carries none.
Why:      Output contexts are how a multi-intent conversation hands state forward and how follow-up intents are gated; with none activated, every follow-up hook sees an empty context list and follow-up intents cannot be reached.
Fix:      The dialog engine's fulfilment stage plus the session store — activate the fulfilled intent's configured output contexts (with their TTL budgets) and report them in the turn's sessionState and in the next turn's code-hook event.
Traces:   lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event.

Cause 6 of 6: the session attributes a code hook returns do not appear in the turn's sessionState, so the turn response carries none of them.
AWS:      Smithy (com.amazonaws.lexruntimev2): SessionState.sessionAttributes is the map of "key/value pairs representing session-specific context information ... passed between Amazon Lex V2 and a client application". Recorded behavior: the sessionAttributes a code hook returns in its reply's sessionState are the session's attributes for that turn and are returned to the caller on the turn's sessionState.
Emulator: the turn's sessionState.sessionAttributes does not contain the key the hook wrote — reading it raises KeyError 'labels' — so the hook's record of what it was handed never reaches the caller.
Why:      sessionAttributes is the documented channel from a hook back to the client; dropped, a hook cannot return anything it computed (here, what the event carried) and every client that reads a hook-set attribute gets nothing.
Fix:      The code-hook reply application stage in lexv2-runtime — the sessionAttributes the hook returns must be written into the session and serialised onto the turn's sessionState for RecognizeText/RecognizeUtterance.
Traces:   lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-sentiment-only-when-the-alias-detects-it.

Related, does not cover these: the open 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-8-net-new.md and 20261202T030634Z-lambda-lexv2-models-lexv2-runtime-8-net-new-5958f4.md describe earlier states of this surface (transcriptions absent entirely, invocationLabel absent on EVERY invocation, activeContexts not carried forward, sessionAttributes merged rather than replaced). Neither carries the replay key of any check below, and the emulator has moved past the states they describe: transcriptions and the opening/retry labels are now present, which is why the eight checks below fail on the narrower divergences above. File-and-name is therefore deliberate; a fixer should read those two issues alongside this one.

## Evidence
Cause 1 — code-hook-event-carries-ranked-transcriptions-with-inferred-slots (line 251): "AssertionError: the typed transcription resolved context None, expected intent 'ReserveCabin'" (assert (only.get("resolvedContext") or {}).get("intent") == _INTENT). dialog-code-hook-event-carries-transcriptions-with-resolved-slots (line 252): "AssertionError: the transcription's resolvedContext is None, expected intent 'BookLesson'". text-turn-hands-code-hook-one-full-confidence-transcription (line 256): "AssertionError: transcription resolved to intent None, expected 'OpenTracker'".

Cause 2 — code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment (line 275): "AssertionError: a captured zone left the steps 'DialogCodeHook:opening,DialogCodeHook:zoneRetry,DialogCodeHook:,FulfillmentCodeHook:', expected 'DialogCodeHook:opening,DialogCodeHook:zoneRetry,DialogCodeHook:zoneRetry,DialogCodeHook:zoneCaptured'".

Cause 3 — slot-retry-invokes-elicitation-code-hook-with-its-label (line 436): "AssertionError: over the session the labelled calls were [{'label': 'SizeNotCaught', 'source': 'DialogCodeHook', 'size': None}], expected [{'label': 'SizeNotCaught', 'source': 'DialogCodeHook', 'size': None}, {'label': 'SizeNotCaught', 'source': 'DialogCodeHook', 'size': 'large'}, {'label': 'SizeCaught', 'source': 'DialogCodeHook', 'size': 'large'}]".

Cause 4 — disabled-code-hook-invocation-takes-the-success-path-without-the-function (line 247): "AssertionError: after the function delegated the attributes are {'ran': 'CheckBalanceStart'}, expected the success step's path=success".

Cause 5 — fulfilled-intent-output-context-reaches-next-code-hook-event (line 270): "AssertionError: after fulfilment the active contexts were []" (assert live == [_CONTEXT]).

Cause 6 — code-hook-event-carries-sentiment-only-when-the-alias-detects-it (line 216): KeyError: 'labels' on answer["sessionState"]["sessionAttributes"]["labels"] — the attribute the hook returned is absent from the turn's sessionState.

Intent names, labels, slot values and attribute keys above are this replay's bot configuration filling the templates; the requirements are the members and the step/label/context relationships, not those values.

## Steps to Reproduce
Common setup: a Lambda function and execution role; a Lex V2 bot with an en_US locale, intents with sample utterances and slots, a built locale, a version and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function.

Cause 1: have the handler echo json.dumps(event['transcriptions']) into a session attribute and call RecognizeText with an utterance that matches an intent — each entry has transcription/transcriptionConfidence/resolvedSlots but no resolvedContext naming the matched intent.

Cause 2: configure invocationLabels on the intent's initialResponseSetting and on the slot's slotCaptureSetting.codeHook and .elicitationCodeHook; have the handler append event['invocationSource'] + ':' + (event.get('invocationLabel') or '') to a session attribute; drive opening, one uncaptured answer and one capturing answer — the capture pass arrives as 'FulfillmentCodeHook:' with no label.

Cause 3: with the same slot configuration, answer twice with values the slot cannot capture and then once with a value it can; count the hook calls — only the first elicitation call is made.

Cause 4: enable a dialog code hook whose postCodeHookSpecification success branch sets a distinguishable session attribute (path=success); have the handler reply with dialogAction Delegate; call RecognizeText and read the turn's sessionAttributes — only the hook's own writes are present.

Cause 5: configure an intent with an output context (timeToLive turnsToLive/timeToLiveInSeconds set), fulfil it, then read the turn's sessionState.activeContexts and the next turn's event — both are empty.

Cause 6: have the handler return sessionState.sessionAttributes containing a key it computed from the event, call RecognizeText and read the response's sessionState.sessionAttributes — the key is absent.

Then re-replay all eight check ids in trace_ids.
