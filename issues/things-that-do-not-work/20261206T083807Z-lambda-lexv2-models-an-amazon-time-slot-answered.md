Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code
Issue-Key: lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code|run#15|AssertionError|assert state == "Fulfilled", f"the morning answer left the intent {state!r}, not Fulfilled"
Issue-Commit: 4244e46840969813395df9c98c44f62e48170853

# lambda__lexv2-models: an AMAZON.Time slot answered with a part of day is never interpreted, so the intent stays InProgress and fulfillment never runs

> _Note: this issue was identified against the code base at commit `4244e46840969813395df9c98c44f62e48170853`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
Cause 1 of 1: an AMAZON.Time slot answered with a part-of-day word is not resolved into a slot value, so the dialog never advances to fulfillment.
AWS: Smithy (lexv2-runtime): Slot.value targets Value, whose interpretedValue is required and whose resolvedValues is "A list of values that Amazon Lex V2 determines are possible resolutions for the user input. The first value matches the interpretedValue." For a built-in AMAZON.Time slot, an answer naming a part of day ("morning") is interpreted as a time-range code rather than a clock time; Lex fills the slot, runs the configured fulfillment code hook, and RecognizeText answers with sessionState.intent.state = "Fulfilled".
Emulator: after the part-of-day answer the turn comes back with sessionState.intent.state = "InProgress" — the slot is not filled, so the intent never reaches fulfillment and the fulfillment hook never runs.
Why: a client that models a conversation on a built-in AMAZON.Time slot gets a dialog that loops on the same slot forever; the Lambda fulfillment hook is never invoked, so nothing downstream of the intent happens.
Fix: lexv2-runtime's dialog manager — built-in AMAZON.Time slot interpretation (part-of-day answers), and the intent-state transition to Fulfilled it gates.
Traces: lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code. The open lexv2 issues (e.g. 20261202T030634Z-lambda-lexv2-models-10-net-new-causes-in.md and 20261204T011732Z-lambda-lexv2-models-2-net-new-causes-in.md) own other checks in this group but do not carry this one's replay key.

## Evidence
Expected: after answering the AMAZON.Time slot with "morning", sessionState.intent.state == "Fulfilled" and the fulfillment hook has stored the slot value object Lex handed it.
Actual: "AssertionError: the morning answer left the intent 'InProgress', not Fulfilled".

## Steps to Reproduce
1. Build and boot the emulator and replay the behavioral suite.
2. Create a lexv2 bot with locale en_US and an intent BookDelivery whose slot deliveryTime uses the built-in AMAZON.Time type, with a Lambda fulfillment code hook attached; build the locale and alias.
3. RecognizeText with an opening utterance, then answer the slot elicitation with "morning".
4. Read sessionState.intent.state from the answer.
5. Re-replay lambda__lexv2-models.time-slot-morning-reaches-hook-as-time-range-code to confirm.
