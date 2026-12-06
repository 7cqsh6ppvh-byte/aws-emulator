Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models.inactive-fulfillment-code-hook-does-not-invoke-the-function-until-made-active
Issue-Key: lambda__lexv2-models.inactive-fulfillment-code-hook-does-not-invoke-the-function-until-made-active|run#13|AssertionError|assert said == [], (
Issue-Commit: c418c9ef1570e7b5d9be3a3b437310dda44a9dd7

# lambda__lexv2-models: an inactive fulfillment code hook still plays its postFulfillmentStatusSpecification successResponse, so the turn answers a message AWS never sends

> _Note: this issue was identified against the code base at commit `c418c9ef1570e7b5d9be3a3b437310dda44a9dd7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
1 net-new root cause on the Lex V2 fulfillment code-hook path, grounded in one failing behavioral check.

Cause 1 of 1: an intent whose fulfillmentCodeHook is enabled=true but active=false correctly does not run the Lambda, but the emulator still plays the step's configured postFulfillmentStatusSpecification.successResponse message on the turn.

AWS:      Smithy (com.amazonaws.lexmodelsv2) FulfillmentCodeHookSettings: member `active` (BoxedBoolean) is documented "Determines whether the fulfillment code hook is used. When active is false, the code hook doesn't run."; member `postFulfillmentStatusSpecification` (PostFulfillmentStatusSpecification) is documented "Provides settings for messages sent to the user for after the Lambda fulfillment function completes." Because an inactive hook never runs, no Lambda fulfillment function completes, so no branch of postFulfillmentStatusSpecification is selected and no message from it is played. Recorded behavior: the RecognizeText turn for such an intent comes back with sessionState.intent.state = "ReadyForFulfillment", no session attribute written by the function, and an EMPTY `messages` list. Flipping `active` to true (and rebuilding the locale) makes the same utterance run the function, which then reaches intent.state "Fulfilled" and answers the function's own message.

Emulator: the inactive turn does reach "ReadyForFulfillment" and does not run the function (no function-written session attribute appears), but the reply carries one message — the value configured in that intent's postFulfillmentStatusSpecification.successResponse message group. The check reports: `AssertionError: the inactive turn answered ['We have your request.'], expected no message`. The quoted string is NOT fixed AWS text: it is whatever plainTextMessage value the request configured in postFulfillmentStatusSpecification.successResponse (the check's value happens to be "We have your request."); the defect is that ANY message from that specification is emitted when the hook was inactive.

Why:      a client relying on AWS's behavior reads `messages` to decide what to say to the user. An author marks a fulfillment hook inactive precisely to stage it without affecting live conversations; AWS leaves the intent ReadyForFulfillment and silent so the caller (or a later active hook) owns the reply. The emulator announces success to the user for work that never happened, so a bot under test appears to have fulfilled the intent, and the staged/active distinction — the whole point of the `active` flag — is unobservable on the data plane.

Fix:      the lexv2-runtime dialog engine's fulfillment stage: when the resolved intent's fulfillmentCodeHook has active=false (or enabled=false), skip BOTH the Lambda invocation and the evaluation of postFulfillmentStatusSpecification, and return the turn with intent.state ReadyForFulfillment and no messages. Only a completed fulfillment Lambda run may select a success/failure/timeout branch of that specification.

Traces:   lambda__lexv2-models.inactive-fulfillment-code-hook-does-not-invoke-the-function-until-made-active.

Related, does not cover this: the open 20261204T011732Z-lambda-lexv2-models-2-net-new-causes-in.md covers the opposite direction on the DIALOG hook (a delegating dialog hook that ran produces NO messages, so postCodeHookSpecification is ignored). This cause is the fulfillment hook's postFulfillmentStatusSpecification being applied when the hook did NOT run, and that issue does not carry this check id. The open 20261202T030634Z-lambda-lexv2-models-10-net-new-causes-in.md does not carry it either; this check is marked owned by no open issue in this replay.

## Evidence
Failing check: lambda__lexv2-models.inactive-fulfillment-code-hook-does-not-invoke-the-function-until-made-active [mismatch]

check_lambda__lexv2_models_inactive_fulfillment_code_hook_does_not_invoke_the_function_until_made_active.py, line 244:
    assert said == [], (
        f"the inactive turn answered {said!r}, expected no message"
    )
  AssertionError: the inactive turn answered ['We have your request.'], expected no message

Expected (AWS): for the intent whose fulfillmentCodeHook is {enabled: true, active: false}, RecognizeText returns sessionState.intent.state == "ReadyForFulfillment", sessionState.sessionAttributes WITHOUT the attribute the Lambda writes, and messages == [].
Actual (emulator): intent.state == "ReadyForFulfillment" and the Lambda-written attribute is absent (both asserted earlier in the check and both passed), but messages == [<the postFulfillmentStatusSpecification.successResponse message configured for that intent>].

The earlier control assertions in the same check pass, which isolates the cause: DescribeIntent reads back fulfillmentCodeHook enabled/active as True/False, and the sibling intent with active=true does run the function (intent.state "Fulfilled", the function's own message returned). After UpdateIntent flips the idle intent's hook to active=true and the locale is rebuilt, the check's final assertions are never reached because the run already failed at line 244.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a python3.13 Lambda whose handler returns a Lex V2 Close reply with its own message and marks the session (e.g. sessionAttributes["ranFor"]).
2. Create a Lex V2 bot with a role assumable by lexv2.amazonaws.com, a DRAFT en_US bot locale, and two intents, each with sample utterances and fulfillmentCodeHook = {enabled: true, active: <flag>, postFulfillmentStatusSpecification: {successResponse: one plainTextMessage}} — one intent with active=true, one with active=false.
3. BuildBotLocale and wait for botLocaleStatus Built. On the DRAFT test alias, AddPermission on the function for lexv2.amazonaws.com with the bot-alias SourceArn, then UpdateBotAlias with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook naming the function (codeHookInterfaceVersion 1.0); wait for botAliasStatus Available.
4. RecognizeText in a fresh session with an utterance for the active intent: it ends Fulfilled with the function's own message (control — this works).
5. RecognizeText in a fresh session with an utterance for the INACTIVE intent and read the reply: sessionState.intent.state is ReadyForFulfillment and no function-written attribute is present, but `messages` carries the intent's configured postFulfillmentStatusSpecification.successResponse message. AWS returns messages == [].

Then re-replay the check id in trace_ids.
