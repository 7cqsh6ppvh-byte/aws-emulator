Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook
Issue-Key: lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response|run#12|AssertionError|assert _SUCCESS in msgs and _FAILURE not in msgs and _TIMEOUT not in msgs, (
Issue-Key: lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook|run#27|AssertionError|assert labels.count(_CAPTURED) == 1, (
Issue-Commit: e736a2c9b2bb0fd41fe4d92f2626f963b7a54749

# lambda__lexv2-models: 2 net-new causes in the Lex V2 dialog code-hook contract — a delegating hook reply never takes the configured success step, and the slot-capture step's invocationLabel is never delivered

> _Note: this issue was identified against the code base at commit `e736a2c9b2bb0fd41fe4d92f2626f963b7a54749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
2 net-new causes on the authored dialog code-hook path, each grounded in its own failing check. Both must be closed. The Lex V2 code-hook event and reply are not Smithy shapes, so the event members are recorded behavior only (AWS reference: Lex V2 'Interpreting the input event format'); everything about the authoring settings is from the lexmodelsv2 model.

Cause 1 of 2: a dialog code-hook reply that DELEGATES does not make Lex take the step's configured success path, so none of the configured success response is played.
AWS:      Smithy (com.amazonaws.lexmodelsv2): DialogCodeHookInvocationSetting carries required enableCodeHookInvocation and active plus a required postCodeHookSpecification (PostDialogCodeHookInvocationSpecification), which holds the success/failure/timeout responses and next steps. Recorded behavior: when the hook returns dialogAction Delegate (no explicit next step of its own), Lex applies postCodeHookSpecification — on a successful hook run it plays the successResponse's messages and takes successNextStep; the failure and timeout responses are NOT played.
Emulator: the turn after a delegating hook carries NO messages at all (replay: "a hook that delegated produced messages []"), so neither the success response nor any other configured branch is applied.
Why:      postCodeHookSpecification is how an author wires a hook's outcome into the conversation. With it ignored, a bot that validates in a hook and then relies on the configured success prompt says nothing to the user, and the dialog cannot advance — the author's success/failure branching is dead configuration.
Fix:      The lexv2-runtime dialog engine's post-code-hook stage: after a dialog code hook returns, evaluate the invoking step's postCodeHookSpecification and apply the matching success/failure/timeout response and next step.
Traces:   lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response.

Cause 2 of 2: the slot-capture code hook's invocationLabel is not delivered, and the capture pass reaches the hook with an empty label while the retry label is the only one that appears.
AWS:      Smithy (com.amazonaws.lexmodelsv2): SlotCaptureSetting carries codeHook ("Code hook called after Amazon Lex successfully captures a slot value") and elicitationCodeHook ("called when Amazon Lex doesn't capture a slot value"), each a DialogCodeHookInvocationSetting whose invocationLabel is "A label that indicates the dialog step from which the dialog code hook is happening" (@length 1..100, @pattern ^([0-9a-zA-Z][_-]?){1,100}$). Recorded behavior: the event for a labelled step carries invocationLabel with exactly that label — the capture pass carries the codeHook's label and the uncaptured pass carries the elicitationCodeHook's label, so a single function can tell the two apart.
Emulator: over the session the hook sees labels ['-', 'sizeRetry', '-'] where the captured answer must reach it exactly once as the capture label ('sizeCaptured' in this check's configuration): the capture invocations arrive with no label at all, and only the elicitation/retry label is ever set. ('-' is the check's stand-in for an absent label; 'sizeRetry'/'sizeCaptured' are this bot's configured label values filling the slot, not fixed text.)
Why:      invocationLabel is the only thing that tells one hook function which configured step it is serving. With the capture step unlabelled, a function cannot distinguish "I captured the slot, validate it" from "I did not capture it, re-elicit", so per-step validation never runs and the bot either re-prompts forever or accepts unvalidated values.
Fix:      The code-hook event builder in the lexv2-runtime dialog engine — carry the invocationLabel of the SlotCaptureSetting branch (codeHook vs elicitationCodeHook) that triggered the invocation, and omit it only on the genuinely unlabelled passes.
Traces:   lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook.

Related, does not cover these: the open 20261202T030634Z-lambda-lexv2-models-10-net-new-causes-in.md describes an invocationLabel gap on this heading, but it carries neither of the two check ids above and its invocationLabel cause is the label being absent on EVERY invocation, whereas the retry label is now delivered and only the capture branch is unlabelled. Neither of these two checks is marked owned by any open issue in this replay.

## Evidence
Cause 1 — lambda__lexv2-models.dialog-code-hook-outcome-selects-success-or-failure-response, check line 235:
  assert _SUCCESS in msgs and _FAILURE not in msgs and _TIMEOUT not in msgs
  AssertionError: a hook that delegated produced messages [], expected the success response
The turn carries an empty message list; the requirement is that the invoking step's postCodeHookSpecification.successResponse is played (and the failure/timeout responses are not).

Cause 2 — lambda__lexv2-models.uncaptured-slot-answer-invokes-elicitation-hook-not-capture-hook, check line 261:
  assert labels.count(_CAPTURED) == 1
  AssertionError: the captured answer reached the hook with labels ['-', 'sizeRetry', '-'], expected 'sizeCaptured' once
The elicitation label is set ('sizeRetry'), the capture-branch invocations carry no label. 'sizeCaptured'/'sizeRetry' are the labels this bot configures on SlotCaptureSetting.codeHook / .elicitationCodeHook; the requirement is that each branch's own configured label is delivered, whatever its value.

## Steps to Reproduce
Common setup: a Lambda function and execution role; a Lex V2 bot with an en_US locale, an intent with sample utterances and one slot, a built locale, a version and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function.

Cause 1: enable a dialog code hook on the intent with a postCodeHookSpecification whose successResponse, failureResponse and timeoutResponse carry distinguishable messages; have the handler reply with dialogAction Delegate; call RecognizeText with a matching utterance and read the turn's messages — the list is empty instead of carrying the successResponse's message.

Cause 2: on the slot, configure slotCaptureSetting.codeHook with invocationLabel 'sizeCaptured' and slotCaptureSetting.elicitationCodeHook with invocationLabel 'sizeRetry', both with enableCodeHookInvocation/active true; have the handler append (event.get('invocationLabel') or '-') to a session attribute on every call; drive the dialog with one uncapturable answer followed by a capturable one and read the accumulated labels — 'sizeRetry' appears but the capture pass contributes '-' instead of 'sizeCaptured'.

Then re-replay both check ids in trace_ids.
