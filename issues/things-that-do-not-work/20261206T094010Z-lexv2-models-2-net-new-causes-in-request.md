Issue-Source: trace-sweep-divergence
Issue-Trace: lex-models-v2-test-execution-request-refusals
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lex-models-v2-test-execution-request-refusals lex-models-v2-custom-vocabulary-absent-refusals
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models|ListTestExecutions|4xx->2xx|$.message
Issue-Key: lexv2-models|ListTestExecutions|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: lexv2-models|ListTestExecutions|4xx->2xx|status
Issue-Key: lexv2-models|DeleteCustomVocabulary|4xx->4xx|$.message
Issue-Commit: d6245d3464ae43a4f933957d3bb2c91096e45073

# lexv2-models: 2 net-new causes in request-refusal responses — ListTestExecutions accepts an unsupported sortBy attribute, and DeleteCustomVocabulary mis-words its PreconditionFailedException

> _Note: this issue was identified against the code base at commit `d6245d3464ae43a4f933957d3bb2c91096e45073`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTestExecutions

## Description
Two net-new causes, both on the request-refusal path of the Lex Models V2 test-set/custom-vocabulary surface: a refusal the emulator does not raise at all, and a refusal it raises with the wrong message text. Both must be closed before this issue is submitted.

Cause 1 of 2: ListTestExecutions does not refuse an unsupported sortBy attribute (fixture lex-models-v2-test-execution-request-refusals, step task#4).
AWS: ListTestExecutions (POST /testexecutions) takes an optional `sortBy` of shape TestExecutionSortBy, whose required `attribute` member targets the enum TestExecutionSortAttribute with values TestSetName and CreationDateTime, and whose modeled errors include ValidationException (httpError 400) — Smithy: ListTestExecutions input member sortBy -> TestExecutionSortBy{attribute: TestExecutionSortAttribute (required), order: SortOrder (required)}; errors ValidationException(400), ServiceQuotaExceededException(402), ThrottlingException(429), InternalServerException(500). Although TestSetName is a member of the enum, the recorded AWS response shows the service does NOT accept it for this listing and refuses the request with HTTP 400 and the message 'SortBy attribute TestSetName is not supported', carrying an x-amzn-errortype error header for the modeled client error (recorded behavior for the message/status; the shaped error type is asserted only as present). Message template: the fixed text is 'SortBy attribute ' ... ' is not supported', and the variable part is the sortBy.attribute value taken verbatim from the request — never the literal value of one recording.
Emulator: the request is accepted and served as a successful listing — HTTP 200 with no `message` body member and no x-amzn-errortype response header (replay: 'status: expected 400, got 200; $.message: missing (expected "SortBy attribute TestSetName is not supported", got None); $headers.x-amzn-errortype: missing').
Why: a client that sorts test executions by an attribute the service rejects gets a silent success instead of the modeled ValidationException. SDK error handling never fires, so the caller believes it received a sorted page; the page it actually gets is unsorted/arbitrary, and code that depends on the rejection to fall back to CreationDateTime takes the wrong branch. Negative-path tests that assert the 400 pass against real AWS and fail against the emulator.
Fix: ListTestExecutions input validation in the operation's handler — reject the unsupported sortBy attribute before listing, and serialize the refusal as the modeled 400 client error (message member plus the x-amzn-errortype header) rather than returning a 200 listing.
Traces: lex-models-v2-test-execution-request-refusals#task#4.

Cause 2 of 2: DeleteCustomVocabulary's 412 refusal for an absent custom vocabulary carries the wrong message (fixture lex-models-v2-custom-vocabulary-absent-refusals, step task#8).
AWS: DeleteCustomVocabulary (DELETE /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/customvocabulary) models PreconditionFailedException with httpError 412, documented as 'Your request couldn't be completed because one or more request fields aren't valid' — Smithy: DeleteCustomVocabulary errors include PreconditionFailedException(412); PreconditionFailedException.message -> ExceptionMessage. When the addressed bot locale has no custom vocabulary to delete, the recorded response is HTTP 412 whose message is the generic absent-resource wording 'Failed to retrieve resource since it does not exist' (recorded behavior for the wording). That message is entirely fixed text for this error class: it interpolates nothing from the request — no bot id, no bot version, no locale id.
Emulator: the status is right (412) but the message is a different, locale-specific sentence: 'Custom vocabulary with locale id en_US in the request path does not exist.' — i.e. the emulator invents its own wording and interpolates the request's localeId into it (replay: '$.message: value_mismatch').
Why: the error message is part of the contract for this error class. Callers and test suites that match on the AWS text (or log/surface it to users) see an unrecognized sentence, so message-based assertions and alerting keyed on 'Failed to retrieve resource since it does not exist' fail, and the leaked localeId makes the emulator's text environment-dependent where AWS's is fixed.
Fix: the DeleteCustomVocabulary handler's absent-resource branch (the PreconditionFailedException it raises) — emit the fixed AWS text for the error class instead of a composed per-locale sentence; no request value belongs in this message.
Traces: lex-models-v2-custom-vocabulary-absent-refusals#task#8.

Neither cause is covered by an existing open lexv2-models issue: the open ones concern BatchCreate/BatchUpdateCustomVocabularyItem per-entry DUPLICATE_INPUT wording (20261205T034235Z, 20261204T135516Z), the CloudFormation Lex resource types, and the runtime dialog engine — none touch ListTestExecutions sortBy validation or the DeleteCustomVocabulary 412 text.

## Evidence
Replay of trace set simparity-wire-aws-v1 (113 steps, 98 passed, score 86.7%) produced exactly these two lexv2-models divergence clusters, neither stub-blocked nor owned by an open issue:

Cause 1 — fixture lex-models-v2-test-execution-request-refusals, step task#4, operation ListTestExecutions, verdict mismatch, divergence_key 'service=lexv2-models|ListTestExecutions|status=400->200|keys=$.message,$headers.x-amzn-errortype,status'.
  Expected (recorded AWS): HTTP 400; body member $.message = 'SortBy attribute TestSetName is not supported'; response header x-amzn-errortype present (shaped, value not asserted).
  Actual (emulator):       HTTP 200; $.message missing (None); x-amzn-errortype missing (None).

Cause 2 — fixture lex-models-v2-custom-vocabulary-absent-refusals, step task#8, operation DeleteCustomVocabulary, verdict mismatch, divergence_key 'service=lexv2-models|DeleteCustomVocabulary|status=412->412|keys=$.message'.
  Expected (recorded AWS): HTTP 412; $.message = 'Failed to retrieve resource since it does not exist' (fixed text, no interpolated values).
  Actual (emulator):       HTTP 412; $.message = 'Custom vocabulary with locale id en_US in the request path does not exist.' (invented wording, interpolates the request's localeId).

Model evidence (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json):
  ListTestExecutions: http POST /testexecutions (code 200); input sortBy -> TestExecutionSortBy{attribute: TestExecutionSortAttribute (required, values [TestSetName, CreationDateTime]), order: SortOrder (required)}; errors ValidationException(400), ServiceQuotaExceededException(402), ThrottlingException(429), InternalServerException(500).
  DeleteCustomVocabulary: http DELETE /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/customvocabulary (code 202); errors ConflictException(409), PreconditionFailedException(412), ServiceQuotaExceededException(402), ThrottlingException(429), ValidationException(400), InternalServerException(500); PreconditionFailedException.message -> ExceptionMessage.

## Steps to Reproduce
Prerequisite: emulator built from this checkout and serving (health 200 on /__admin/health, data listener accepting).

Cause 1 (ListTestExecutions):
1. POST /testexecutions against the lexv2-models endpoint with a body whose sortBy.attribute is the unsupported attribute TestSetName and a valid sortBy.order.
2. Observe the emulator answers HTTP 200 with a listing body and no error members.
3. Expected: HTTP 400 with $.message = 'SortBy attribute <attribute> is not supported' (the attribute taken from the request) and an x-amzn-errortype header naming the modeled client error.

Cause 2 (DeleteCustomVocabulary):
1. Create/reference a bot whose DRAFT locale has NO custom vocabulary.
2. Send DELETE /bots/{botId}/botversions/DRAFT/botlocales/{localeId}/customvocabulary.
3. Observe HTTP 412 whose $.message is 'Custom vocabulary with locale id <localeId> in the request path does not exist.'
4. Expected: HTTP 412 whose $.message is exactly the fixed text 'Failed to retrieve resource since it does not exist'.

Whole-corpus check: replay the simparity-wire-aws-v1 wire fixture corpus and confirm lex-models-v2-test-execution-request-refusals#task#4 and lex-models-v2-custom-vocabulary-absent-refusals#task#8 both pass.
