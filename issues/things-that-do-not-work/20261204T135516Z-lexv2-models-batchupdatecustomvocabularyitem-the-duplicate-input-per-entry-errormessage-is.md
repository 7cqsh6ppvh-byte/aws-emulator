Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-models.vocabulary-batch-update-rejects-every-entry-and-changes-nothing
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models.vocabulary-batch-update-rejects-every-entry-and-changes-nothing|run#14|AssertionError|assert twice_refused == [(
Issue-Commit: 7fa451b25fb6833cab4b83fd20c6e534e2de592d

# BatchUpdateCustomVocabularyItem: the DUPLICATE_INPUT per-entry errorMessage is worded "because it is duplicated in the request." instead of AWS's "because the input list contains a duplicate of this id."

> _Note: this issue was identified against the code base at commit `7fa451b25fb6833cab4b83fd20c6e534e2de592d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchUpdateCustomVocabularyItem

## Description
Cause 1 of 1: the per-entry failure message Lex Models V2 serves for a batch entry whose itemId an earlier entry of the SAME request already named (ErrorCode DUPLICATE_INPUT) is worded differently by the emulator than by AWS. Failing check id: lexv2-models.vocabulary-batch-update-rejects-every-entry-and-changes-nothing.

AWS: BatchUpdateCustomVocabularyItem is a partial-outcome batch — HTTP 200, with every entry it could not apply reported under `errors` as a FailedCustomVocabularyItem{itemId, errorCode, errorMessage}. Smithy (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json): BatchUpdateCustomVocabularyItem PUT /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/customvocabulary/DEFAULT/batchupdate, success 200; output member `errors` -> FailedCustomVocabularyItems -> FailedCustomVocabularyItem{itemId: ItemId, errorMessage: ErrorMessage, errorCode: ErrorCode}; enum ErrorCode values DUPLICATE_INPUT | RESOURCE_DOES_NOT_EXIST | RESOURCE_ALREADY_EXISTS | INTERNAL_SERVER_FAILURE; input `customVocabularyItemList` @length min 1 max 10. The model does not carry the message text, so the message itself is recorded behavior only: AWS answers the duplicate-id entry with errorCode DUPLICATE_INPUT and errorMessage

    Failed to update resource with id: <itemId> because the input list contains a duplicate of this id.

Its FIXED text is "Failed to update resource with id: " and " because the input list contains a duplicate of this id."; the only VARIABLE part is <itemId>, taken verbatim from the duplicated entry's `itemId` in the request. (The sibling unknown-id case, which the emulator words correctly, follows the same template with the other tail: "Failed to update resource with id: <itemId> because it does not exist." — the two differ only in the trailing clause, so the duplicate clause is the defect.)

Emulator: the status (200), the errorCode (DUPLICATE_INPUT), the itemId and the empty `resources` list are all right, but the errorMessage reads

    Failed to update resource with id: <itemId> because it is duplicated in the request.

i.e. the trailing clause "because it is duplicated in the request." replaces AWS's "because the input list contains a duplicate of this id.". Replay output: AssertionError: sending one id twice answered errors [('E8KV96MVKQ', 'DUPLICATE_INPUT', 'Failed to update resource with id: E8KV96MVKQ because it is duplicated in the request.')] (E8KV96MVKQ is the per-run item id that fills the template, not part of it).

Why: a per-entry batch error is not raised as an exception, so a client cannot branch on an HTTP status or an exception type — it reads `errors[].errorCode` and surfaces/logs/matches on `errorMessage`. Anything that greps, asserts on, or shows that sentence (operator runbooks, import tooling that re-drives only the duplicated ids, test suites pinned to the AWS text) sees a sentence AWS never emits, so the emulator looks like it failed for a different reason than a real account would, and text-matching retry logic does not fire.

Fix: the duplicate-id branch of the per-entry batch-update outcome builder in this service's state — crate::state::update_custom_vocabulary_items, the arm that tags an entry ERROR_CODE_DUPLICATE_INPUT, which is where the errorMessage string for that arm is composed; the handler itself (src/ops/batch_update_custom_vocabulary_item.rs) only forwards outcome.errors and needs no change. The RESOURCE_DOES_NOT_EXIST arm in the same builder already matches AWS and shows the intended template.

Traces: lexv2-models.vocabulary-batch-update-rejects-every-entry-and-changes-nothing — the check's first batch (two made-up ids) passes with RESOURCE_DOES_NOT_EXIST messages and `resources` == [], and it is the second batch (one real itemId sent twice) that diverges on message text alone. Handler: services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/batch_update_custom_vocabulary_item.rs lines 192-220 (the outcome is produced by state's update_custom_vocabulary_items, documented at lines 9-14 of the same file).

## Evidence
Expected (AWS), for the entry whose id repeats inside one request:
  HTTP 200
  errors = [ { itemId: <the duplicated itemId from the request>,
               errorCode: "DUPLICATE_INPUT",
               errorMessage: "Failed to update resource with id: <itemId> because the input list contains a duplicate of this id." } ]
  resources = []

Actual (emulator):
  HTTP 200
  errors = [ { itemId: <same itemId>,
               errorCode: "DUPLICATE_INPUT",
               errorMessage: "Failed to update resource with id: <itemId> because it is duplicated in the request." } ]
  resources = []

Replay detail:
  File "check_lexv2_models_vocabulary_batch_update_rejects_every_entry_and_changes_nothing.py", line 198, in run
    assert twice_refused == [(
  AssertionError: sending one id twice answered errors [('E8KV96MVKQ', 'DUPLICATE_INPUT', 'Failed to update resource with id: E8KV96MVKQ because it is duplicated in the request.')]

Fixed vs variable text: fixed = "Failed to update resource with id: " ... " because the input list contains a duplicate of this id."; variable = the itemId, copied from the duplicated request entry (E8KV96MVKQ above is one run's value). The status code, the errorCode and the empty resources list already match AWS; only the message's trailing clause diverges.

## Steps to Reproduce
1. Create a Lex V2 bot with a DRAFT en_US locale and import a custom vocabulary with two phrases (e.g. marrowfield weight 2, brisketon weight 1) via CreateUploadUrl + StartImport(customVocabularyImportSpecification), waiting for importStatus Completed.
2. ListCustomVocabularyItems on that locale and note the itemId of one entry, call it ID.
3. Call BatchUpdateCustomVocabularyItem(botId, botVersion="DRAFT", localeId="en_US", customVocabularyItemList=[{itemId: ID, phrase: "brisketon", weight: 0}, {itemId: ID, phrase: "brisketon", weight: 3}]) — the same itemId twice in one request.
4. Read the single entry of the response's `errors`: errorCode is DUPLICATE_INPUT as AWS does, but errorMessage ends "because it is duplicated in the request." instead of AWS's "because the input list contains a duplicate of this id.".
5. ListCustomVocabularyItems again to confirm nothing changed (that part matches AWS).
Replay: lexv2-models.vocabulary-batch-update-rejects-every-entry-and-changes-nothing
