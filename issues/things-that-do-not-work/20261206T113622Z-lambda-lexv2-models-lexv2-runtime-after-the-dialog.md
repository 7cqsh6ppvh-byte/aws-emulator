Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function
Issue-Key: lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function|run#8|AssertionError|assert json.loads(second["sessionAttributes"]["log"]) == [
Issue-Commit: c418c9ef1570e7b5d9be3a3b437310dda44a9dd7

# lambda__lexv2-models__lexv2-runtime: after the dialog code hook elicits a slot itself, the next invocation still proposes Lex's own slot order and fulfillment never runs

> _Note: this issue was identified against the code base at commit `c418c9ef1570e7b5d9be3a3b437310dda44a9dd7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
1 net-new root cause in the Lex V2 dialog engine's hand-back after a hook-driven slot elicitation, grounded in one failing behavioral check.

Cause 1 of 1: when the dialog code hook itself returned dialogAction ElicitSlot for a slot, and the user then fills that slot, AWS re-invokes the DIALOG hook with NO proposedNextState (Lex has no next step of its own to propose — it handed the turn back to the function), and a Delegate reply from that invocation then advances the intent to fulfillment, invoking the FULFILLMENT hook. The emulator instead resumes its own slotPriorities order: the second dialog invocation carries proposedNextState.dialogAction = ElicitSlot for the higher-priority slot the hook had skipped, and the fulfillment code hook is never invoked at all.

AWS:      Smithy (com.amazonaws.lexmodelsv2): the authoring surface is modelled — Intent carries dialogCodeHook (DialogCodeHookSettings, "Enables the dialog code hook so that it processes user requests"), fulfillmentCodeHook (FulfillmentCodeHookSettings) and slotPriorities; Slot carries valueElicitationSetting.slotConstraint Required. The code-hook event and reply are NOT Smithy shapes, so the event members are recorded behavior only (AWS reference: Lex V2 'Interpreting the input event format' / 'lambda-response-format'). Recorded behavior: `invocationSource` is "DialogCodeHook" or "FulfillmentCodeHook"; `proposedNextState.dialogAction` is present only when Lex has itself chosen the next step, and is ABSENT on the invocation that follows a slot the HOOK elicited; a Delegate reply with no proposed step and all hook-required slots satisfied moves the intent to fulfillment, so the function is invoked once more with invocationSource "FulfillmentCodeHook". The control twin in the same check confirms the other half of the contract: when LEX elicits a slot itself, the following dialog invocation DOES carry proposedNextState.dialogAction ElicitSlot for the next slot in slotPriorities.

Emulator: for the steered session the hook's per-invocation log over the two turns is
  ["DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|ElicitSlot:Speed"]
where each entry is "<invocationSource>|<filled slots>|<proposed type:slotToElicit, or '-' when absent>". Two divergences in one cause: (a) the second dialog invocation carries proposedNextState.dialogAction ElicitSlot for the skipped higher-priority slot instead of no proposed next step, and (b) there is no third entry — the FulfillmentCodeHook invocation never happens, so the intent is never fulfilled. AWS's log for the same two turns is
  ["DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|-", "FulfillmentCodeHook|Wrap|-"].
The slot names (Speed, Wrap) and the intent name are this bot's configuration, not fixed text; the requirement is the shape of the sequence: no proposed next step on the hand-back invocation, then a fulfillment invocation.

Why:      proposedNextState is the only thing that tells a hook function whether Lex has a step in mind or has handed control back, and a hook that elicits a slot out of slotPriorities order relies on Lex NOT reverting to that order once the slot is captured. With Lex re-proposing the skipped slot, a function that branches on proposedNextState re-elicits a slot the author deliberately steered around, and because the engine never reaches fulfillment the intent never leaves InProgress — a hook-steered dialog can never complete, and GetSession never reports the intent Fulfilled with only the hook-elicited slot filled.

Fix:      the lexv2-runtime dialog engine's next-step computation and the code-hook event builder: record that the previous turn's ElicitSlot came from the hook's reply rather than from Lex's own slot ordering, omit proposedNextState on the invocation that follows it, and on a Delegate reply with no proposed step treat the intent's hook-required slots as satisfied so the turn advances to the fulfillment code hook (invocationSource "FulfillmentCodeHook") and the intent reaches Fulfilled with the un-elicited slot left null.

Traces:   lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function.

Related, does not cover this: the open 20261204T011732Z-lambda-lexv2-models-lexv2-runtime-6-net-new-9124b5.md and 20261202T030634Z-lambda-lexv2-models-lexv2-runtime-8-net-new-5958f4.md describe other code-hook event gaps on this heading (transcriptions/resolvedContext, invocationLabel, malformed replies) and neither carries this check id; this check is marked owned by no open issue in this replay.

## Evidence
Failing check: lambda__lexv2-models__lexv2-runtime.code-hook-elicited-slot-hands-the-next-step-back-to-the-function [mismatch]

check_lambda__lexv2_models__lexv2_runtime_code_hook_elicited_slot_hands_the_next_step_back_to_the_function.py, line 220:
    assert json.loads(second["sessionAttributes"]["log"]) == [
        "DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|-",
        "FulfillmentCodeHook|Wrap|-"]
  AssertionError: the hook events logged '["DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|ElicitSlot:Speed"]', expected a dialog invocation with Wrap captured and no proposed next step, then fulfillment

Log entry format, written by the check's own handler: "<invocationSource>|<comma-joined filled slot names>|<proposedNextState.dialogAction type[:slotToElicit], or '-' if absent>".

Expected (AWS), after turn 1 ("ship a parcel" with requestAttributes steer=1, hook replies ElicitSlot Wrap) and turn 2 ("envelope", hook replies Delegate):
  ["DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|-", "FulfillmentCodeHook|Wrap|-"]
Actual (emulator):
  ["DialogCodeHook||ElicitSlot:Speed", "DialogCodeHook|Wrap|ElicitSlot:Speed"]

So: (a) the hand-back invocation carries proposedNextState.dialogAction ElicitSlot for the skipped higher-priority slot instead of carrying no proposedNextState, and (b) the FulfillmentCodeHook invocation is absent.

The assertion immediately before it passes, isolating the cause: turn 1's reply is sessionState.dialogAction == {"type": "ElicitSlot", "slotToElicit": "Wrap"} and the first log entry is exactly "DialogCodeHook||ElicitSlot:Speed" — the hook's own ElicitSlot IS honoured over the higher-priority slot, and the FIRST invocation's proposedNextState is correct. The run fails at line 220, so the check's later assertions (GetSession reading the intent Fulfilled with Wrap=envelope and Speed never elicited, and the twin session where Lex elicits the slot itself) are not reached.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a Lambda whose handler, on every call, appends "<event['invocationSource']>|<filled slots>|<proposedNextState.dialogAction type[:slotToElicit] or '-'>" to a session attribute; replies dialogAction Delegate normally; replies dialogAction {type: ElicitSlot, slotToElicit: "Wrap"} when requestAttributes.steer is set and Wrap is not yet filled; and on invocationSource FulfillmentCodeHook sets intent.state Fulfilled with dialogAction Close.
2. Create a Lex V2 bot with a role assumable by lexv2.amazonaws.com and a DRAFT en_US bot locale (nluIntentConfidenceThreshold 0.40).
3. Create an intent with sample utterances and two Required slots over custom slot types — "Speed" at slotPriorities priority 1 and "Wrap" at priority 2 — and UpdateIntent with dialogCodeHook {enabled: true} and fulfillmentCodeHook {enabled: true}.
4. BuildBotLocale to Built. On the DRAFT test alias, AddPermission on the function for lexv2.amazonaws.com with the bot-alias SourceArn, then UpdateBotAlias with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook naming the function (codeHookInterfaceVersion 1.0); wait for botAliasStatus Available.
5. Turn 1: RecognizeText in a fresh session with the opening utterance and requestAttributes {"steer": "1"}. The reply's dialogAction is ElicitSlot "Wrap" and the log holds one entry with proposed ElicitSlot:Speed (this is correct).
6. Turn 2: RecognizeText in the SAME session with a value for Wrap. Read sessionState.sessionAttributes["log"]: the second entry carries proposed "ElicitSlot:Speed" instead of "-", and there is no third "FulfillmentCodeHook" entry. GetSession then shows the intent not Fulfilled.

Then re-replay the check id in trace_ids.
