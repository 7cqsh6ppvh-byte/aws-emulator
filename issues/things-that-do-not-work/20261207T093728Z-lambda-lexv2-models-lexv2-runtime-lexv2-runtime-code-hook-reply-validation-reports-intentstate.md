Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected
Issue-Key: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected|run#33|AssertionError|assert got == ("DependencyFailedException", _UNNAMED_SLOT), (
Issue-Commit: 002d9e06bd5d3c04f0ff4af238f7d89159a3c9f0

# lexv2-runtime code-hook reply validation reports IntentState instead of SlotToElicit for an ElicitSlot reply that names no slot (and requires IntentState AWS does not)

> _Note: this issue was identified against the code base at commit `002d9e06bd5d3c04f0ff4af238f7d89159a3c9f0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
One net-new root cause in the Lex V2 runtime's validation of a Lambda code-hook reply.

Cause 1 of 1: a dialog code-hook reply whose `sessionState.dialogAction` is `{"type": "ElicitSlot"}` with NO `slotToElicit`, carrying an intent that states only its `name`, is refused with the wrong missing-member in the message — and the rule that fires instead is one AWS does not apply at all.
Failing check id: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected

AWS: RecognizeText models DependencyFailedException (HTTP 424) for a code-hook reply Amazon Lex V2 cannot read into its response shape (Smithy: RecognizeText errors include DependencyFailedException, httpError 424; reference https://docs.aws.amazon.com/lexv2/latest/dg/lambda-response-format.html). Recorded behavior: for an ElicitSlot dialog action with no slotToElicit, Lex refuses the turn with code DependencyFailedException and the message
  "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SlotToElicit must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"
Fixed text of that message class: "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: ", then " must not be null when DialogActionType is ", then " at [Source: UNKNOWN; byte offset: #UNKNOWN]". Its variable parts are only the response member the reader found null (here SlotToElicit) and the dialog action type that required it (here ElicitSlot) — both read off the reply the function returned, not from any one run. The same recording shows that an ElicitSlot reply which DOES name slotToElicit while its intent carries only `name` (no `state`) is ACCEPTED and elicits the slot with the hook's own prompt, so AWS does not require IntentState for an ElicitSlot reply.

Emulator: the same reply is refused with DependencyFailedException — the status and code are right — but the message names the wrong member:
  "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: IntentState must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"
The reply-validation runs a "non-Delegate dialog action implies the intent must carry a state" check BEFORE the ElicitSlot/SlotToElicit check, so the stateless intent is reported first and the actually missing SlotToElicit is never reached. That earlier rule is itself not AWS's: it refuses every ElicitSlot reply whose intent omits `state`, which is the shape the recording's accepted (positive-control) reply has, so a well-formed ElicitSlot reply is also refused by it.

Why: a bot author debugging a code hook is told the wrong field is missing — they add an intent state and the turn is still refused, because the real defect (no slotToElicit) is never named. Worse, a correct ElicitSlot reply that omits the intent state, which AWS accepts and uses to elicit the slot, is turned into a 424 DependencyFailedException, so the dialog cannot proceed at all.

Fix: the code-hook reply validator for the shared recognition path — the required-member checks on a reply's sessionState in the lexv2-runtime state module that reads a reply before a turn applies it (reached from the RecognizeText and RecognizeUtterance handlers). Order the ElicitSlot member check ahead of the intent-state check, and drop the blanket requirement that a non-Delegate action's intent carry a state for the ElicitSlot case AWS accepts without one.

Traces: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected. Code citations: services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/state/code_hook_reply.rs lines 198-230 (the intent-state check at line 206 precedes the SlotToElicit check at lines 212-229) and the message template in `not_constructible`, lines 237-242; entered from services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/ops/recognize_text.rs lines 402-426 via `code_hook_failed` (lines 200-214). No open issue covers this: the open lexv2-runtime / lambda__lexv2-models__lexv2-runtime issues concern the code-hook EVENT contents, prompt placeholder resolution, requestAttributes echo, missing sessionState handling and the RecognizeUtterance speech payload encoding — none of them the reply's required-member refusal wording.

## Evidence
Check: lambda__lexv2-models__lexv2-runtime.elicit-slot-hook-reply-without-slot-to-elicit-is-rejected [mismatch]

Request: RecognizeText on a DRAFT test alias whose en_US locale runs a dialog code hook; requestAttributes {"form": "unnamed", ...}, so the hook returns sessionState.dialogAction = {"type": "ElicitSlot"} (no slotToElicit) with intent {"name": "ReserveCourt"} (no state).

Expected (AWS): error code DependencyFailedException (HTTP 424), message
  "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: SlotToElicit must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"

Actual (emulator): error code DependencyFailedException, message
  "Invalid Lambda Response: Received invalid response from Lambda: Cannot construct instance of `IntentResponse`, problem: IntentState must not be null when DialogActionType is ElicitSlot at [Source: UNKNOWN; byte offset: #UNKNOWN]"

Assertion raised: "an ElicitSlot reply naming no slot gave ('DependencyFailedException', '... IntentState must not be null when DialogActionType is ElicitSlot ...'), expected DependencyFailedException '... SlotToElicit must not be null when DialogActionType is ElicitSlot ...'"

Secondary consequence of the same rule, from the check's positive control (not reached because the first assertion failed): the identical reply WITH slotToElicit="sport" and still no intent state must succeed on AWS and elicit the slot with the hook's prompt; the emulator's intent-state rule (code_hook_reply.rs line 206) refuses that reply too.

## Steps to Reproduce
1. Create a Lambda function whose handler returns {"sessionState": {"dialogAction": {"type": "ElicitSlot"} (slotToElicit added only when requestAttributes["form"] != "unnamed"), "intent": {"name": <the event's intent name>}, "sessionAttributes": <echoed>}, "messages": [...]} — note the intent carries no "state".
2. Create a Lex V2 bot with an en_US locale, one intent (dialogCodeHook enabled) with one optional custom slot, and build the locale.
3. Point the bot's DRAFT test alias at the function via botAliasLocaleSettings.codeHookSpecification.lambdaCodeHook (codeHookInterfaceVersion "1.0") and wait for the alias to be Available.
4. Call RecognizeText on that alias with requestAttributes {"form": "unnamed"} and an utterance matching the intent.
   -> AWS: DependencyFailedException naming SlotToElicit as the null member.
   -> Emulator: DependencyFailedException naming IntentState instead.
5. Repeat with requestAttributes {"form": "named"} so the reply carries slotToElicit: AWS elicits the slot with the hook's prompt; the emulator refuses on the same spurious IntentState rule.
