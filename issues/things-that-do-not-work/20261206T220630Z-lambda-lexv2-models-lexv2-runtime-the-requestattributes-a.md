Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected
Issue-Key: lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected|run#14|KeyError|sized = done["requestAttributes"]["bytes"]
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# lambda__lexv2-models__lexv2-runtime: the requestAttributes a fulfillment code hook returns never reach the turn's RecognizeText response

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
1 net-new cause on the Lex V2 code-hook reply path of this heading.

Cause 1 of 1: when a fulfillment code hook returns `requestAttributes` in its reply, the emulator does not surface them on the turn's response — the response's `requestAttributes` map is present but does not contain the keys the function returned.

AWS:      Smithy (com.amazonaws.lexruntimev2): RecognizeText output member `requestAttributes` targets StringMap, documented "The attributes sent in the request." The hook-override itself is recorded behavior only (the code-hook reply is not a Smithy shape; AWS reference: Lex V2 'lambda-input-response-format'): the `requestAttributes` a Lambda code hook returns in its reply are the request attributes of that turn and are returned to the caller on the turn's RecognizeText response, so a key the function sets in its reply is readable by the client under response `requestAttributes`. Status 200, no error.

Emulator: on the fulfilled turn the response's `requestAttributes` exists but lacks the keys the hook returned — reading them raises KeyError 'bytes', where 'bytes' is a key this check's handler sets in its reply's requestAttributes. Hypothesis: the emulator echoes the attributes from the REQUEST (the caller sent {'size': '<n>'}) and discards the map the hook's reply carried, instead of letting the hook's reply replace them.

Why:      requestAttributes is one of the two documented channels from a code hook back to the client (the other being sessionAttributes). Dropped, a function cannot hand anything it computed back on the turn it was invoked for: a client reading a hook-set request attribute gets nothing (or stale request-side values), so request-scoped hook output — sizes, correlation values, per-turn verdicts — is silently lost while the turn still reports success.

Fix:      The code-hook reply application stage in lexv2-runtime behind RecognizeText/RecognizeUtterance — the `requestAttributes` map the hook returns must be taken from the reply and serialised onto the turn's response `requestAttributes` (and the RecognizeUtterance x-amz-lex-request-attributes header), rather than the request's own attributes being echoed back.

Traces:   lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected (the check's earlier legs — the DependencyFailedException refusal of an over-50-KB hook response, the preserved InProgress/ElicitSlot session, and the fulfilled turn at exactly 50 KB — all pass on the emulator; it fails only on reading the hook's returned requestAttributes).

Related, does not cover this: the open 20261204T011732Z-lambda-lexv2-models-lexv2-runtime-6-net-new-9124b5.md cause 6 describes the same loss for sessionAttributes; it does not carry this check's replay key and does not name requestAttributes.

## Evidence
Check lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected, error at line 234 of the check:

  sized = done["requestAttributes"]["bytes"]
  KeyError: 'bytes'

Expected (AWS): after the fulfilling RecognizeText turn whose hook reply contains requestAttributes {'bytes': '<zero-padded serialized length>', 'pad': '...'}, the 200 response carries response['requestAttributes']['bytes'] with that value.
Actual (emulator): response['requestAttributes'] is a map that does not contain 'bytes' (so the lookup raises KeyError) — the hook's returned map is not applied; the request's own attributes are what the caller sees.

Already passing on the emulator in the same check: the opening turn elicits the Topping slot; a hook response of 50 KB + 1 byte is refused with Code 'DependencyFailedException' and Message 'Invalid Lambda Response: Lambda response exceeds maximum size (<n> vs. 50K)' (fixed text 'Invalid Lambda Response: Lambda response exceeds maximum size (' + the actual byte count from the request/hook + ' vs. 50K)'); GetSession still reads intent state 'InProgress' with dialogAction ElicitSlot/Topping; and the turn at exactly 50 KB ends Fulfilled with the Topping slot interpretedValue set. The attribute key 'bytes', the byte counts and the slot/intent names are this check's configuration filling the template; the requirement is that the hook reply's requestAttributes map is what the turn's response reports.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a python3.13 Lambda function whose handler, on invocationSource 'FulfillmentCodeHook', returns {'sessionState': {'intent': <intent with state Fulfilled>, 'dialogAction': {'type': 'Close'}}, 'requestAttributes': {'bytes': '<len>', 'pad': '...'}} and otherwise Delegates.
2. Create an IAM role assumable by lexv2.amazonaws.com; CreateBot, CreateBotLocale (en_US), CreateIntent 'OrderPizza' with sample utterances and both dialogCodeHook and fulfillmentCodeHook enabled, CreateSlotType 'Toppings', CreateSlot 'Topping' (Required, maxRetries 1), UpdateIntent with the slot priority, BuildBotLocale and wait for Built.
3. lambda:AddPermission for lexv2.amazonaws.com on arn:aws:lex:<region>:<account>:bot-alias/<botId>/TSTALIASID, then UpdateBotAlias so botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function; wait for the alias to be Available.
4. RecognizeText 'order a pizza' (the turn elicits Topping), then RecognizeText 'olive' so the fulfillment hook runs and returns its requestAttributes.
5. Read the 200 response's requestAttributes: the keys the hook returned ('bytes', 'pad') are absent; only the attributes sent on the request are reflected.
Then re-replay lambda__lexv2-models__lexv2-runtime.fulfillment-hook-response-over-50-kib-is-rejected.
