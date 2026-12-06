Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value|run#16|AssertionError|assert sorted(unsure["resolvedValues"] or []) == ["10:00", "22:00"], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values|run#23|AssertionError|assert slot is not None, f"the hook received no {_SLOT} slot entry: {vague['slots']!r}"
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it|run#50|AssertionError|assert leaked == [".messages[].content"], (
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set|_turn#15|AssertionError|assert len(contents) == 1, f"the {op} turn returned {reply.get('messages')!r}, expected one"
Issue-Commit: 4244e46840969813395df9c98c44f62e48170853

# lambda__lexv2-models__lexv2-runtime: 3 net-new causes — AMAZON.Time slots reach the code hook with no resolutions (or no slot entry at all), an obfuscated slot's clear value never reaches the hook, and a hook reply that empties sessionAttributes loses its message

> _Note: this issue was identified against the code base at commit `4244e46840969813395df9c98c44f62e48170853`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
Three net-new root causes in the lexv2 runtime's Lambda code-hook path, none of them marked ALREADY FILED or OWNED by the replay report. A fixer must close all three before submitting. The many open lexv2 issues (20261202T014140Z-lambda-lexv2-models-lexv2-runtime-10-net-new.md, -6-net-new.md, -3-net-new.md and 20261204T011732Z-lambda-lexv2-models-lexv2-runtime-6-net-new-9124b5.md) own other checks in this group; none of them carries the replay keys below.

Cause 1 of 3: a built-in AMAZON.Time slot reaches the Lambda code hook with no resolutions, and in the ambiguous case with no Slot entry at all.
AWS: Smithy (lexv2-runtime): Slot.value -> Value{originalValue, interpretedValue (required), resolvedValues}; resolvedValues is "A list of values that Amazon Lex V2 determines are possible resolutions for the user input. The first value matches the interpretedValue." A clock time that is ambiguous between AM and PM resolves to both readings, so the code-hook event's slot carries resolvedValues with both values (e.g. the 10 and the 22 hour readings) and interpretedValue equal to the first. A slot the user has answered always arrives in the event as a Slot structure — never a null entry.
Emulator: for an ambiguous time the hook's event carries resolvedValues = None; in the second check the hook is handed {'<slotName>': None} — the answered slot has no Slot entry at all.
Why: a code hook that branches on resolvedValues to disambiguate (or that simply reads slot.value) sees nothing to work with and cannot confirm or re-elicit, so every time-based dialog built on the documented shape breaks.
Fix: lexv2-runtime's built-in AMAZON.Time resolution and the slot serialization into the Lambda code-hook event.
Traces: lambda__lexv2-models__lexv2-runtime.dialog-hook-event-carries-an-unambiguous-time-as-its-interpreted-value, lambda__lexv2-models__lexv2-runtime.dialog-hook-receives-ambiguous-time-as-resolved-values.

Cause 2 of 3: an obfuscated slot's value never reaches the code hook in clear.
AWS: recorded behavior only for the obfuscation rule as applied here: a slot configured with value obfuscation is masked in the bot's text logs, but the code-hook event carries the slot's value in CLEAR, so the only place the clear value appears in the turn is the reply text the hook itself wrote back (.messages[].content).
Emulator: no field of the turn carries the value — the check reports the set of text-log fields carrying it in clear as empty where exactly [".messages[].content"] was expected, i.e. the hook never received the clear value (or the message it wrote was dropped).
Why: a code hook that must act on an obfuscated value (validate a voucher, a code, an account number) receives nothing usable, while the masking guarantee cannot be observed either way.
Fix: the lexv2-runtime code-hook event builder's handling of obfuscated slots (clear value into the event, mask only in the logged transcript).
Traces: lambda__lexv2-models__lexv2-runtime.code-hook-receives-an-obfuscated-slot-value-in-clear-while-text-logs-mask-it.

Cause 3 of 3: a dialog code-hook reply that empties the stored session attributes loses its message.
AWS: recorded behavior only (Smithy: SessionState.sessionAttributes is a "Map of key/value pairs representing session-specific context information"). The hook's reply messages are played back in RecognizeText's messages list, and an ElicitSlot reply carrying one message answers with exactly one message regardless of how the reply treats sessionAttributes — replacing the stored set, omitting it, or emptying it.
Emulator: on the turn whose reply empties sessionAttributes, RecognizeText answers messages: [] — "the erase turn returned [], expected one".
Why: a client is shown no prompt at all for that turn, so the conversation stalls; the session-attribute replacement semantics and the reply's messages are coupled where AWS keeps them independent.
Fix: lexv2-runtime's handling of a code-hook reply whose sessionAttributes is an empty map — its messages must still be emitted.
Traces: lambda__lexv2-models__lexv2-runtime.dialog-hook-session-attributes-replace-the-stored-set.

## Evidence
Cause 1 — expected the hook's event slot to carry both resolutions for an ambiguous clock time, with interpretedValue the first; got "for '10 o'clock' the hook received resolvedValues None, expected both resolutions 10:00 and 22:00". Expected a Slot entry for the answered slot; got "the hook received no callTime slot entry: {'callTime': None}".

Cause 2 — expected the clear slot value to appear in exactly one turn field, .messages[].content (the text the hook wrote), with the text log masked; got "text-log fields [] carry the slot's value in clear, expected only the reply text the hook wrote".

Cause 3 — expected the turn whose hook reply empties sessionAttributes to answer with exactly one message; got "the erase turn returned [], expected one" (messages: []).

## Steps to Reproduce
1. Build and boot the emulator and replay the behavioral suite.
2. Cause 1: create an en_US bot with an intent whose slot uses the built-in AMAZON.Time type and a dialog code hook that copies the slot it was handed into a session attribute; answer the slot with an ambiguous clock time and read the slot's resolvedValues, then repeat with the second bot shape and read whether a Slot entry arrives at all.
3. Cause 2: create an en_US bot with a slot configured for value obfuscation and a fulfillment hook that echoes the slot value it received; RecognizeText with the value and inspect which fields of the turn (and of the text log) carry it in clear.
4. Cause 3: create an en_US bot with a dialog code hook that, driven by a request attribute, replaces / omits / empties sessionAttributes while always returning one message with an ElicitSlot dialogAction; run the turn that empties the attributes and count the messages in the answer.
5. Re-replay the check ids in trace_ids to confirm.
