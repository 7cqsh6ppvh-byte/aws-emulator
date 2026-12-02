Issue-Severity: HIGH
Issue-Commit: 9e23bd1fdfe3ee2cd80684a875e1a5664ccce873

# lambda__lexv2-models__lexv2-runtime: 8 net-new causes in the code-hook event and session state — no transcriptions, no invocationLabel, no activeContexts carried forward, un-interpreted built-in slot values, missing resolvedValues, a merged (not replaced) sessionAttributes set, a mis-spelled responseContentType, and no conversation text log

> _Note: this issue was identified against the code base at commit `9e23bd1fdfe3ee2cd80684a875e1a5664ccce873`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
The Lambda code hook is invoked, but the event Lex hands it is missing whole members and carries un-interpreted values, and what the hook writes back is merged rather than replaced. The Lex V2 code-hook event is not a Smithy shape, so the event members below are recorded behavior only (AWS reference: the Lex V2 'Interpreting the input event format' / 'lambda-input-response-format' documentation); everything stated about SessionState/Slot/Value is from the lexv2-runtime Smithy model. Eight independent causes; all eight must be closed before this issue is submitted.

Cause 1 of 8: the code-hook event carries no transcriptions.
AWS: recorded behavior — every code-hook event carries a `transcriptions` list; for a typed RecognizeText turn it holds exactly one entry whose `transcription` is the text the caller sent, whose `transcriptionConfidence` is full (1.0) and whose `resolvedSlots` hold the slots inferred from that transcription.
Emulator: the event has no transcriptions member at all — the hook reads None/[] (one check records hook_has_field 'no').
Why: a hook that ranks or audits alternative transcriptions (the standard way to second-guess ASR/NLU) gets nothing to read and either crashes on the missing key or silently takes a wrong branch.
Fix: the code-hook event builder in the lexv2-runtime dialog engine behind RecognizeText/RecognizeUtterance must populate transcriptions (one full-confidence entry with resolvedSlots for a text turn, the ranked list for a speech turn).
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-event-carries-ranked-transcriptions-with-inferred-slots, lambda__lexv2-models__lexv2-runtime.dialog-code-hook-event-carries-transcriptions-with-resolved-slots, lambda__lexv2-models__lexv2-runtime.text-turn-hands-code-hook-one-full-confidence-transcription.

Cause 2 of 8: invocationLabel is never set on the event.
AWS: recorded behavior — when a dialog code hook is configured on a labelled step (lexv2-models initialResponseSetting / slotCaptureSetting / intentConfirmationSetting codeHook.invocationLabel), the event Lex sends for that step carries `invocationLabel` with exactly that label; the unlabelled passes (the user's answer to a prompt, and the fulfillment pass) carry no label.
Emulator: `invocationLabel` is absent on every invocation, so a hook that routes on it sees None for every step — replay sees 'DialogCodeHook:' where 'DialogCodeHook:opening' is due, {'ran': ''} where the label 'CheckBalanceStart' is due, label None where 'SizeNotCaught'/'hueRetry'/'routeRead' are due.
Why: the label is the only thing that tells a single hook function WHICH configured step it is serving; without it every step collapses into one indistinguishable call and the function cannot branch, so labelled validation/retry logic never runs.
Fix: the code-hook event builder must carry the invocationLabel of the step that triggered the invocation (and omit it on the unlabelled passes).
Traces: check ids lambda__lexv2-models__lexv2-runtime.code-hook-runs-at-each-configured-dialog-step-and-at-fulfillment, lambda__lexv2-models__lexv2-runtime.disabled-code-hook-invocation-takes-the-success-path-without-the-function, lambda__lexv2-models__lexv2-runtime.slot-retry-invokes-elicitation-code-hook-with-its-label, lambda__lexv2-models__lexv2-runtime.slot-elicitation-code-hook-enabled-runs-lambda-on-uncaptured-answer, lambda__lexv2-models__lexv2-runtime.fulfilled-intent-output-context-reaches-next-code-hook-event.

Cause 3 of 8: the event's responseContentType is spelled without the space AWS uses.
AWS: recorded behavior — for a text turn the event's `responseContentType` is 'text/plain; charset=utf-8' (space after the semicolon), the same spelling the response's contentType carries.
Emulator: the event carries 'text/plain;charset=utf-8'.
Why: a hook that compares responseContentType to the documented literal (to decide whether to build SSML or plain text) takes the wrong branch on a byte-for-byte comparison.
Fix: the code-hook event builder must emit the canonical media-type spelling with the space.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-event-input-mode-follows-how-the-utterance-arrived.

Cause 4 of 8: a built-in AMAZON.Time slot value is never interpreted.
AWS: recorded behavior — for a built-in time slot type Lex fills Value.originalValue with the user's words and Value.interpretedValue with the normalized time (ISO-8601 'HH:MM', e.g. '15:30' for '3:30 pm' and '10:00' for '10 AM'), and lists the candidate resolutions in resolvedValues. The Smithy Value shape states the contract: interpretedValue is required and 'the value that Amazon Lex V2 determines for the slot', resolvedValues is 'a list of values that Amazon Lex V2 determines are possible resolutions ... the first value matches the interpretedValue'.
Emulator: interpretedValue is a copy of the raw utterance ('3:30 pm', '10 AM') and resolvedValues is null.
Why: every consumer of a time slot (a booking hook, a scheduler) reads interpretedValue precisely because it is normalized; it now gets free text it must re-parse, and loses the ambiguity candidates altogether.
Fix: the slot-resolution stage of the lexv2-runtime dialog engine must resolve built-in slot types (AMAZON.Time here) into interpretedValue/resolvedValues instead of echoing the utterance.
Traces: check ids lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value, lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values.

Cause 5 of 8: resolvedValues is omitted from a slot value Lex itself filled.
AWS: Smithy Value.resolvedValues — 'a list of values that Amazon Lex V2 determines are possible resolutions for the user input. The first value matches the interpretedValue.' Recorded behavior: a slot Lex fills carries resolvedValues holding at least the interpreted value (e.g. {'originalValue': '3', 'interpretedValue': '3', 'resolvedValues': ['3']}), both in the code-hook event and in the turn's sessionState.
Emulator: the member is omitted for such a slot — the hook receives {'shape': 'Scalar', 'value': {'interpretedValue': '3', 'originalValue': '3'}}.
Why: a hook that validates against resolvedValues (the documented way to see what the slot type actually matched) sees an absent list and treats a resolved slot as unresolved.
Fix: the slot serializer used for both the code-hook event and the turn's sessionState must always populate Value.resolvedValues, interpreted value first.
Traces: check id lambda__lexv2-models__lexv2-runtime.dialog-hook-event-nests-resolved-values-under-the-slot.

Cause 6 of 8: active contexts a hook returns are not carried into the next turn or its hook event.
AWS: Smithy SessionState.activeContexts (list, 0..20) of ActiveContext{name, timeToLive{timeToLiveInSeconds, turnsToLive}, contextAttributes}. A hook that returns activeContexts activates them for the session; while they live they are reported on each turn's sessionState AND handed to the next turn's code-hook event, with their contextAttributes intact, until turnsToLive/timeToLiveInSeconds expires.
Emulator: the next turn's event carries no such context, so the customer's hook (which reads ctxs['returnOpen']['contextAttributes']['ref']) raises, and the turn is answered 424 DependencyFailedException 'The Lambda function <functionArn> ended its run in an error.' — i.e. the emulator turns its own dropped state into a hook failure.
Why: context-passing is how a multi-intent conversation hands data forward; dropping it makes every follow-up hook fail and produces a 424 whose cause is invisible to the client.
Fix: the session store plus the code-hook event builder — persist the activeContexts a hook reply returns (with their TTL budgets, decrementing turnsToLive) and include them in the next turn's event and sessionState. Note: the open issue 20261127T103301Z-lambda-lexv2-models-lexv2-runtime-4-net-new.md Cause 4 covers using activeContexts to GATE intent matching; this cause is that they are not persisted/handed back at all, and the check below now fails on a different key (a 424 from the hook).
Traces: check id lambda__lexv2-models__lexv2-runtime.context-gated-intent-rejected-until-hook-activates-context.

Cause 7 of 8: the hook's sessionAttributes are merged into the stored set instead of replacing it.
AWS: recorded behavior — sessionState.sessionAttributes returned by a code hook IS the session's new attribute map: keys the caller sent that the hook does not return are dropped, in the turn's response and in the following GetSession.
Emulator: the hook's map is merged over the stored one, so dropped keys survive — the client gets {'issued': ..., 'ticket': ..., 'extra': '1'} where only {'issued': ...} is due, and {'pot': ..., 'rotated': ..., 'bed': ...} where only {'rotated': ...} is due.
Why: a hook that clears or rotates session state (a checkout that must forget a ticket, a reset step) cannot: stale attributes keep leaking into later turns and into whatever the client stores from them.
Fix: the sessionAttributes merge step in the code-hook reply application — replace the stored map with the hook's map wholesale.
Traces: check ids lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set, lambda__lexv2-models__lexv2-runtime.hook-reply-without-session-attributes-returns-the-stored-ones.

Cause 8 of 8: nothing is ever written to the locale's conversation text log.
AWS: recorded behavior — with the bot locale's conversationLogSettings.textLogSettings enabled against a CloudWatch Logs group, every turn appends a conversation log event to that group, and a slot marked obfuscated appears masked in that log while the code-hook event receives the value in clear.
Emulator: the configured log group stays empty for the whole budget (replay: 'the conversation text log was still [] when the wait ran out'), so neither the log nor the obfuscation rule can be observed.
Why: conversation logs are the audit trail for a bot; a client that depends on them (compliance review, masking of sensitive slots) gets no records at all, and cannot verify that an obfuscated slot is masked.
Fix: the lexv2-runtime turn path must emit the conversation log event to the locale's configured textLogSettings destination, applying the slot obfuscation rule to the logged copy only.
Traces: check id lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it.

## Evidence
Cause 1 — "AssertionError: typed text reached the hook with transcriptions None, expected exactly one"; "AssertionError: the dialog hook was handed transcriptions None, expected a non-empty list"; "AssertionError: the code hook event carried no transcriptions field: {'hook_transcriptions': '[]', 'hook_source': 'DialogCodeHook', 'hook_input_mode': 'Text', 'hook_has_field': 'no'}".

Cause 2 — "AssertionError: after the opening turn the hook saw 'DialogCodeHook:'" (expected 'DialogCodeHook:opening'); "with invocation enabled the attributes are {'ran': ''}, expected the function to record label 'CheckBalanceStart'"; "after an unrecognised size the function saw [{'label': None, 'source': 'DialogCodeHook', 'size': None}, ...]; expected a call carrying {'label': 'SizeNotCaught', ...}"; "after an uncapturable answer the hook log gained [{'label': None, 'source': 'DialogCodeHook', 'heard': 'gravel', 'hue': []}], expected one hueRetry invocation"; "the control turn shows no code hook run: {'hook_label': 'None', 'hook_contexts': '[]'}" (the hook ran and wrote the attributes, but invocationLabel was None where 'routeRead' is due).

Cause 3 — "for RecognizeText the hook saw {'source': 'FulfillmentCodeHook', 'mode': 'Text', 'heard': 'check my balance', 'reply': 'text/plain;charset=utf-8'}, expected inputMode Text and the typed text" — the only diverging member is reply/responseContentType: expected 'text/plain; charset=utf-8', got 'text/plain;charset=utf-8'.

Cause 4 — "for '3:30 pm' the hook received interpretedValue '3:30 pm', expected '15:30'; the whole value was {'originalValue': '3:30 pm', 'interpretedValue': '3:30 pm', 'resolvedValues': None}"; "an unambiguous '10 AM' reached the hook as {'interpretedValue': '10 AM', 'originalValue': '10 AM'}; expected interpretedValue '10:00'".

Cause 5 — "on the second turn the hook received slots {'Cups': {'shape': 'Scalar', 'value': {'interpretedValue': '3', 'originalValue': '3'}}, ...}, expected Cups {'shape': 'Scalar', 'value': {'originalValue': '3', 'interpretedValue': '3', 'resolvedValues': ['3']}}".

Cause 6 — the second intent's hook, reading the context the first turn's hook returned, fails: "botocore.errorfactory.DependencyFailedException: An error occurred (DependencyFailedException) when calling the RecognizeText operation: The Lambda function arn:aws:lambda:...:function:sim2real-xsvc-hook-... ended its run in an error." The handler's only lookup on that path is ctxs['returnOpen']['contextAttributes']['ref'], i.e. the activeContexts entry the previous hook returned is absent from the event.

Cause 7 — "the client got attributes {'issued': '36d62273b2d3t', 'ticket': 't3d2b37226d63', 'extra': '1'}, expected only the hook's replacement {'issued': '36d62273b2d3t'}"; "a hook reply carrying attributes returned {'pot': 'p3167008e8343', 'rotated': '3438e8007613pe2574748a3ebb', 'bed': 'bbe3a8474752e'}, expected the hook's {'rotated': '3438e8007613pe2574748a3ebb'}".

Cause 8 — "AssertionError: the conversation text log was still [] when the wait ran out".

## Steps to Reproduce
Common setup: Lambda function + execution role; Lex V2 bot with an en_US locale, intents with sample utterances and slots, built locale, version and alias with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook naming the function; enable the relevant dialog/fulfillment code hooks.

Cause 1: have the handler echo json.dumps(event.get('transcriptions')) into a sessionAttribute and call RecognizeText with a matching utterance — observe None/absent instead of one entry with the typed text, full confidence and resolvedSlots.

Cause 2: configure invocationLabels on the intent's initialResponseSetting and on a slot's slotCaptureSetting (e.g. 'opening', 'zoneRetry', 'zoneCaptured'), have the handler append event['invocationSource'] + ':' + (event.get('invocationLabel') or '') to a sessionAttribute, and drive the dialog — observe every entry ending in ':'.

Cause 3: have the handler echo str(event.get('responseContentType')) and call RecognizeText — compare to 'text/plain; charset=utf-8'.

Causes 4 and 5: declare a slot of built-in type AMAZON.Time and one of AMAZON.Number, utter '3:30 pm' / '10 AM' and '3', and echo the event's slots — observe raw utterances in interpretedValue, resolvedValues null/absent.

Cause 6: intent A's hook returns sessionState.activeContexts [{'name':'returnOpen','contextAttributes':{'ref': ...},'timeToLive':{'timeToLiveInSeconds':300,'turnsToLive':5}}]; then utter intent B whose hook reads event['sessionState']['activeContexts'] — observe the 424 'ended its run in an error' and activeContexts [] on every turn.

Cause 7: send RecognizeText with sessionState.sessionAttributes {'ticket': T, 'extra': '1'} and have the hook return only {'issued': ...} — observe the merged map on the response and on GetSession.

Cause 8: set the bot locale's conversationLogSettings.textLogSettings to an existing CloudWatch Logs group, mark a slot obfuscated, run a turn, then DescribeLogStreams/GetLogEvents on that group — observe no log stream or events at all.
