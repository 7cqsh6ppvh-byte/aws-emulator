Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-models.vocabulary-batch-create-rejects-existing-and-repeated-phrases-per-entry
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models.vocabulary-batch-create-rejects-existing-and-repeated-phrases-per-entry|run#8|AssertionError|assert refused == expected, f"the refused entries were {refused!r}, expected {expected!r}"
Issue-Commit: 12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9

# BatchCreateCustomVocabularyItem: the DUPLICATE_INPUT per-entry errorMessage is worded "because the input list contains a duplicate of this phrase." instead of AWS's "because it is a duplicate input."

> _Note: this issue was identified against the code base at commit `12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchCreateCustomVocabularyItem

## Description
Cause 1 of 1: the per-entry failure message Lex Models V2 serves for a batch CREATE entry whose `phrase` another entry of the SAME request also carries (errorCode DUPLICATE_INPUT) is worded differently by the emulator than by AWS. Failing check id: lexv2-models.vocabulary-batch-create-rejects-existing-and-repeated-phrases-per-entry.

AWS: BatchCreateCustomVocabularyItem is a partial-outcome batch — HTTP 200, with every entry it could not apply reported under `errors` as FailedCustomVocabularyItem{itemId, errorCode, errorMessage} and the entries it did apply under `resources`. Smithy (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/smithy-model/com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2.json): BatchCreateCustomVocabularyItem PUT /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/customvocabulary/DEFAULT/batchcreate, success 200; output members `errors` -> FailedCustomVocabularyItems -> FailedCustomVocabularyItem{itemId: ItemId, errorMessage: ErrorMessage, errorCode: ErrorCode} and `resources` -> CustomVocabularyItems; enum ErrorCode values DUPLICATE_INPUT | RESOURCE_DOES_NOT_EXIST | RESOURCE_ALREADY_EXISTS | INTERNAL_SERVER_FAILURE; input `customVocabularyItemList` @length min 1 max 10, each entry's `phrase` required and no `itemId` (a create entry carries none, so the refusal is keyed by the JSON object naming the phrase). The model does not carry message text, so the message itself is recorded behavior only: AWS answers the repeated-phrase entry with errorCode DUPLICATE_INPUT and errorMessage

    Failed to create resource with phrase: <entry> because it is a duplicate input.

Its FIXED text is "Failed to create resource with phrase: " and " because it is a duplicate input."; the only VARIABLE part is <entry>, the request entry that named the phrase, rendered as the JSON object the service keys a create refusal by (in the recording, `{"phrase":"<phrase>"}`, the phrase taken verbatim from the request). The sibling already-held case, which the emulator words correctly, follows the same template with the other tail — "Failed to create resource with phrase: <entry> because it already exists." — so the two differ only in the trailing clause and the duplicate clause is the defect. Note also that AWS's duplicate clause for the CREATE batch is NOT the clause it uses for the UPDATE batch ("because the input list contains a duplicate of this id.", the subject of open issue 20261204T135516Z-lexv2-models-batchupdatecustomvocabularyitem-the-duplicate-input-per-entry-errormessage-is, which concerns BatchUpdateCustomVocabularyItem only and does not cover this operation): the emulator has effectively swapped the two services' phrasings, giving update the colloquial clause and create the list clause.

Emulator: the status (200), the errorCode (DUPLICATE_INPUT), the entry key and the sibling RESOURCE_ALREADY_EXISTS entry are all right, but the errorMessage of the duplicate entry reads

    Failed to create resource with phrase: <entry> because the input list contains a duplicate of this phrase.

i.e. the trailing clause "because the input list contains a duplicate of this phrase." replaces AWS's "because it is a duplicate input.".

Why: a per-entry batch error is not raised as an exception, so a client cannot branch on an HTTP status or an exception type — it reads `errors[].errorCode` and surfaces, logs or matches on `errorMessage`. Anything that greps, asserts on or displays that sentence (vocabulary import/bulk-load tooling that re-drives only the de-duplicated phrases, operator runbooks, suites pinned to the AWS text) sees a sentence AWS never emits, so the emulator appears to have failed the entry for a different reason than a real account would and text-matching retry logic does not fire.

Fix: the repeated-phrase branch of the per-entry batch-create outcome builder in this service's state — the reason builder `crate::state::custom_vocabulary_phrase_repeated_reason`, whose trailing clause is composed for the arm that tags an entry ERROR_CODE_DUPLICATE_INPUT in `crate::state::create_custom_vocabulary_items`. The handler itself only forwards `outcome.errors`/`outcome.resources` and needs no change; the RESOURCE_ALREADY_EXISTS builder beside it already matches AWS and shows the intended template.

Traces: lexv2-models.vocabulary-batch-create-rejects-existing-and-repeated-phrases-per-entry — the check seeds a locale's vocabulary by import, then sends one batch of four entries (one new phrase, one already held, one phrase twice); the already-held entry's RESOURCE_ALREADY_EXISTS message matches, and only the duplicate entry's message diverges, so the assertion fires before the check's later storage/listing assertions are reached. File citations: services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/state/custom_vocabularies.rs lines 249-258 (the diverging clause) and lines 679-695 (the arm that selects it); handler services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/batch_create_custom_vocabulary_item.rs lines 199-244.

## Evidence
Expected (AWS), for a phrase carried by more than one entry of one request:
  HTTP 200
  errors contains { itemId: <the create entry key for that phrase, e.g. {"phrase":"<phrase>"}>,
                    errorCode: "DUPLICATE_INPUT",
                    errorMessage: "Failed to create resource with phrase: <entry> because it is a duplicate input." }
  errors also contains, for a phrase the vocabulary already holds,
                  { errorCode: "RESOURCE_ALREADY_EXISTS",
                    errorMessage: "Failed to create resource with phrase: <entry> because it already exists." }
  resources = the single new phrase that was created

Actual (emulator): identical except the DUPLICATE_INPUT entry's errorMessage, which ends "because the input list contains a duplicate of this phrase."

Replay detail:
  File "check_lexv2_models_vocabulary_batch_create_rejects_existing_and_repeated_phrases_per_entry.py", line 189, in run
    assert refused == expected, f"the refused entries were {refused!r}, expected {expected!r}"
  AssertionError: the refused entries were [('{"phrase":"marrowfield"}', 'RESOURCE_ALREADY_EXISTS', 'Failed to create resource with phrase: {"phrase":"marrowfield"} because it already exists.'), ('{"phrase":"quillborne"}', 'DUPLICATE_INPUT', 'Failed to create resource with phrase: {"phrase":"quillborne"} because the input list contains a duplicate of this phrase.')], expected [('{"phrase":"marrowfield"}', 'RESOURCE_ALREADY_EXISTS', 'Failed to create resource with phrase: {"phrase":"marrowfield"} because it already exists.'), ('{"phrase":"quillborne"}', 'DUPLICATE_INPUT', 'Failed to create resource with phrase: {"phrase":"quillborne"} because it is a duplicate input.')]

Fixed vs variable text: fixed = "Failed to create resource with phrase: " ... " because it is a duplicate input."; variable = the request entry naming the phrase (the phrase "quillborne" and the phrase "marrowfield" above are one run's request values, not part of the template). The HTTP status, the errorCode, the entry key and the RESOURCE_ALREADY_EXISTS sibling message already match AWS; only the duplicate entry's trailing clause diverges.

Emulator source carrying the diverging clause: services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/state/custom_vocabularies.rs line 256 — "because the input list contains a duplicate of this phrase." — reached from create_custom_vocabulary_items at lines 685-689.

## Steps to Reproduce
1. Create a Lex V2 bot with a DRAFT en_US locale and import a custom vocabulary with two phrases (e.g. a phrase P_EXISTS with weight 2 and one other) via CreateUploadUrl + StartImport(resourceSpecification.customVocabularyImportSpecification), polling DescribeImport to importStatus Completed.
2. ListCustomVocabularyItems to confirm the locale holds the two imported phrases.
3. Call BatchCreateCustomVocabularyItem(botId, botVersion="DRAFT", localeId="en_US", customVocabularyItemList=[{phrase: P_NEW}, {phrase: P_EXISTS}, {phrase: P_DUP}, {phrase: P_DUP}]) — one brand-new phrase, one phrase the vocabulary already holds, and one phrase repeated inside the request.
4. Read the response's `errors`. The entry for P_EXISTS carries errorCode RESOURCE_ALREADY_EXISTS with the AWS message. The entry for P_DUP carries errorCode DUPLICATE_INPUT as AWS does, but its errorMessage ends "because the input list contains a duplicate of this phrase." instead of AWS's "because it is a duplicate input.".
5. (Unverified past step 4 because the check stops there) `resources` should hold only P_NEW, and ListCustomVocabularyItems should show P_NEW added and nothing else changed.
Replay: lexv2-models.vocabulary-batch-create-rejects-existing-and-repeated-phrases-per-entry
