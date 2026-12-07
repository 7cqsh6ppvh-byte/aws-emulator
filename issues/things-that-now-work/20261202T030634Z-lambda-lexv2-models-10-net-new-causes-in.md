Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models.close-reply-with-an-incompatible-intent-state-is-refused lambda__lexv2-models.close-reply-without-intent-name-is-refused lambda__lexv2-models.close-reply-without-intent-state-is-refused lambda__lexv2-models.code-hook-event-omits-request-attributes-when-none-are-sent lambda__lexv2-models.codehook-timeout-session-attribute-sets-the-fulfillment-hook-timeout lambda__lexv2-models.dialog-code-hook-failed-intent-takes-the-failure-response lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response lambda__lexv2-models.dialog-hook-session-attribute-reaches-the-fulfillment-invocation-on-a-later-turn lambda__lexv2-models.fulfillment-function-messages-replace-the-configured-post-fulfillment-response lambda__lexv2-models.fulfillment-function-receives-nlu-confidence-for-every-interpretation lambda__lexv2-models.fulfillment-hook-enabled-on-built-locale-runs-only-after-rebuild lambda__lexv2-models.inactive-initial-response-code-hook-is-not-invoked lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook
Issue-Key: lambda__lexv2-models.close-reply-with-an-incompatible-intent-state-is-refused|_refusal#6|AssertionError|raise AssertionError(f"expected the turn to be refused, it succeeded: {answer!r}")
Issue-Key: lambda__lexv2-models.close-reply-without-intent-name-is-refused|run#7|AssertionError|assert (code, message) == ("DependencyFailedException", _REFUSED), (
Issue-Key: lambda__lexv2-models.close-reply-without-intent-state-is-refused|_refusal#6|AssertionError|raise AssertionError(f"expected the turn to be refused, it succeeded: {answer!r}")
Issue-Key: lambda__lexv2-models.code-hook-event-omits-request-attributes-when-none-are-sent|run#9|AssertionError|assert seen == {"source": "FulfillmentCodeHook", "keyed": False, "value": None}, (
Issue-Key: lambda__lexv2-models.codehook-timeout-session-attribute-sets-the-fulfillment-hook-timeout|run#8|AssertionError|assert short == ("Failed", [_TIMED_OUT_REPLY]), (
Issue-Key: lambda__lexv2-models.dialog-code-hook-failed-intent-takes-the-failure-response|run#6|AssertionError|assert _texts(ok) == [_ON_SUCCESS], (
Issue-Key: lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response|run#11|AssertionError|assert (attrs.get("hookLabel"), attrs.get("hookSource")) == (_LABEL, "DialogCodeHook"), (
Issue-Key: lambda__lexv2-models.dialog-hook-session-attribute-reaches-the-fulfillment-invocation-on-a-later-turn|run#10|AssertionError|assert state.get("sessionAttributes") == {"openedWith": _OPENING[::-1], "label": "opening"}, (
Issue-Key: lambda__lexv2-models.fulfillment-function-messages-replace-the-configured-post-fulfillment-response|run#20|AssertionError|assert contents == [_CONFIGURED], (
Issue-Key: lambda__lexv2-models.fulfillment-function-receives-nlu-confidence-for-every-interpretation|run#14|AssertionError|assert isinstance(seen[name], (int, float)) and 0.0 <= seen[name] <= 1.0, (
Issue-Key: lambda__lexv2-models.fulfillment-hook-enabled-on-built-locale-runs-only-after-rebuild|run#18|AssertionError|assert "fulfilledBy" not in attrs and _HOOK_REPLY not in msgs, (
Issue-Key: lambda__lexv2-models.inactive-initial-response-code-hook-is-not-invoked|run#7|AssertionError|assert active[:1] == [labelled], (
Issue-Key: lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code|run#16|AssertionError|assert (value or {}).get("interpretedValue") == "MO", (
Issue-Key: lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook|run#21|AssertionError|assert labels.count(_RETRY) == 1, (
Issue-Commit: 28debefc4cd60be4c2c9af41c3ca1bfed29a67ad

# lambda__lexv2-models: 10 net-new causes in the Lex V2 Lambda code-hook contract — a malformed hook reply is served as a 200 turn, invocationLabel is never set, requestAttributes is emitted empty, nluConfidence is sent as an object, configured post-code-hook/post-fulfillment responses never play, the codehook timeout attribute is ignored, built-in time slots are not interpreted, and authoring changes take effect without a locale rebuild

> _Note: this issue was identified against the code base at commit `28debefc4cd60be4c2c9af41c3ca1bfed29a67ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
A Lex V2 bot whose alias carries a Lambda code hook (lexv2-models botAliasLocaleSettings[<locale>].codeHookSpecification.lambdaCodeHook) diverges from AWS on ten independent points. The Lex V2 code-hook EVENT is not a Smithy shape, so statements about its members are recorded behavior only (AWS reference: the Lex V2 "Interpreting the input event format" / lambda-input-response-format documentation); everything stated about SessionState / Intent / Slot / Value / Interpretation / ConfidenceScore and about the refusal is taken from the lexruntimev2 Smithy model. Ten independent causes; ALL TEN must be closed before this issue is submitted.

Related open issues, named so a fixer can see the overlap but NOT covering these checks (they are filed under a different service heading and carry different replay keys): 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-8-net-new.md (its Cause 2 is the same invocationLabel defect as Cause 2 below, its Cause 4 the same built-in-time resolver as Cause 9 below), 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-6-net-new.md and 20261127T103301Z-lambda-lexv2-models-lexv2-runtime-4-net-new.md (malformed-hook-reply refusals on the lexv2-runtime heading).

Cause 1 of 10: a Lambda code-hook reply whose sessionState.intent is not a valid combination is served as a successful 200 turn instead of being refused.
AWS: a code-hook reply is validated before Lex applies it. Two invalid replies that AWS refuses with HTTP 424 DependencyFailedException (Smithy: RecognizeText errors include DependencyFailedException, errorKind client, httpError 424; message is required): (a) dialogAction.type Close together with intent.state ReadyForFulfillment — message fixed text "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: IntentState cannot be ReadyForFulfillment when DialogActionType is not Delegate. at [Source: UNKNOWN; byte offset: #UNKNOWN]" (no variable part); (b) a Close reply that omits intent.state altogether — same error class, refused rather than applied. Smithy Intent.state is the IntentState enum and DialogAction.type is required, so the pairing rule is a service-side reply rule, not a wire-shape rule.
Emulator: both replies are applied and the turn answers HTTP 200. For (a) the response carries sessionState.dialogAction.type Close with sessionState.intent.state ReadyForFulfillment; for (b) it carries an intent with name and confirmationState but no state at all.
Why: a client that relies on Lex policing its own hook contract gets a session whose state is impossible (Close + ReadyForFulfillment) or incomplete (no state) and silently stores it; the bug surfaces later, far from the handler that caused it, and never as the 424 the SDK models.
Fix: the code-hook reply validation stage of the lexv2-runtime dialog engine behind RecognizeText/RecognizeUtterance (reject before applying the reply; raise DependencyFailedException).
Traces: check ids lambda__lexv2-models.close-reply-with-an-incompatible-intent-state-is-refused, lambda__lexv2-models.close-reply-without-intent-state-is-refused.

Cause 2 of 10: the refusal message for a hook reply missing intent.name is the emulator's own wording, not AWS's.
AWS: a Close reply whose sessionState.intent has no name is refused 424 DependencyFailedException with the fixed text "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `AutoValue_Intent$Builder`, problem: Missing required properties: name at [Source: UNKNOWN; byte offset: #UNKNOWN]" (Smithy Intent.name is required, length min 1). The whole string is fixed text for this error class — it has no variable part.
Emulator: the status and error code are right (424 DependencyFailedException) but the message is "Invalid Lambda Response: Received invalid response from Lambda: sessionState: missing required member: intent.name".
Why: an error message is part of the contract; a client or test that matches on AWS's text (or on the `AutoValue_Intent$Builder` marker that distinguishes a missing-name reply from other invalid replies) cannot tell this refusal apart from any other one.
Fix: the message builder for the invalid-code-hook-reply refusal in the lexv2-runtime code-hook reply validation.
Traces: check id lambda__lexv2-models.close-reply-without-intent-name-is-refused.

Cause 3 of 10: invocationLabel is never present on the code-hook event.
AWS: recorded behavior — when a dialog code hook is attached to a labelled step (lexv2-models initialResponseSetting / slotCaptureSetting / intentConfirmationSetting codeHook.invocationLabel), the event for THAT step carries `invocationLabel` holding exactly the configured label; the unlabelled passes (the user's answer to a prompt, and the fulfillment pass) carry no label.
Emulator: the member is absent on every invocation, so a hook that branches on it reads None/'' for every step — replay sees hookLabel '' where 'screening' is due, label '' where the dialog hook's own label is due, calls ['DialogCodeHook:', 'FulfillmentCodeHook:'] where the first call must be 'DialogCodeHook:OpeningStep', and labels ['-', '-'] where 'sizeRetry' is due once.
Why: the label is the only thing telling one hook function WHICH configured step it is serving; without it every step collapses into one indistinguishable call and the labelled validation/retry branches of a real bot never run.
Fix: the code-hook event builder in the lexv2-runtime dialog engine — carry the invocationLabel of the step that triggered the invocation, and omit it on the unlabelled passes.
Traces: check ids lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response, lambda__lexv2-models.dialog-hook-session-attribute-reaches-the-fulfillment-invocation-on-a-later-turn, lambda__lexv2-models.inactive-initial-response-code-hook-is-not-invoked, lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook.

Cause 4 of 10: the code-hook event carries an empty requestAttributes map where AWS omits the key.
AWS: recorded behavior — when the caller sends no requestAttributes, the code-hook event has NO requestAttributes key at all (the member is absent, not an empty object). Smithy RecognizeText.requestAttributes is an optional StringMap, so an absent map is the modelled representation of "none sent".
Emulator: the event carries requestAttributes {}.
Why: a handler that tests `'requestAttributes' in event` (the documented way to tell "the client sent none" from "the client sent some") takes the wrong branch, and a handler that forwards the key on re-entry starts sending an empty map Lex then has to interpret.
Fix: the code-hook event builder — omit requestAttributes when the request carried none instead of serializing an empty map.
Traces: check id lambda__lexv2-models.code-hook-event-omits-request-attributes-when-none-are-sent.

Cause 5 of 10: the x-amz-lex:codehook-timeout-ms session/request attribute is ignored, so a slow hook is never timed out.
AWS: recorded behavior — the reserved attribute x-amz-lex:codehook-timeout-ms sets the per-invocation timeout Lex allows the code hook; a hook that runs past it is abandoned, the intent ends Failed, and the configured failure response for that hook plays.
Emulator: with x-amz-lex:codehook-timeout-ms=1000 a hook that sleeps about 8 s is still awaited to completion and the turn ends Fulfilled with the hook's own message, so the configured timeout reply never plays.
Why: the attribute is how a client bounds conversational latency; ignoring it means a slow or hung hook holds the turn for the whole Lambda timeout instead of degrading to the configured failure path, and a client's latency budget and its timeout copy are both unreachable.
Fix: the code-hook invocation step of the lexv2-runtime dialog engine — read the reserved timeout attribute, bound the invoke on it, and take the configured failure path on expiry.
Traces: check id lambda__lexv2-models.codehook-timeout-session-attribute-sets-the-fulfillment-hook-timeout.

Cause 6 of 10: the dialog code hook's configured postCodeHookSpecification success/failure response never plays.
AWS: recorded behavior — a dialog code hook configured with a postCodeHookSpecification plays its successResponse when the hook succeeds and its failureResponse when the hook fails; those messages appear in the turn's `messages` list.
Emulator: the turn's messages list is empty after a hook that succeeded, where only the configured success response is due.
Why: the success/failure copy configured on the bot is the only thing the end user hears for that step; a bot whose author put the wording in the model, not in the handler, answers with silence.
Fix: the post-code-hook response stage of the lexv2-runtime dialog engine — select and emit the configured success/failure response after the dialog hook returns.
Traces: check id lambda__lexv2-models.dialog-code-hook-failed-intent-takes-the-failure-response.

Cause 7 of 10: the configured post-fulfillment response never plays when the fulfillment function returns no messages.
AWS: recorded behavior — messages a fulfillment code hook returns REPLACE the intent's configured postFulfillmentStatusSpecification response; when the hook returns none, the configured success (or failure) response is what the turn says.
Emulator: a turn whose fulfillment hook returned no messages answers with an empty messages list, where the configured success response is due.
Why: same client impact as Cause 6 on the fulfillment leg — the modelled confirmation copy is lost, and the replace-vs-fall-back rule cannot be exercised at all.
Fix: the post-fulfillment response stage of the lexv2-runtime dialog engine — fall back to the configured response when the hook returns no messages.
Traces: check id lambda__lexv2-models.fulfillment-function-messages-replace-the-configured-post-fulfillment-response.

Cause 8 of 10: nluConfidence is handed to the code hook as the API's object shape instead of a bare number.
AWS: recorded behavior — in the code-hook EVENT each entry of `interpretations` carries nluConfidence as a plain number between 0 and 1. The object form belongs to the API response only: Smithy Interpretation.nluConfidence targets ConfidenceScore, a structure with a single `score` double. The two serializations are not interchangeable.
Emulator: the event's interpretations carry nluConfidence as {"score": <double>}.
Why: every handler that compares nluConfidence to a threshold (the documented way to decide whether to trust an interpretation) raises a type error or compares a dict against a float and takes the wrong branch.
Fix: the code-hook event builder — serialize nluConfidence as the scalar score for the event, keeping ConfidenceScore for the RecognizeText/RecognizeUtterance response.
Traces: check id lambda__lexv2-models.fulfillment-function-receives-nlu-confidence-for-every-interpretation.

Cause 9 of 10: a built-in AMAZON.Time range utterance is not interpreted, so interpretedValue echoes the user's words.
AWS: for a built-in time slot type, Lex fills Value.originalValue with what the user said and Value.interpretedValue with the normalized value — for a time RANGE such as "in the morning" that is the range code 'MO'. Smithy Value.interpretedValue is required and documented as "the value that Amazon Lex V2 determines for the slot"; resolvedValues is "a list of values that Amazon Lex V2 determines are possible resolutions ... the first value matches the interpretedValue".
Emulator: the slot comes back as {'originalValue': 'in the morning', 'interpretedValue': 'in the morning'} — the raw utterance copied into interpretedValue, with no resolvedValues.
Why: consumers read interpretedValue precisely because it is normalized; they now get free text to re-parse, and a time-range slot carries no code at all.
Fix: the built-in slot-type resolution stage of the lexv2-runtime dialog engine (AMAZON.Time, including its range codes), feeding both the code-hook event and the turn's sessionState.
Traces: check id lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code.

Cause 10 of 10: an authoring change to a locale takes effect at runtime without BuildBotLocale, so the built snapshot is not honoured.
AWS: recorded behavior — the runtime serves the locale as it was BUILT. Enabling a fulfillment code hook on an already-built locale does not change any turn until the locale is rebuilt (and the alias points at a version containing that build); only after the rebuild does the new hook run.
Emulator: a turn taken BEFORE the rebuild already reaches the newly configured hook (replay: fulfilledBy 'FulfillmentCodeHook' with the new hook's message), i.e. the runtime reads live authoring state.
Why: the build boundary is what makes Lex authoring safe — a half-finished edit must not reach live traffic. Here every unbuilt edit is live immediately, so a client cannot stage changes, and cannot distinguish a built locale from an edited one.
Fix: the lexv2-runtime turn path must resolve the bot/version/alias to the BUILT locale snapshot produced by BuildBotLocale rather than to the current lexv2-models authoring records.
Traces: check id lambda__lexv2-models.fulfillment-hook-enabled-on-built-locale-runs-only-after-rebuild.

## Evidence
Cause 1 — "AssertionError: expected the turn to be refused, it succeeded: {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'sessionState': {'dialogAction': {'type': 'Close'}, 'intent': {'name': 'OrderCoffee', 'slots': {}, 'state': 'ReadyForFulfillment', 'confirmationState': 'None'}, ...}}" where 424 DependencyFailedException "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: IntentState cannot be ReadyForFulfillment when DialogActionType is not Delegate. at [Source: UNKNOWN; byte offset: #UNKNOWN]" is due; and "expected the turn to be refused, it succeeded: ... 'intent': {'name': 'OrderCoffee', 'slots': {}, 'confirmationState': 'None'} ..." for the Close reply with no intent.state.

Cause 2 — "AssertionError: a Close reply without the intent name gave 'DependencyFailedException' 'Invalid Lambda Response: Received invalid response from Lambda: sessionState: missing required member: intent.name', expected DependencyFailedException 'Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `AutoValue_Intent$Builder`, problem: Missing required properties: name at [Source: UNKNOWN; byte offset: #UNKNOWN]'".

Cause 3 — "the hook marked {'hookLabel': '', 'hookSource': 'DialogCodeHook', 'outcome': 'pass'}, expected label 'screening' from a DialogCodeHook call"; "the opening turn returned attributes {'openedWith': 'moor letoh a evreser', 'label': ''}, expected the dialog hook's openedWith and its invocation label"; "the active intent logged calls ['DialogCodeHook:', 'FulfillmentCodeHook:'], expected its first call to be 'DialogCodeHook:OpeningStep'"; "after an uncapturable answer the hook saw labels ['-', '-'], expected 'sizeRetry' once".

Cause 4 — "a turn without request attributes handed the function {'keyed': True, 'source': 'FulfillmentCodeHook', 'value': {}}, expected a FulfillmentCodeHook event with no requestAttributes key" (the key is present and empty).

Cause 5 — "with x-amz-lex:codehook-timeout-ms=1000 the 8 s hook ended the turn ('Fulfilled', ['booked']), expected the intent Failed with the configured timeout reply 'The kitchen took too long to answer.'".

Cause 6 — "a hook that succeeded produced messages [], expected only 'Your balance lookup went through.'".

Cause 7 — "the tea turn answered [], expected the configured success response 'Your order is placed.'".

Cause 8 — "interpretation CheckBalance carried nluConfidence {'score': 1.0}, expected a number in [0, 1]".

Cause 9 — "RecognizeText reports the slot value {'originalValue': 'in the morning', 'interpretedValue': 'in the morning'}, expected interpretedValue 'MO'".

Cause 10 — "before the rebuild a turn already reached the new hook: {'fulfilledBy': 'FulfillmentCodeHook'} ['Balance handled by the fulfillment function.']".

## Steps to Reproduce
Common setup for every cause: create a Lambda function and an execution role; create a Lex V2 bot with an en_US locale, an intent with sample utterances and slots, BuildBotLocale, CreateBotVersion, and a bot alias whose botAliasLocaleSettings['en_US'].codeHookSpecification.lambdaCodeHook names the function; grant lex.amazonaws.com lambda:InvokeFunction. Then drive turns with lexv2-runtime RecognizeText.

Cause 1: have the handler return sessionState {'dialogAction': {'type': 'Close'}, 'intent': {'name': <intent>, 'state': 'ReadyForFulfillment'}} and, in a twin, a Close reply whose intent omits 'state'. Call RecognizeText — expect 424 DependencyFailedException both times; observe HTTP 200 with the invalid session state applied.

Cause 2: have the handler return a Close reply whose sessionState.intent has no 'name'. Call RecognizeText — compare the DependencyFailedException message byte-for-byte with AWS's `AutoValue_Intent$Builder` text.

Cause 3: set codeHook.invocationLabel on the intent's initialResponseSetting and on a slot's slotCaptureSetting (e.g. 'OpeningStep', 'sizeRetry', 'screening'); have the handler append event['invocationSource'] + ':' + str(event.get('invocationLabel')) to a session attribute; drive the opening turn and a slot retry — observe every entry with an empty/absent label.

Cause 4: call RecognizeText with NO requestAttributes and have the handler report ('requestAttributes' in event) and its value — observe True and {}.

Cause 5: call RecognizeText with requestAttributes {'x-amz-lex:codehook-timeout-ms': '1000'} against an intent whose fulfillment hook sleeps ~8 s and whose postFulfillmentStatusSpecification has a timeout/failure response — observe the turn Fulfilled with the hook's own message.

Cause 6: configure a dialog code hook with postCodeHookSpecification successResponse/failureResponse and have the hook succeed — observe messages [].

Cause 7: configure postFulfillmentStatusSpecification successResponse and have the fulfillment hook return NO messages — observe messages [].

Cause 8: have the handler echo json.dumps(event['interpretations'][0].get('nluConfidence')) — observe {"score": 1.0} instead of 1.0.

Cause 9: declare a slot of built-in type AMAZON.Time, utter "in the morning", and read the slot from the turn's sessionState and from the hook event — observe interpretedValue 'in the morning' instead of 'MO'.

Cause 10: on an already-built locale, enable a fulfillment code hook on an intent via lexv2-models and immediately run a turn WITHOUT BuildBotLocale — observe the new hook already running.
