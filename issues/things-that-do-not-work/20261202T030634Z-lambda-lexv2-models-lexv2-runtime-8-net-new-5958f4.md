Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label lambda__lexv2-models__lexv2-runtime.slot-elicitation-code-hook-enabled-runs-lambda-on-uncaptured-answer lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event lambda__lexv2-models__lexv2-runtime.code-hook-event-input-mode-follows-how-the-utterance-arrived lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values lambda__lexv2-models__lexv2-runtime.dialog-hook-event-nests-resolved-values-under-the-slot lambda__lexv2-models__lexv2-runtime.context-gated-intent-rejected-until-hook-activates-context lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set lambda__lexv2-models__lexv2-runtime.hook-reply-without-session-attributes-returns-the-stored-ones lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots|run#8|AssertionError|assert isinstance(seen, list) and len(seen) == 1, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots|run#36|AssertionError|assert isinstance(heard, list) and heard, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription|run#23|AssertionError|assert attrs.get("hook_has_field") == "yes", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment|run#6|AssertionError|assert steps == "DialogCodeHook:opening", f"after the opening turn the hook saw {steps!r}"
Issue-Key: lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function|run#6|AssertionError|assert state.get("sessionAttributes", {}).get("ran") == "CheckBalanceStart", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label|run#27|AssertionError|assert retry in calls(missed), (
Issue-Key: lambda__lexv2-models__lexv2-runtime.slot-elicitation-code-hook-enabled-runs-lambda-on-uncaptured-answer|run#28|AssertionError|assert len(retries) == 1, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event|run#21|AssertionError|assert fresh_attrs.get("hook_label") == "routeRead", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-event-input-mode-follows-how-the-utterance-arrived|run#5|AssertionError|assert attrs == {"mode": "Text", "reply": _TEXT_REPLY, "heard": _ASK,
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value|run#9|AssertionError|assert seen["interpretedValue"] == "15:30", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values|run#17|AssertionError|assert exact_value.get("interpretedValue") == "10:00", (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-nests-resolved-values-under-the-slot|run#17|AssertionError|assert later == {"Cups": three, "Size": big}, (
Issue-Key: lex-runtime-v2|RecognizeText|DependencyFailedException
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set|run#9|AssertionError|assert state.get("sessionAttributes") == issued, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.hook-reply-without-session-attributes-returns-the-stored-ones|run#43|AssertionError|assert swapped["sessionState"].get("sessionAttributes") == rotated, (
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it|_until#46|AssertionError|raise AssertionError(f"{what} was still {value!r} when the wait ran out")
Issue-Commit: 28debefc4cd60be4c2c9af41c3ca1bfed29a67ad

# lambda__lexv2-models__lexv2-runtime: 8 net-new causes in the code-hook event and session state — no transcriptions, no invocationLabel, a mis-spelled responseContentType, un-interpreted built-in time slots, missing resolvedValues, dropped activeContexts (surfacing as a 424), merged instead of replaced sessionAttributes, and an empty conversation text log

> _Note: this issue was identified against the code base at commit `28debefc4cd60be4c2c9af41c3ca1bfed29a67ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
The Lambda code hook IS invoked, but the event Lex hands it is missing whole members and carries un-interpreted values, state the hook returns is not carried forward, and nothing is written to the conversation log. The Lex V2 code-hook event is not a Smithy shape, so its members are recorded behavior only (AWS reference: the Lex V2 "Interpreting the input event format" / lambda-input-response-format documentation); everything stated about SessionState / Slot / Value / ActiveContext is from the lexruntimev2 Smithy model. Eight independent causes; ALL EIGHT must be closed before this issue is submitted.

Note for the fixer: the open issue 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-8-net-new.md describes these same eight causes, but it carries no replay keys, so the suite did not mark any of these sixteen checks as owned by it and they came back as live, un-covered failures. This issue re-files them WITH the failing check ids attached in trace_ids so the fix can be verified by replay; if that issue is still open, close the two together rather than fixing twice. The adjacent open issues 20261127T103301Z-lambda-lexv2-models-lexv2-runtime-4-net-new.md (its Cause 4 is the activeContexts GATING rule, not the dropping of contexts described in Cause 6 below) and 20261202T014140Z-lambda-lexv2-models-lexv2-runtime-10-net-new.md cover different causes on this heading.

Cause 1 of 8: the code-hook event carries no transcriptions.
AWS: recorded behavior — every code-hook event carries a `transcriptions` list; for a typed RecognizeText turn it holds exactly one entry whose transcription is the text the caller sent, whose transcriptionConfidence is full (1.0) and whose resolvedSlots hold the slots inferred from that transcription.
Emulator: the event has no transcriptions member at all — the hook reads None/[] (one check records hook_has_field 'no').
Why: a handler that ranks or audits alternative transcriptions — the documented way to second-guess ASR/NLU — gets nothing to read and either raises on the missing key or silently takes a wrong branch.
Fix: the code-hook event builder in the lexv2-runtime dialog engine behind RecognizeText/RecognizeUtterance.
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots, lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots, lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription.

Cause 2 of 8: invocationLabel is never set on the event.
AWS: recorded behavior — when a dialog code hook is configured on a labelled step (lexv2-models initialResponseSetting / slotCaptureSetting / intentConfirmationSetting codeHook.invocationLabel), the event for that step carries `invocationLabel` holding exactly that label; the unlabelled passes (the user's answer to a prompt, and the fulfillment pass) carry none.
Emulator: the member is absent on every invocation, so a hook that routes on it sees None for every step — replay sees 'DialogCodeHook:' where a labelled opening call is due, {'ran': ''} where 'CheckBalanceStart' is due, and label None where 'SizeNotCaught', 'hueRetry' and 'routeRead' are due.
Why: the label is the only thing that tells one hook function WHICH configured step it is serving; without it every step collapses into one indistinguishable call and labelled validation/retry logic never runs.
Fix: the code-hook event builder — carry the triggering step's invocationLabel and omit it on the unlabelled passes.
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment, lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function, lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label, lambda__lexv2-models__lexv2-runtime.slot-elicitation-code-hook-enabled-runs-lambda-on-uncaptured-answer, lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event.

Cause 3 of 8: the event's responseContentType is spelled without the space AWS uses.
AWS: recorded behavior — for a text turn the event's responseContentType is 'text/plain; charset=utf-8' (space after the semicolon), the same spelling the response's contentType carries.
Emulator: the event carries 'text/plain;charset=utf-8'.
Why: a handler that compares responseContentType to the documented literal — to decide whether to build SSML or plain text — takes the wrong branch on a byte-for-byte comparison.
Fix: the code-hook event builder must emit the canonical media-type spelling.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-event-input-mode-follows-how-the-utterance-arrived.

Cause 4 of 8: a built-in AMAZON.Time slot value is never interpreted.
AWS: for a built-in time slot type Lex fills Value.originalValue with the user's words and Value.interpretedValue with the normalized time ('15:30' for "3:30 pm", '10:00' for "10 AM"), listing the candidates in resolvedValues. Smithy Value.interpretedValue is required and documented as "the value that Amazon Lex V2 determines for the slot"; resolvedValues is "a list of values that Amazon Lex V2 determines are possible resolutions ... the first value matches the interpretedValue".
Emulator: interpretedValue is a copy of the raw utterance ('3:30 pm', '10 AM') and resolvedValues is null.
Why: every consumer of a time slot reads interpretedValue precisely because it is normalized; it now gets free text it must re-parse and loses the ambiguity candidates altogether.
Fix: the slot-resolution stage of the lexv2-runtime dialog engine must resolve built-in slot types into interpretedValue/resolvedValues instead of echoing the utterance.
Traces: check ids lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value, lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values.

Cause 5 of 8: resolvedValues is omitted from a slot value Lex itself filled.
AWS: Smithy Value.resolvedValues — "a list of values that Amazon Lex V2 determines are possible resolutions for the user input. The first value matches the interpretedValue." Recorded behavior: a slot Lex fills carries resolvedValues holding at least the interpreted value, both in the code-hook event and in the turn's sessionState.
Emulator: the member is omitted for such a slot — the hook receives {'shape': 'Scalar', 'value': {'interpretedValue': <v>, 'originalValue': <v>}} with no resolvedValues.
Why: a handler that validates against resolvedValues (the documented way to see what the slot type actually matched) sees an absent list and treats a resolved slot as unresolved.
Fix: the slot serializer shared by the code-hook event and the turn's sessionState must always populate Value.resolvedValues, interpreted value first.
Traces: check id lambda__lexv2-models__lexv2-runtime.dialog-hook-event-nests-resolved-values-under-the-slot.

Cause 6 of 8: active contexts a hook returns are not persisted, so the next turn's event has none and the hook fails.
AWS: Smithy SessionState.activeContexts is a list (0..20) of ActiveContext{name, timeToLive{timeToLiveInSeconds, turnsToLive}, contextAttributes}. A hook that returns activeContexts activates them for the session; while they live they are reported on each turn's sessionState AND handed to the next turn's code-hook event with contextAttributes intact, until the TTL/turn budget expires.
Emulator: the next turn's event carries no such context, so the handler that reads it raises, and the turn is answered HTTP 424 DependencyFailedException "The Lambda function <functionArn> ended its run in an error." — the emulator turns its own dropped state into a hook failure (the function ARN is the only variable part of that message).
Why: context passing is how a multi-intent conversation hands data forward; dropping it makes every follow-up hook fail and produces a 424 whose real cause is invisible to the client.
Fix: the session store plus the code-hook event builder — persist the activeContexts a hook reply returns (decrementing turnsToLive) and include them in the next turn's event and sessionState.
Traces: check id lambda__lexv2-models__lexv2-runtime.context-gated-intent-rejected-until-hook-activates-context.

Cause 7 of 8: the hook's sessionAttributes are merged into the stored set instead of replacing it.
AWS: recorded behavior — the sessionState.sessionAttributes a code hook returns IS the session's new attribute map; keys the caller sent that the hook does not return are dropped, both in the turn's response and in the following GetSession.
Emulator: the hook's map is merged over the stored one, so dropped keys survive the turn.
Why: a hook that clears or rotates session state (a checkout that must forget a ticket, a reset step) cannot; stale attributes keep leaking into later turns and into whatever the client persists from them.
Fix: the sessionAttributes application step of the code-hook reply handling — replace the stored map wholesale.
Traces: check ids lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set, lambda__lexv2-models__lexv2-runtime.hook-reply-without-session-attributes-returns-the-stored-ones.

Cause 8 of 8: nothing is ever written to the locale's conversation text log.
AWS: recorded behavior — with the bot locale's conversationLogSettings.textLogSettings enabled against a CloudWatch Logs group, every turn appends a conversation log event to that group, and a slot marked obfuscated appears MASKED in that log while the code-hook event receives the value in clear.
Emulator: the configured log group stays empty for the whole budget, so neither the log nor the obfuscation rule can be observed.
Why: conversation logs are a bot's audit trail; a client that depends on them (compliance review, masking of sensitive slots) gets no records at all and cannot verify that an obfuscated slot is masked.
Fix: the lexv2-runtime turn path must emit the conversation log event to the locale's configured textLogSettings destination, applying slot obfuscation to the logged copy only.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it.

## Evidence
Cause 1 — "AssertionError: typed text reached the hook with transcriptions None, expected exactly one"; "AssertionError: the dialog hook was handed transcriptions None, expected a non-empty list"; "AssertionError: the code hook event carried no transcriptions field: {'hook_has_field': 'no', 'hook_source': 'DialogCodeHook', 'hook_input_mode': 'Text', 'hook_transcriptions': '[]'}".

Cause 2 — "AssertionError: after the opening turn the hook saw 'DialogCodeHook:'"; "with invocation enabled the attributes are {'ran': ''}, expected the function to record label 'CheckBalanceStart'"; "after an unrecognised size the function saw [{'label': None, 'source': 'DialogCodeHook', 'size': None}, {'label': None, 'source': 'DialogCodeHook', 'size': None}]; expected a call carrying {'label': 'SizeNotCaught', 'source': 'DialogCodeHook', 'size': None}"; "after an uncapturable answer the hook log gained [{'label': None, 'source': 'DialogCodeHook', 'heard': 'gravel', 'hue': []}], expected one hueRetry invocation"; "the control turn shows no code hook run: {'hook_contexts': '[]', 'hook_label': 'None'}".

Cause 3 — "for RecognizeText the hook saw {'mode': 'Text', 'heard': 'check my balance', 'reply': 'text/plain;charset=utf-8', 'source': 'FulfillmentCodeHook'}, expected inputMode Text and the typed text" — the only diverging member is responseContentType: 'text/plain;charset=utf-8' served where 'text/plain; charset=utf-8' is due.

Cause 4 — "for '3:30 pm' the hook received interpretedValue '3:30 pm', expected '15:30'; the whole value was {'originalValue': '3:30 pm', 'interpretedValue': '3:30 pm', 'resolvedValues': None}"; "an unambiguous '10 AM' reached the hook as {'interpretedValue': '10 AM', 'originalValue': '10 AM'}; expected interpretedValue '10:00'".

Cause 5 — "on the second turn the hook received slots {'Cups': {'shape': 'Scalar', 'value': {'interpretedValue': '3', 'originalValue': '3'}}, 'Size': {...}}, expected Cups {'shape': 'Scalar', 'value': {'originalValue': '3', 'interpretedValue': '3', 'resolvedValues': ['3']}}".

Cause 6 — "botocore.errorfactory.DependencyFailedException: An error occurred (DependencyFailedException) when calling the RecognizeText operation: The Lambda function arn:aws:lambda:us-west-2:000000000000:function:sim2real-xsvc-hook-4b9f8b5e4ac9 ended its run in an error." The handler's only lookup on that path is the activeContexts entry the previous hook returned, i.e. that entry is absent from the event.

Cause 7 — "the client got attributes {'issued': '3b71921dae27t', 'extra': '1', 'ticket': 't72ead12917b3'}, expected only the hook's replacement {'issued': '3b71921dae27t'}"; "a hook reply carrying attributes returned {'bed': 'b0cab4981c2d1', 'pot': 'p4fbc90603649', 'rotated': '94630609cbf4p1d2c1894bac0b'}, expected the hook's {'rotated': '94630609cbf4p1d2c1894bac0b'}".

Cause 8 — "AssertionError: the conversation text log was still [] when the wait ran out".

## Steps to Reproduce
Common setup: a Lambda function plus execution role; a Lex V2 bot with an en_US locale, intents with sample utterances and slots, BuildBotLocale, CreateBotVersion, and a bot alias whose botAliasLocaleSettings['en_US'].codeHookSpecification.lambdaCodeHook names the function; enable the relevant dialog/fulfillment code hooks and grant lex.amazonaws.com lambda:InvokeFunction. Drive turns with lexv2-runtime RecognizeText.

Cause 1: have the handler echo json.dumps(event.get('transcriptions')) into a session attribute and call RecognizeText with a matching utterance — observe None/absent instead of one entry with the typed text, full confidence and resolvedSlots.

Cause 2: configure codeHook.invocationLabel on the intent's initialResponseSetting and on a slot's slotCaptureSetting; have the handler append event['invocationSource'] + ':' + (event.get('invocationLabel') or '') to a session attribute and drive the dialog — observe every entry ending in ':'.

Cause 3: have the handler echo str(event.get('responseContentType')) and call RecognizeText — compare with 'text/plain; charset=utf-8'.

Causes 4 and 5: declare slots of built-in types AMAZON.Time and AMAZON.Number, utter "3:30 pm" / "10 AM" and "3", and echo the event's slots — observe raw utterances in interpretedValue and resolvedValues null/absent.

Cause 6: intent A's hook returns sessionState.activeContexts [{'name': 'returnOpen', 'contextAttributes': {'ref': <id>}, 'timeToLive': {'timeToLiveInSeconds': 300, 'turnsToLive': 5}}]; then utter intent B whose hook reads event['sessionState']['activeContexts'] — observe the 424 "ended its run in an error" and activeContexts [] on every turn.

Cause 7: call RecognizeText with sessionState.sessionAttributes {'ticket': T, 'extra': '1'} and have the hook return only {'issued': <id>} — observe the merged map in the response and in GetSession.

Cause 8: set the locale's conversationLogSettings.textLogSettings to an existing CloudWatch Logs group, mark a slot obfuscated, run a turn, then DescribeLogStreams/GetLogEvents on that group — observe no stream and no events.
