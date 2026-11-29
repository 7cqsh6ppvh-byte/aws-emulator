Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lexv2-models.deleted-locale-import-forgets-its-record-but-keeps-the-imported-locale lexv2-models.imported-custom-vocabulary-batch-edits-persist lexv2-models.start-import-rejects-unissued-import-id
Issue-Shape-Id: com.amazonaws.lexmodelsv2#LexModelBuildingServiceV2
Issue-Key: lexv2-models|ListImports|NotImplemented
Issue-Key: lex-models-v2|DescribeCustomVocabularyMetadata|ResourceNotFoundException
Issue-Key: lexv2-models.start-import-rejects-unissued-import-id|run#50|AssertionError|assert dead == ("PreconditionFailedException",
Issue-Commit: 9404a99f6850efc7af253c496b61dda980381e68

# lexv2-models: 3 net-new causes — ListImports answers 501 NotImplemented, a completed bot import drops the archive's custom vocabulary, and CreateBotLocale on a missing bot uses the wrong PreconditionFailedException message

> _Note: this issue was identified against the code base at commit `9404a99f6850efc7af253c496b61dda980381e68`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListImports, StartImport, CreateBotLocale

## Description
Three distinct root causes in the lexv2-models (Lex Model Building Service V2) emulator, found by replaying the behavioral suite. Each is independent and must be closed separately. None is covered by an open issue: the open lexv2-models issues concern DescribeBotAlias history events (20261125T054518Z), deleted Slot/SlotType/Intent still served with 200 (20261127T130356Z), the restJson1 Content-Type header (20261127T130356Z) and DescribeImport's unknown-importId message (20261129T002106Z) — a different operation and a different refusal in every case.

Cause 1 of 3: ListImports is a scaffold stub, so no bot/locale/vocabulary import can ever be listed.
AWS: Smithy model com.amazonaws.lexmodelsv2#ListImports — POST /imports, success HTTP 200, output members botId, botVersion, localeId, importSummaries (ImportSummaryList), nextToken; paginated (inputToken/outputToken nextToken, pageSize maxResults). Modeled errors are only InternalServerException (500), ThrottlingException (429) and ValidationException (400) — there is no modeled way for this operation to refuse a well-formed request, so AWS serves 200 with importSummaries listing the imports of the bot/version named in the request (model doc: "Lists the imports for a bot, bot locale, or custom vocabulary. Imports are kept in the list for 7 days."). After DeleteImport the deleted import must no longer appear.
Emulator: ListImports answers HTTP 501 with error code `NotImplemented` and message "operation ListImports is scaffolded but not implemented in this emulator" — a code the model does not declare for this operation at all. The handler is a generated stub whose `handle` returns `Scaffolded::not_implemented("ListImports")`.
Why: a client that imports a bot locale and then enumerates the bot's imports (the documented way to find an import's id and status, and the only way to confirm a deleted import is gone) gets a 501 with an unmodeled error code. botocore surfaces it as a bare ClientError that no `lex.exceptions.*` branch can catch, so import-driven tooling cannot even classify the failure, let alone retry it.
Fix: implement the operation handler services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/list_imports.rs over the import records in crate::state (filtering by botId/botVersion/localeId and the ImportFilters entry, sorting by ImportSortBy, and paginating on maxResults/nextToken), and delete the SCAFFOLDED marker line.
Traces: lexv2-models.deleted-locale-import-forgets-its-record-but-keeps-the-imported-locale.

Cause 2 of 3: a Completed bot import does not materialize the custom vocabulary carried in the imported archive.
AWS: Smithy model com.amazonaws.lexmodelsv2#StartImport (PUT /imports, 202) with a botImportSpecification imports the whole archive produced by CreateExport, including the locale's custom vocabulary. Once the import reports importStatus Completed, DescribeCustomVocabularyMetadata (GET /bots/{botId}/botversions/{botVersion}/botlocales/{localeId}/customvocabulary/DEFAULT/metadata, success 200) on the imported bot's DRAFT locale returns 200 with botId equal to the imported bot and customVocabularyStatus reaching Ready, and ListCustomVocabularyItems returns the imported phrases with their weights. ResourceNotFoundException (404) is modeled for DescribeCustomVocabularyMetadata only when the vocabulary genuinely does not exist.
Emulator: immediately after DescribeImport reports importStatus Completed and hands back importedResourceId, DescribeCustomVocabularyMetadata on that bot's DRAFT en_US locale refuses with HTTP 404, error code `ResourceNotFoundException`, message "Failed to retrieve resource since it does not exist" and never reaches Ready. The import therefore completes while silently discarding the archive's custom-vocabulary content (the bot, locale and intents of the same archive do import). Message note: "Failed to retrieve resource since it does not exist" is AWS's fixed sentence for this refusal and is correct wording — the defect is that the refusal happens at all for a vocabulary the import should have created.
Why: a client that exports a bot, re-imports it and then edits the vocabulary (BatchCreate/BatchUpdate/BatchDeleteCustomVocabularyItem) finds the vocabulary missing from a Completed import, so round-trip export/import loses data with no failure signal — importStatus is Completed and failureReasons is empty.
Fix: the StartImport handler's bot-import path (services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/start_import.rs) and the import-apply code in crate::state must read the archive's custom-vocabulary entry and create the locale's DEFAULT custom vocabulary with its items, so DescribeCustomVocabularyMetadata serves it as Ready.
Traces: lexv2-models.imported-custom-vocabulary-batch-edits-persist.

Cause 3 of 3: CreateBotLocale against a bot that does not exist refuses with the wrong PreconditionFailedException message.
AWS: Smithy model com.amazonaws.lexmodelsv2#CreateBotLocale (PUT /bots/{botId}/botversions/{botVersion}/botlocales, success 202) models PreconditionFailedException (HTTP 412) for a parent that is absent, and AWS words that refusal "Failed to retrieve parent resource since it does not exist" — the whole sentence is fixed text, carrying no botId, locale or other request value.
Emulator: the status (412) and the error code (PreconditionFailedException) are right, but the message is "Bot <botId> does not exist; check the botId and try again" — a sentence AWS never emits, and one that interpolates the request's botId where AWS's template has no variable part. Source: services/service-com-amazonaws-lexmodelsv2-lexmodelbuildingservicev2/src/ops/create_bot_locale.rs lines 249-259.
Why: callers and test suites that match on the parent-missing sentence (and SDK retry/branching logic keyed to it) do not recognise the refusal; the emulator's text also leaks a per-request id into a message AWS keeps constant, so recorded expectations never match.
Fix: the CreateBotLocale handler's parent-existence check must emit PreconditionFailedException with AWS's fixed message "Failed to retrieve parent resource since it does not exist".
Traces: lexv2-models.start-import-rejects-unissued-import-id (final step: CreateBotLocale on the deleted imported bot).

## Evidence
Cause 1 — check lexv2-models.deleted-locale-import-forgets-its-record-but-keeps-the-imported-locale:
  expected: ListImports(botId=<target>, botVersion='DRAFT') -> HTTP 200 with importSummaries == [the one started import], and after DeleteImport the id absent.
  actual:   botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListImports operation: operation ListImports is scaffolded but not implemented in this emulator  (HTTP 501; `NotImplemented` is not a modeled error for ListImports).

Cause 2 — check lexv2-models.imported-custom-vocabulary-batch-edits-persist:
  expected: after DescribeImport reports importStatus 'Completed', DescribeCustomVocabularyMetadata(botId=importedResourceId, botVersion='DRAFT', localeId='en_US') -> HTTP 200, customVocabularyStatus polls to 'Ready', botId == importedResourceId, and the vocabulary lists the archive's phrases with their weights.
  actual:   botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the DescribeCustomVocabularyMetadata operation: Failed to retrieve resource since it does not exist  (HTTP 404), raised on the first poll — the import reported Completed with no failureReasons.

Cause 3 — check lexv2-models.start-import-rejects-unissued-import-id:
  expected: CreateBotLocale(botId=<deleted imported bot>, botVersion='DRAFT', localeId='en_US', nluIntentConfidenceThreshold=0.5) -> ('PreconditionFailedException', 'Failed to retrieve parent resource since it does not exist').
  actual:   AssertionError: CreateBotLocale on the deleted imported bot answered ('PreconditionFailedException', 'Bot G8OBOBCBBQ does not exist; check the botId and try again')  — correct code, wrong message; 'G8OBOBCBBQ' is this run's bot id, interpolated into a message whose AWS template has no variable part.

## Steps to Reproduce
Cause 1: create an IAM role Lex can assume; CreateBot + CreateBotLocale(en_US) + CreateIntent on a source bot; CreateExport with a botLocaleExportSpecification and download the archive; CreateBot a target bot; CreateUploadUrl, PUT the archive to the returned uploadUrl; StartImport with a botLocaleImportSpecification for the target bot and poll DescribeImport to Completed; then call ListImports(botId=<target>, botVersion='DRAFT') — it answers HTTP 501 NotImplemented instead of a 200 page listing that import.

Cause 2: do the same export, but with a botExportSpecification and an archive that also carries a custom vocabulary for en_US; CreateUploadUrl, PUT the archive, StartImport with a botImportSpecification and poll DescribeImport to Completed; take importedResourceId and call DescribeCustomVocabularyMetadata(botId=importedResourceId, botVersion='DRAFT', localeId='en_US') — it answers HTTP 404 ResourceNotFoundException instead of 200 with customVocabularyStatus 'Ready'.

Cause 3: CreateBot, then DeleteBot(botId=<id>, skipResourceInUseCheck=True) and wait until DescribeBot refuses with ResourceNotFoundException; now call CreateBotLocale(botId=<that deleted id>, botVersion='DRAFT', localeId='en_US', nluIntentConfidenceThreshold=0.5) — it refuses 412 PreconditionFailedException with 'Bot <botId> does not exist; check the botId and try again' instead of AWS's 'Failed to retrieve parent resource since it does not exist'.
