Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-runtime.recognize-text-refuses-session-state-naming-an-undefined-intent
Issue-Shape-Id: com.amazonaws.lexruntimev2#AWSDeepSenseRunTimeServiceApi2_0
Issue-Key: lexv2-runtime.recognize-text-refuses-session-state-naming-an-undefined-intent|run#7|AssertionError|assert refused == (
Issue-Commit: b0acd57d34810dd087220e12a4b081fbb2b3cc4c

# lexv2-runtime RecognizeText refuses a sessionState naming an undefined intent with PutSession's sentence "The intent is invalid." instead of AWS's "Invalid Request: The intent name <intentName> isn't valid. Provide a valid intent and try the request again."

> _Note: this issue was identified against the code base at commit `b0acd57d34810dd087220e12a4b081fbb2b3cc4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeText

## Description
REOPENS 20261125T114912Z-lex-runtime-v2-recognizetext-validation.md: its fix left the call refused. That fixed issue added the missing locale check to the turn path, so RecognizeText now DOES refuse a caller-seeded sessionState whose intent the locale does not define — but it refuses with the sibling PutSession's sentence rather than the sentence AWS answers for this operation, which is itself part of the requirement. The open issue 20261127T131718Z-lexv2-runtime-2-net-new-causes-minted-lex.md (Cause 2) called this out in advance; it is keyed on the pre-fix failure (the turn being ACCEPTED with 200) and does not carry this check's current replay key.

Cause 1 of 1: the refusal message for a sessionState naming an undefined intent is the emulator's shared seed sentence, not the RecognizeText wording.
AWS: Smithy (lexruntimev2) RecognizeText — POST /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/text, success 200, errors include {"shape":"ValidationException","errorKind":"client","httpError":400}. Recorded behaviour: a turn carrying sessionState={"dialogAction":{"type":"Delegate"},"intent":{"name":"<name the locale does not define>"}} is refused HTTP 400, Error.Code `ValidationException`, Error.Message `Invalid Request: The intent name <intentName> isn't valid. Provide a valid intent and try the request again.` The FIXED text is `Invalid Request: The intent name ` … ` isn't valid. Provide a valid intent and try the request again.`; the ONLY variable part is <intentName>, taken verbatim from the request's sessionState.intent.name (in the replayed check that value is the undefined name the caller sent). The status and error code are already correct; the message is the divergence.
Emulator: HTTP 400 `ValidationException` with message `The intent is invalid.` — a sentence with no fixed AWS lead and no variable part at all, so the refusal never names the intent it rejected. Replay: "AssertionError: a sessionState naming undefined intent 'CancelRoom' answered ('ValidationException', 'The intent is invalid.')" against the expected tuple ('ValidationException', 'Invalid Request: The intent name CancelRoom isn't valid. Provide a valid intent and try the request again.').
Why: a client that routes on the refusal text, logs it for an operator, or extracts the offending intent name from it gets a sentence AWS never emits and loses the one datum the refusal carries — which intent name was rejected. Fixtures and contract tests written against real Lex refuse to match.
Fix: the refusal wording on the RecognizeText/RecognizeUtterance turn path in the lexruntimev2 crate. The seed-refusal sentence is currently a single shared constant used by BOTH doors (SeedRefused::message), so PutSession's wording is served for the turn as well; the turn path must produce the RecognizeText sentence above, interpolating the request's sessionState.intent.name, while leaving PutSession's own wording alone. File and line citations under Traces.
Traces: check id lexv2-runtime.recognize-text-refuses-session-state-naming-an-undefined-intent. Code: services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/state/bot_definition.rs:45-59 (`SeedRefused::message`, `Self::Intent => "The intent is invalid."`) and :70-84 (`check_session_state`, which returns only the member-kind enum and so carries no intent name to interpolate); the turn path that maps it: services/service-com-amazonaws-lexruntimev2-awsdeepsenseruntimeserviceapi2-0/src/ops/recognize_text.rs:293-302 (`take_turn(...).map_err(turn_refused)`).

## Evidence
Expected (recorded AWS) for RecognizeText with sessionState={"dialogAction":{"type":"Delegate"},"intent":{"name":"<undefined intent>"}}:
  HTTP 400; Error.Code = ValidationException;
  Error.Message = "Invalid Request: The intent name <undefined intent> isn't valid. Provide a valid intent and try the request again."
    fixed text: "Invalid Request: The intent name " + " isn't valid. Provide a valid intent and try the request again."
    variable part: the intent name, copied from the request's sessionState.intent.name.

Actual (emulator): HTTP 400; Error.Code = ValidationException; Error.Message = "The intent is invalid."

Replay assertion (check lexv2-runtime.recognize-text-refuses-session-state-naming-an-undefined-intent, check_lexv2_runtime_recognize_text_refuses_session_state_naming_an_undefined_intent.py:151):
  AssertionError: a sessionState naming undefined intent 'CancelRoom' answered ('ValidationException', 'The intent is invalid.')

Smithy: RecognizeText errors include {"shape":"ValidationException","errorKind":"client","httpError":400}; http {method: POST, uri: /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/text, code: 200}.

Source of the divergence — services/.../lexruntimev2.../src/state/bot_definition.rs:55:
  Self::Intent => "The intent is invalid.".to_string(),
reached from the turn path at src/ops/recognize_text.rs:293-302. The emulator's own doc comment at :46-52 asserts this is "the sentence Amazon Lex V2 answers with"; the recording shows RecognizeText answering the longer, intent-naming sentence instead.

(The check's later assertions — GetSession answering ResourceNotFoundException after the refused turn, and the following turn naming the defined intent fulfilling it — were not reached, so nothing is claimed about them here.)

## Steps to Reproduce
1. lexv2-models: CreateBot, CreateBotLocale(en_US), create one slotless intent (e.g. BookRoom) with sample utterances and an intentClosingSetting, BuildBotLocale until the locale is Built; take the DRAFT alias id from ListBotAliases.
2. lexv2-runtime: call RecognizeText on that bot/alias/locale with a fresh sessionId, text="book a room" and sessionState={"dialogAction": {"type": "Delegate"}, "intent": {"name": "CancelRoom"}} — a name the locale does not define.
3. Expected: HTTP 400 ValidationException with Message "Invalid Request: The intent name CancelRoom isn't valid. Provide a valid intent and try the request again." (the intent name is the one from the request).
4. Observed: HTTP 400 ValidationException with Message "The intent is invalid." — the AWS lead and the intent name are both missing.
5. Repeat with any other undefined intent name: the emulator's message never changes, which is how one can see it carries no variable part.
