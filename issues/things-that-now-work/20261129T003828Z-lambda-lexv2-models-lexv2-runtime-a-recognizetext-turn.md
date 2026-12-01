Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.lex-code-hook-function-follows-the-bot-alias
Issue-Key: lambda__lexv2-models__lexv2-runtime.lex-code-hook-function-follows-the-bot-alias|_answer#20|AssertionError|assert state["name"] == _INTENT and state["state"] == "Fulfilled", (
Issue-Commit: b0acd57d34810dd087220e12a4b081fbb2b3cc4c

# lambda__lexv2-models__lexv2-runtime: a RecognizeText turn on an alias whose botAliasLocaleSettings carry a codeHookSpecification never invokes the function, so the intent stays ReadyForFulfillment and the hook's message is never returned

> _Note: this issue was identified against the code base at commit `b0acd57d34810dd087220e12a4b081fbb2b3cc4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
Cause 1 of 1: the Lambda code hook attached to a bot alias's locale settings is not invoked during a RecognizeText turn, so the turn reports the emulator's own half-finished dialog state instead of the state and message the function returned.
AWS: Smithy (lexruntimev2) RecognizeText — POST /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/text, success 200, output members `messages` (@length 0..10), `sessionState`, `interpretations` (@length 0..5). Documented and recorded behaviour (https://docs.aws.amazon.com/lexv2/latest/dg/lambda-attach-api.html): the function behind an intent's code hook is named by the BOT ALIAS, not by the intent — CreateBotAlias/UpdateBotAlias botAliasLocaleSettings[<localeId>].codeHookSpecification.lambdaCodeHook.lambdaARN — so the intent's own definition names no function (DescribeIntent contains no function ARN), and two aliases of ONE bot version invoke two different functions. When the matched intent has its code hook enabled, Lex invokes that alias's function synchronously inside the turn, hands it an event whose `bot` object carries `aliasId` (the alias the turn was addressed to) and `version` (that alias's botVersion), and applies the reply: a Close dialogAction with intent.state `Fulfilled` leaves the turn's sessionState.intent.state == "Fulfilled", and the reply's `messages` are returned verbatim as the turn's `messages` (one message in, one message out).
Emulator: the function is never called. The turn answers 200 with sessionState.intent.state `ReadyForFulfillment` — the state the emulator's own dialog engine settles on with no hook — and the hook's message is absent, so there is no reply body to read the alias/version report out of. Replay: "AssertionError: intent was 'BrewOrder'/'ReadyForFulfillment', expected 'BrewOrder'/'Fulfilled'" on the first alias's very first turn, before any alias repointing is attempted.
Why: a client that puts fulfillment in a Lex code hook — and that is the only supported place to put it — gets a turn that never settles: the intent is reported ReadyForFulfillment forever, no business logic runs, and the reply the user should hear is empty. Worse for multi-alias deployments: because the function is resolved from the alias, dev/test/prod aliases of one bot version are how a client separates environments; with no invocation at all, every alias behaves identically and a client cannot observe which function a turn used.
Fix: the lexv2-runtime dialog engine behind RecognizeText (shared by RecognizeUtterance): after resolving the bot/alias/locale, read that ALIAS's botAliasLocaleSettings[localeId].codeHookSpecification.lambdaCodeHook, invoke the named Lambda with the Lex V2 code-hook event (its `bot` object carrying aliasId and version of the addressed alias), and merge the returned sessionState (including intent.state) and messages into the turn before serializing — rather than serializing the engine's own ReadyForFulfillment close.
Related, not covering: the open issue 20261127T103301Z-lambda-lexv2-models-lexv2-runtime-4-net-new.md describes the same missing invocation (its Cause 1) but is keyed on eleven other check ids and does not carry this check's replay key, so this check is not closed by it; when that cause is fixed, this check must be re-replayed. The later leg of this check — repointing the alias with UpdateBotAlias and expecting the other function to be invoked — additionally depends on UpdateBotAlias, which is an unimplemented scaffold stub already filed as 20261127T103301Z-lex-models-v2-updatebotalias-stub.md; this issue is grounded only in the pre-update turn, which the check never got past.
Traces: check id lambda__lexv2-models__lexv2-runtime.lex-code-hook-function-follows-the-bot-alias. Handler: services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/ops/recognize_text.rs:271-318 (resolves the locale, calls crate::state::take_turn and serializes its result; nothing reads the alias's codeHookSpecification or invokes a function).

## Evidence
Expected (recorded AWS), RecognizeText "brew me a bold roast" on an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names a function that returns {"sessionState": {"dialogAction": {"type": "Close"}, "intent": {"name": "BrewOrder", "state": "Fulfilled"}}, "messages": [{"contentType": "PlainText", "content": <json report>}]}:
  HTTP 200, sessionState.intent = {name: "BrewOrder", state: "Fulfilled"}, messages = exactly the one message the function returned, whose content reports the alias the turn was addressed to (event["bot"]["aliasId"]) and that alias's botVersion (event["bot"]["version"]).
  DescribeIntent for the matched intent names NO function ARN (the function comes from the alias) — the check asserts this and it passes.

Actual (emulator): HTTP 200 with sessionState.intent reported as 'BrewOrder'/'ReadyForFulfillment' and no hook message, i.e. the function was not invoked.

Replay assertion (check lambda__lexv2-models__lexv2-runtime.lex-code-hook-function-follows-the-bot-alias):
  check_...lex_code_hook_function_follows_the_bot_alias.py:425 in run -> got = _answer(ctx, rt, bot_id, first)
  check_...lex_code_hook_function_follows_the_bot_alias.py:356 in _answer -> assert state["name"] == _INTENT and state["state"] == "Fulfilled"
  AssertionError: intent was 'BrewOrder'/'ReadyForFulfillment', expected 'BrewOrder'/'Fulfilled'

The check's next assertion (len(messages) == 1, then reading marker/alias/version out of that message) is therefore never reached — with no invocation there is no hook message at all.

Smithy: RecognizeText output {messages: @length 0..10, sessionState, interpretations: @length 0..5}; http {method: POST, uri: /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/text, code: 200}. The bot/alias/version identifiers and function names in any one run are per-run values; the requirement is that the turn reports the hook's intent.state and returns the hook's messages, and that the function invoked is the one the addressed alias names.

## Steps to Reproduce
1. IAM: create an execution role trusting lambda.amazonaws.com. Lambda: create two functions ("north" and "south"), each returning {"sessionState": {"dialogAction": {"type": "Close"}, "intent": {<the event's intent> with "state": "Fulfilled"}}, "messages": [{"contentType": "PlainText", "content": json.dumps({"marker": <its own name>, "alias": event["bot"]["aliasId"], "version": event["bot"]["version"]})}]}.
2. lexv2-models: CreateBot, CreateBotLocale(en_US), create intent BrewOrder with a slot and sample utterances and its code hook(s) enabled, BuildBotLocale until Built, CreateBotVersion.
3. CreateBotAlias twice on that version: the first with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook.lambdaARN = north, the second = south. Wait for both to be Available and grant lexv2.amazonaws.com lambda:InvokeFunction on both.
4. DescribeIntent on BrewOrder and confirm it names no function ARN (the alias owns the hook) — this holds.
5. lexv2-runtime: RecognizeText on the FIRST alias with "brew me a bold roast".
   Expected: 200 with sessionState.intent.state == "Fulfilled" and exactly one message, whose content reports marker "north", the first alias's id and the bot version.
   Observed: 200 with sessionState.intent.state == "ReadyForFulfillment" and no hook message — the function was not invoked.
6. Repeat on the SECOND alias: AWS invokes "south"; the emulator again returns ReadyForFulfillment with no message, so the two aliases are indistinguishable.
