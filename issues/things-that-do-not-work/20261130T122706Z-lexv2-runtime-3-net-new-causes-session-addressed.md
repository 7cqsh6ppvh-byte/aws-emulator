Issue-Source: trace-sweep-divergence
Issue-Trace: lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers lex-runtime-v2-session-and-recognition-roundtrip lexv2-runtime-recognize-text-fills-slot-and-fulfills-intent
Issue-Shape-Id: com.amazonaws.lexruntimev2#AWSDeepSenseRunTimeServiceApi2_0
Issue-Key: lexv2-runtime|GetSession|4xx->4xx|$.message
Issue-Key: lexv2-runtime|DeleteSession|4xx->4xx|$.message
Issue-Key: lexv2-runtime|RecognizeText|2xx->2xx|$.requestAttributes
Issue-Commit: ca8a2bf504a7f79c4f7601a92c27488c0a6112b5

# lexv2-runtime: 3 net-new causes — session-addressed ops refuse an unknown bot/alias with the BotId/BotAliasId sentence instead of the session-absence message, and RecognizeText omits requestAttributes

> _Note: this issue was identified against the code base at commit `ca8a2bf504a7f79c4f7601a92c27488c0a6112b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetSession

## Description
Three net-new wire causes on lexv2-runtime, all in the four-label session address path (botId/botAliasId/localeId/sessionId). Causes 1 and 2 are the same ordering fault in two sibling operations; cause 3 is an output-shape omission on the turn path. Counted explicitly: this issue carries 3 causes and all 3 must be closed.

Cause 1 of 3 — GetSession on a bot/alias pair that does not exist is refused as a bad bot address instead of as a missing session (fixture lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers, step task#2).
AWS: Smithy (com.amazonaws.lexruntimev2, operation GetSession) models ResourceNotFoundException with httpError 404 (also AccessDeniedException 403, ValidationException 400, ThrottlingException 429, InternalServerException 500); http binding GET /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}. The model does not say which refusal wins when both the address and the session are absent, so for that ordering this is recorded behavior only: the recording shows GetSession addressed to a syntactically valid but nonexistent botId/botAliasId pair answered HTTP 404 with the SESSION-absence message, i.e. AWS resolves the session before (or instead of) the bot/alias pair on this read. The required message template is the fixed text "The session for user " + <sessionId> + " doesn’t exist or has expired." — the apostrophe is U+2019 (RIGHT SINGLE QUOTATION MARK), not ASCII, and the ONLY variable part is <sessionId>, copied verbatim from the request's sessionId path label (the recorded run happened to carry sim2real-probe-rt-sess-fixed-1; that value is not part of the requirement).
Emulator: HTTP 404 with the bot-address sentence instead — the message template "<botId>/<botAliasId> is not a valid BotId/BotAliasId combination." (the replay observed "AAAAAAAAAA/BBBBBBBBBB is not a valid BotId/BotAliasId combination.", the two ids echoed from the request's path labels; the fixed text is " is not a valid BotId/BotAliasId combination."). Status and error code match; only the message class is wrong, because the address resolution runs first and short-circuits, so the session-absence branch is unreachable for an unknown bot/alias.
Why: both refusals are 404 ResourceNotFoundException, so the message is the only discriminator a client has. Code that branches on it — "resume or start" session bootstrap, negative-path probes that assert a refused turn opened no session, misconfiguration alerting — takes the "this bot address is wrong" branch against the emulator and the "no such conversation" branch against AWS, so a client cannot use GetSession to probe session existence at all.
Fix: the GetSession handler's ordering between address resolution and the session-store read, in the lexruntimev2 crate. The session lookup must decide this refusal; the two messages already exist side by side in the crate's state module and the handler must select the session-absence one when there is no session at the addressed labels. Citations under Traces.

Cause 2 of 3 — DeleteSession has the same inverted ordering (fixture lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers, step task#3).
AWS: Smithy models DeleteSession with ResourceNotFoundException httpError 404 (plus ConflictException 409, ValidationException 400, AccessDeniedException 403, ThrottlingException 429, InternalServerException 500); http binding DELETE /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}. Ordering is recorded behavior only: the recording shows DeleteSession addressed to a nonexistent botId/botAliasId pair answered HTTP 404 with the same session-absence template as cause 1 — fixed text "The session for user " + <sessionId> + " doesn’t exist or has expired." (U+2019 apostrophe), variable part <sessionId> from the request path.
Emulator: HTTP 404 ResourceNotFoundException with "<botId>/<botAliasId> is not a valid BotId/BotAliasId combination." (observed "AAAAAAAAAA/BBBBBBBBBB is not a valid BotId/BotAliasId combination."), for the same reason: servable_address() runs before remove_session(), so the session-absence message the handler already builds is dead code whenever the bot/alias pair is unknown.
Why: idempotent teardown code ("delete the session, tolerate it being gone") keys off the session-absence wording; against the emulator it instead sees a bot-misconfiguration refusal and treats a clean teardown as a broken deployment. Both sibling operations diverge together, so a client cannot work around it by using the other one.
Fix: same component as cause 1, in DeleteSession's handler — the removal attempt decides the refusal, and the address refusal is reserved for the cases AWS actually reports it for.

Cause 3 of 3 — RecognizeText omits requestAttributes from a successful turn response when the request carried none (fixture lex-runtime-v2-session-and-recognition-roundtrip, step task#16; also lexv2-runtime-recognize-text-fills-slot-and-fulfills-intent step task#12).
AWS: Smithy RecognizeTextResponse declares member requestAttributes targeting StringMap (a map), documented "The attributes sent in the request." It is not @required, but the recording shows AWS always serializing the member on a 200 turn: a request that sent no requestAttributes is answered with requestAttributes present as an EMPTY JSON object ({}), not with the key absent. HTTP 200, http binding POST /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/text.
Emulator: the 200 body has NO requestAttributes key at all ($.requestAttributes: missing, expected {}, got None). The handler threads input.request_attributes straight into the output field, so None in means the member is skipped by the serializer rather than rendered as an empty map.
Why: a client that reads response["requestAttributes"] unconditionally — or iterates it to propagate attributes across turns — gets a KeyError/nil-map against the emulator where AWS always hands it a map, and a recorded-response comparison fails on every plain turn, which is the common case. The divergence is in the shape of the ordinary success path, not an edge case.
Fix: RecognizeText's output construction/serialization in the lexruntimev2 crate — render requestAttributes as an empty map when the request carried none (keep echoing the request's own map when it did), so the member is always present on a 200. The sibling RecognizeUtterance's response headers carry the same echo and should be checked for the same defaulting.

Related open issues, none of which covers these steps: 20261121T071146Z-lexv2-runtime-getsession-gates-on-a-built-locale-and-refuses.md reports GetSession taking the BOT-LOCALE refusal ("The provided BotId/BotLocale combination is not valid. ...") ahead of the session lookup for an existing-but-unbuilt locale; causes 1 and 2 here are the ALIAS-pair refusal (a different sentence, built by bot_alias_not_valid_message) on an unknown bot/alias, and cause 2 is DeleteSession, which that issue does not mention. 20261127T131718Z-lexv2-runtime-2-net-new-causes-minted-lex.md and 20261127T103301Z (Lambda code hooks) concern unrelated RecognizeText faults, not the missing requestAttributes member.

Traces: cause 1 — lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers#task#2 (GetSession); cause 2 — lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers#task#3 (DeleteSession); cause 3 — lex-runtime-v2-session-and-recognition-roundtrip#task#16 and lexv2-runtime-recognize-text-fills-slot-and-fulfills-intent#task#12 (RecognizeText). Code in the checkout: services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/ops/delete_session.rs:212-242 (servable_address() before remove_session(); session_not_found_message at :238), same crate src/ops/get_session.rs (the matching built/servable-address resolution ahead of the store read), src/state/bot_model.rs:48-62 (BOT_LOCALE_NOT_VALID_MESSAGE and bot_alias_not_valid_message, the sentence actually returned), src/ops/recognize_text.rs:308-323 (request_attributes: input.request_attributes, omitted when None).

## Evidence
Cause 1 — GetSession, fixture lex-runtime-v2-runtime-rejects-malformed-and-unknown-identifiers step task#2 (verdict mismatch, divergence_key service=lexv2-runtime|GetSession|status=404->404|keys=$.message):
  Expected (recorded AWS): HTTP 404, Error.Code ResourceNotFoundException, Error.Message = "The session for user <sessionId> doesn\u2019t exist or has expired."
    fixed text: "The session for user " ... " doesn\u2019t exist or has expired." (U+2019 apostrophe)
    variable part: <sessionId>, the request's sessionId path label (recorded run: sim2real-probe-rt-sess-fixed-1)
  Actual (emulator): HTTP 404, Error.Code ResourceNotFoundException, Error.Message = "<botId>/<botAliasId> is not a valid BotId/BotAliasId combination." (recorded run: "AAAAAAAAAA/BBBBBBBBBB is not a valid BotId/BotAliasId combination.")
  Replay detail: $.message: value_mismatch

Cause 2 — DeleteSession, same fixture step task#3 (divergence_key service=lexv2-runtime|DeleteSession|status=404->404|keys=$.message): identical expected/actual pair as cause 1, on DELETE .../sessions/{sessionId}.

Cause 3 — RecognizeText, fixture lex-runtime-v2-session-and-recognition-roundtrip step task#16, cluster also covering lexv2-runtime-recognize-text-fills-slot-and-fulfills-intent#task#12 (divergence_key service=lexv2-runtime|RecognizeText|status=200->200|keys=$.requestAttributes):
  Expected (recorded AWS): HTTP 200 body contains "requestAttributes": {} when the request carried no requestAttributes
  Actual (emulator): HTTP 200 body has no requestAttributes member ($.requestAttributes: missing — expected {}, got None)
  Smithy: RecognizeTextResponse.requestAttributes -> StringMap (map), doc "The attributes sent in the request."

Model facts used (smithy_query, com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0.json):
  GetSession errors: ResourceNotFoundException httpError 404, ValidationException 400, AccessDeniedException 403, ThrottlingException 429, InternalServerException 500; GET /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}
  DeleteSession errors: the same plus ConflictException 409; DELETE on the same URI
  RecognizeText output members: messages, sessionState, interpretations, requestAttributes (StringMap), sessionId, recognizedBotMember; POST .../sessions/{sessionId}/text, success 200

## Steps to Reproduce
Cause 1:
1. Boot the emulator and call lexv2-runtime GetSession with a botId and botAliasId that satisfy the id pattern but name no bot/alias in the store (e.g. ten uppercase characters each), localeId en_US and any valid sessionId.
2. Expected: HTTP 404 ResourceNotFoundException with message "The session for user <that sessionId> doesn\u2019t exist or has expired." (U+2019 apostrophe).
   Actual: HTTP 404 ResourceNotFoundException with message "<botId>/<botAliasId> is not a valid BotId/BotAliasId combination.".

Cause 2:
3. Call DeleteSession on the identical four path labels. Expected and actual are the same pair as step 2 — the session-absence message vs the BotId/BotAliasId message.

Cause 3:
4. Through lexv2-models on the same emulator, create a bot, create its en_US locale with one intent (sample utterances + closing response), BuildBotLocale until the locale is Built, and take the DRAFT alias id from ListBotAliases.
5. Call lexv2-runtime RecognizeText on that bot/alias/locale with a fresh sessionId, some text, and NO requestAttributes member in the request.
6. Expected: HTTP 200 whose body includes "requestAttributes": {}. Actual: HTTP 200 with the requestAttributes member absent entirely. Repeat with a request that DOES carry requestAttributes: that map is echoed correctly, so only the no-attributes default diverges.
